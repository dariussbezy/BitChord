import CoreML
import Foundation
#if os(iOS)
import UIKit
#endif

/// Runs the lyric model over a song: how much each 20 ms sounds like each of
/// the lyric's letters.
///
/// The full mix goes in as it is. Fitting known words needs only the order of
/// the letters' likelihoods, and that survives a band well enough that
/// separating the voice first gained about a point of accuracy.
actor LyricListener {
    static let shared = LyricListener()

    /// What the model takes: 30 s at 16 kHz, and what the last frame looks past
    /// its end.
    private static let rate = 16_000
    private static let window = 480_080
    /// Heard at both ends of a window and thrown away: the model hears the
    /// edges poorly.
    private static let context = 2
    static let step = 26
    private static let framesPerSecond = 50
    static let frameMs = 20.0

    struct Hearing: Sendable {
        /// Little-endian `f32`, a row per frame.
        var values: Data
        var columns: Int
    }

    private var model: MLModel?
    private var loadedFrom: URL?
    private var alphabet: LyricAlphabet?
    private var releaseTask: Task<Void, Never>?
    private var opening: Opening?

    /// The window a song starts in, heard for every letter the model knows
    /// before there is a lyric to say which ones matter.
    private struct Opening {
        let id = UUID()
        let song: String
        let window: Int
        let frames: Int
        let heard: Task<MLMultiArray?, Never>
    }

    /// The letters the installed model knows, or nil when there is none.
    func letters() -> LyricAlphabet? {
        guard load() != nil else { return nil }
        scheduleRelease()
        return alphabet
    }

    /// Has the model in memory before the lyric that needs it arrives.
    func warm() {
        guard load() != nil else { return }
        scheduleRelease()
    }

    /// Hears where a song starts while its lyric is still being looked for, so
    /// the first lines' words are ready about when the lyric itself is.
    func open(_ song: String, durationSeconds: Double, from start: Double, decode: @escaping LyricsAudioAligner.Decode) async {
        let seconds = Int(durationSeconds.rounded(.up))
        guard seconds > 0 else { return }
        // On a hot phone only for a listener who is looking.
        if Self.hot, await !Self.playerShown() { return }
        guard load() != nil else { return }
        scheduleRelease()
        let window = Self.window(at: start, of: seconds)
        if let opening, opening.song == song, opening.window == window { return }
        opening?.heard.cancel()
        let made = Opening(
            song: song, window: window, frames: Self.frames(in: window, of: seconds),
            heard: Task {
                guard let audio = await self.audio(
                    from: window * Self.step - Self.context, durationSeconds: durationSeconds, decode: decode
                ), !Task.isCancelled, await AppInFront.shared.now else { return nil }
                return self.logits(audio)
            }
        )
        opening = made
        // Tens of megabytes: not kept for a song that turns out to have no lyric.
        Task {
            try? await Task.sleep(for: .seconds(30))
            if self.opening?.id == made.id { self.opening = nil }
        }
    }

    private static func window(at start: Double, of seconds: Int) -> Int {
        min((seconds + step - 1) / step - 1, max(0, Int(start) / step))
    }

    private static func frames(in window: Int, of seconds: Int) -> Int {
        min(step, seconds - window * step) * framesPerSecond
    }

    /// Hears the whole song, beginning where the listener is. Nil when it could
    /// not be read or the model gave no answer.
    ///
    /// The window the listener is in comes first, and still does when they have
    /// moved on by the time it is heard: a song that began while the app was
    /// away, or one skipped through. The windows further off are heard on the
    /// efficiency cores, which is still several times faster than they are sung.
    ///
    /// `soFar` is given what has been heard in one piece from there: at once,
    /// and again whenever the listener is about to run past what it had. A song
    /// still arriving over the network can take minutes to be heard to its end.
    /// Come to in the middle of a window, the half minute from there on is heard
    /// by itself first, or its words would run out within seconds.
    ///
    /// With `whole`, for a lyric that says nothing about when, the song has to be
    /// heard from its beginning up to the listener before any of it can be told,
    /// so it is, as fast as it goes.
    func hear(
        _ columns: [[Int]],
        song: String? = nil,
        durationSeconds: Double,
        from start: Double = 0,
        whole: Bool = false,
        soon: Bool,
        decode: @escaping LyricsAudioAligner.Decode,
        playhead: LyricsAudioAligner.Playhead? = nil,
        soFar: @Sendable (Hearing, _ seconds: Range<Int>) async -> Void = { _, _ in }
    ) async -> Hearing? {
        let seconds = Int(durationSeconds.rounded(.up))
        let count = (seconds + Self.step - 1) / Self.step
        guard count > 0 else { return nil }
        var first = whole ? 0 : Self.window(at: start, of: seconds)
        // Begun a moment ago, before the lyric came: one window back still
        // covers the line being sung as the next begins.
        if let opening, opening.song == song, opening.window == first - 1 { first -= 1 }
        var queue = Array(first..<count) + Array(0..<first)
        var parts = [Data?](repeating: nil, count: count)
        // The seconds of the song that `soFar` was given.
        var given = 0..<0
        // Whether the listener has words where they are, or will by the time
        // they are there.
        func served(_ now: Double) -> Bool {
            whole ? now + 8 < Double(given.upperBound) : now + 2 >= Double(given.lowerBound) && now + 6 < Double(given.upperBound)
        }
        // The next window is read while this one is heard.
        var reading: (window: Int, task: Task<[Float]?, Never>)?
        defer { reading?.task.cancel() }
        while !queue.isEmpty {
            guard await Self.inFront() else { return nil }
            let now = await playhead?() ?? start
            let here = Self.window(at: now, of: seconds)
            // The window before, when it is heard already, costs nothing to keep.
            let kept = queue[0] == here - 1 && !needsAudio(queue[0], columns: columns, song: song, seconds: seconds)
            if !whole, here != queue[0], !kept, queue.contains(here) {
                let left = queue.sorted()
                queue = left.filter { $0 >= here } + left.filter { $0 < here }
                first = here
            }
            // Back where the song was heard before: what is known there is enough.
            if !whole, playhead != nil, !served(now), parts[here] != nil {
                var low = here, high = here
                while low > 0, parts[low - 1] != nil { low -= 1 }
                while high + 1 < count, parts[high + 1] != nil { high += 1 }
                let known = low * Self.step..<min(seconds, (high + 1) * Self.step)
                if known != given {
                    given = known
                    first = low
                    let heard = parts[low...high].reduce(into: Data()) { $0.append($1 ?? Data()) }
                    await soFar(Hearing(values: heard, columns: columns.count), known)
                    continue
                }
            }
            if !whole, playhead != nil, !served(now), Int(now) - here * Self.step >= 6,
               seconds - Int(now) > 8, needsAudio(here, columns: columns, song: song, seconds: seconds) {
                let from = Int(now) - 3
                let frames = min(Self.step, seconds - from) * Self.framesPerSecond
                guard let audio = await self.audio(from: from - Self.context, durationSeconds: durationSeconds, decode: decode),
                      let part = await listened(audio, columns: columns, frames: frames, soon: true, gently: false)
                else { return nil }
                given = from..<min(seconds, from + Self.step)
                await soFar(Hearing(values: part, columns: columns.count), given)
                continue
            }
            // A warm phone stays one window ahead of the song and no more: the
            // work is spread over the time it plays, and what is skipped is
            // never heard at all.
            if playhead != nil, Self.warm, queue[0] > here + 1 || queue[0] > here && now + 20 < Double(given.upperBound) {
                try? await Task.sleep(for: .seconds(2))
                continue
            }
            // What the listener has gone past is for the next time the song
            // plays. It waits for a phone that is cool.
            if playhead != nil, !whole, Self.warm, queue[0] < here - 1 {
                try? await Task.sleep(for: .seconds(4))
                continue
            }
            let window = queue.removeFirst()
            var current: Task<[Float]?, Never>?
            if let reading, reading.window == window { current = reading.task } else { reading?.task.cancel() }
            reading = nil
            if let next = queue.first, needsAudio(next, columns: columns, song: song, seconds: seconds) {
                let before = current
                reading = (next, Task {
                    _ = await before?.value
                    return await self.audio(
                        from: next * Self.step - Self.context, durationSeconds: durationSeconds, decode: decode
                    )
                })
            }
            guard let part = await part(
                window, columns: columns, song: song, durationSeconds: durationSeconds, soon: soon,
                gently: playhead == nil || served(now), decode: decode, reading: current
            ) else { return nil }
            parts[window] = part
            guard window >= first, !queue.isEmpty, parts[first...window].allSatisfy({ $0 != nil }) else { continue }
            let reached = min(seconds, (window + 1) * Self.step)
            let position = await playhead?() ?? start
            // Not less than was given already, nor what ends before the listener.
            if reached > given.upperBound || !served(position), Double(reached) > position,
               given.isEmpty || position + Double(Self.step) > Double(given.upperBound) {
                given = first * Self.step..<reached
                await soFar(
                    Hearing(values: parts[first...window].reduce(into: Data()) { $0.append($1 ?? Data()) }, columns: columns.count),
                    first * Self.step..<reached
                )
            }
        }
        return Hearing(values: parts.reduce(into: Data()) { $0.append($1 ?? Data()) }, columns: columns.count)
    }

    /// Waits while iOS has the app in the background, where the song is not
    /// listened to, and on a warm phone while no lyric is on screen: lit words
    /// are for whoever is looking. False when the work was given up meanwhile.
    private static func inFront() async -> Bool {
        while !Task.isCancelled {
            await AppInFront.shared.wait()
            guard warm, !Task.isCancelled else { break }
            if await playerShown() { break }
            try? await Task.sleep(for: .seconds(0.5))
        }
        return !Task.isCancelled
    }

    @MainActor
    private static func playerShown() -> Bool {
        #if os(iOS)
        AppServices.shared.appModel.nowPlayingPresented
        #else
        true
        #endif
    }

    private static var warm: Bool { ProcessInfo.processInfo.thermalState != .nominal }
    private static var hot: Bool {
        ProcessInfo.processInfo.thermalState.rawValue >= ProcessInfo.ThermalState.serious.rawValue
    }

    /// Hears one window and nothing else.
    func hear(
        _ columns: [[Int]], song: String?, window: Int, durationSeconds: Double, soon: Bool, gently: Bool = false,
        decode: @escaping LyricsAudioAligner.Decode
    ) async -> Hearing? {
        await part(
            window, columns: columns, song: song, durationSeconds: durationSeconds, soon: soon, gently: gently, decode: decode
        ).map { Hearing(values: $0, columns: columns.count) }
    }

    /// What has been heard of a few songs, so that no part of one is heard
    /// twice: the next song's opening, or a song returned to half way.
    private struct Heard {
        let song: String
        let seconds: Int
        let columns: [[Int]]
        var parts: [Int: Data] = [:]
    }
    private var heard: [Heard] = []

    private func known(_ window: Int, columns: [[Int]], song: String?, seconds: Int) -> Data? {
        heard.first { $0.song == song && $0.seconds == seconds && $0.columns == columns }?.parts[window]
    }

    private func remember(_ part: Data, window: Int, columns: [[Int]], song: String?, seconds: Int) {
        guard let song else { return }
        var entry = Heard(song: song, seconds: seconds, columns: columns)
        if let at = heard.firstIndex(where: { $0.song == song && $0.seconds == seconds && $0.columns == columns }) {
            entry = heard.remove(at: at)
        }
        entry.parts[window] = part
        heard.append(entry)
        if heard.count > 3 { heard.removeFirst() }
    }

    private func needsAudio(_ window: Int, columns: [[Int]], song: String?, seconds: Int) -> Bool {
        if let opening, opening.song == song, opening.window == window { return false }
        return known(window, columns: columns, song: song, seconds: seconds) == nil
    }

    /// One window's rows: from what is known, from what was begun before the
    /// lyric came, or heard now.
    private func part(
        _ window: Int, columns: [[Int]], song: String?, durationSeconds: Double, soon: Bool, gently: Bool,
        decode: @escaping LyricsAudioAligner.Decode, reading: Task<[Float]?, Never>? = nil
    ) async -> Data? {
        let seconds = Int(durationSeconds.rounded(.up))
        let frames = Self.frames(in: window, of: seconds)
        guard frames > 0 else { return nil }
        if let part = known(window, columns: columns, song: song, seconds: seconds) { return part }
        if let opening, opening.song == song, opening.window == window, opening.frames == frames {
            let made = await opening.heard.value
            if self.opening?.id == opening.id { self.opening = nil }
            if Task.isCancelled, made == nil { return nil }
            if let made, let part = Self.pick(columns, from: made, frames: frames) {
                remember(part, window: window, columns: columns, song: song, seconds: seconds)
                return Task.isCancelled ? nil : part
            }
        }
        let reading = reading ?? Task {
            await self.audio(from: window * Self.step - Self.context, durationSeconds: durationSeconds, decode: decode)
        }
        guard let audio = await withTaskCancellationHandler(
            operation: { await reading.value }, onCancel: { reading.cancel() }
        ), !Task.isCancelled else { return nil }
        guard let part = await listened(audio, columns: columns, frames: frames, soon: soon, gently: gently) else { return nil }
        remember(part, window: window, columns: columns, song: song, seconds: seconds)
        return Task.isCancelled ? nil : part
    }

    private func listened(_ audio: [Float], columns: [[Int]], frames: Int, soon: Bool, gently: Bool) async -> Data? {
        guard await Self.inFront() else { return nil }
        // A second's work for a lyric being read now: it does not queue behind
        // the minute a transition can take to plan.
        let turn = UUID()
        if soon { await AnalysisTurns.shared.hurry(turn) }
        return await AnalysisTurns.take(id: turn) {
            await Task.isCancelled ? nil : self.predict(audio, columns: columns, frames: frames, gently: gently)
        }
    }

    /// A window of the song, silent where it runs past either end. A song still
    /// arriving is waited for.
    private func audio(
        from start: Int, durationSeconds: Double, decode: @escaping LyricsAudioAligner.Decode
    ) async -> [Float]? {
        let from = Double(max(0, start))
        let until = min(durationSeconds, Double(start) + Double(Self.window) / Double(Self.rate))
        var samples = [Float](repeating: 0, count: Self.window)
        guard until > from else { return samples }
        var had = 0, stuck = 0
        for attempt in 0..<72 {
            if Task.isCancelled { return nil }
            let region = await Task.detached(priority: .utility) { decode(from, until - from) }.value
            // The last second may be missing: durations are rounded. When more
            // is, and no more comes, the file is shorter than it was said to be.
            let count = region?.samples.count ?? 0
            stuck = count == had ? stuck + 1 : 0
            had = count
            let ended = stuck >= 29 && until >= durationSeconds
            if ended, count == 0 { return samples }
            if let region, Int(region.sampleRate) == Self.rate,
               ended || Double(count) / region.sampleRate >= until - from - 1.5 {
                let offset = Int(((region.startSeconds - Double(start)) * Double(Self.rate)).rounded())
                for (index, sample) in region.samples.enumerated()
                where samples.indices.contains(index + offset) {
                    samples[index + offset] = sample
                }
                return samples
            }
            // The start of a song arrives within a moment of its first note.
            try? await Task.sleep(for: .seconds(attempt < 12 ? 0.25 : 1))
        }
        return nil
    }

    /// `gently` for what the listener is not waiting on: at background priority
    /// the work keeps to the efficiency cores, for a fraction of the heat.
    private func predict(_ audio: [Float], columns: [[Int]], frames: Int, gently: Bool) async -> Data? {
        guard let model = load() else { return nil }
        defer { scheduleRelease() }
        guard gently else {
            return autoreleasepool { Self.logits(audio, model).flatMap { Self.pick(columns, from: $0, frames: frames) } }
        }
        // A queue and not a task: a task takes on the priority of whoever
        // waits for it.
        let loaded = Loaded(model: model)
        return await withCheckedContinuation { done in
            DispatchQueue.global(qos: .background).async {
                done.resume(returning: autoreleasepool {
                    Self.logits(audio, loaded.model).flatMap { Self.pick(columns, from: $0, frames: frames) }
                })
            }
        }
    }

    /// A model answers from any thread.
    private struct Loaded: @unchecked Sendable { let model: MLModel }

    /// How likely every letter is in every frame.
    private func logits(_ audio: [Float]) -> MLMultiArray? {
        guard let model = load() else { return nil }
        defer { scheduleRelease() }
        return Self.logits(audio, model)
    }

    private static func logits(_ audio: [Float], _ model: MLModel) -> MLMultiArray? {
        #if arch(arm64)
        return autoreleasepool {
            var mean: Float = 0, power: Float = 0
            for sample in audio { mean += sample }
            mean /= Float(audio.count)
            for sample in audio { power += (sample - mean) * (sample - mean) }
            let scale = 1 / ((power / Float(audio.count)).squareRoot() + 1e-5)
            do {
                let input = try MLMultiArray(shape: [1, NSNumber(value: Self.window)], dataType: .float16)
                input.withUnsafeMutableBufferPointer(ofType: Float16.self) { target, _ in
                    for index in audio.indices { target[index] = Float16((audio[index] - mean) * scale) }
                }
                let output = try ModelWork.timing(lyric: true) {
                    try model.prediction(from: MLDictionaryFeatureProvider(dictionary: ["audio": input]))
                }
                guard let logits = output.featureValue(for: "logits")?.multiArrayValue,
                      logits.dataType == .float16, logits.shape.count == 3,
                      logits.shape[1].intValue >= (context + step) * framesPerSecond
                else { return nil }
                return logits
            } catch {
                PlaybackDebugLog.shared.record("lyrics: the word timing model failed: \(error.localizedDescription)")
                return nil
            }
        }
        #else
        return nil
        #endif
    }

    /// The rows of a window that are its own, and the letters the lyric uses.
    private static func pick(_ columns: [[Int]], from logits: MLMultiArray, frames: Int) -> Data? {
        #if arch(arm64)
        let first = context * framesPerSecond
        var out = [Float](repeating: 0, count: frames * columns.count)
        logits.withUnsafeBufferPointer(ofType: Float16.self) { source in
            let row = logits.strides[1].intValue, cell = logits.strides[2].intValue
            for frame in 0..<frames {
                let base = (first + frame) * row
                for (index, same) in columns.enumerated() {
                    // Several columns for one letter: any of them.
                    var top = -Float.infinity
                    for column in same { top = max(top, Float(source[base + column * cell])) }
                    out[frame * columns.count + index] = top
                }
            }
        }
        return out.withUnsafeBufferPointer { Data(buffer: $0) }
        #else
        return nil
        #endif
    }

    // MARK: - The model

    private func load() -> MLModel? {
        guard let url = LyricModelFile.compiled else { model = nil; loadedFrom = nil; return nil }
        if let model, loadedFrom == url { return model }
        let configuration = MLModelConfiguration()
        // The Neural Engine is no faster here, and has to compile the model
        // first: 20 to 40 seconds, again each time the system drops the compiled
        // copy, which it does every few minutes on a full disk. It also took
        // three times the memory. The answers are the same.
        configuration.computeUnits = .cpuOnly
        let began = Date()
        guard let loaded = try? MLModel(contentsOf: url, configuration: configuration) else {
            PlaybackDebugLog.shared.record("lyrics: the word timing model did not load")
            return nil
        }
        if alphabet == nil || loadedFrom != url {
            let made = loaded.modelDescription.metadata[.creatorDefinedKey] as? [String: String]
            guard let json = made?["letters"]?.data(using: .utf8),
                  let tokens = try? JSONDecoder().decode([String].self, from: json) else { return nil }
            alphabet = LyricAlphabet(tokens: tokens)
        }
        model = loaded
        loadedFrom = url
        let seconds = Date().timeIntervalSince(began)
        if seconds > 1 {
            PlaybackDebugLog.shared.record(String(format: "lyrics: word timing model ready in %.1f s", seconds))
        }
        return loaded
    }

    /// Needed for seconds a song. Taking it up again within a run is instant:
    /// Core ML keeps what the first load worked out.
    private func scheduleRelease() {
        releaseTask?.cancel()
        releaseTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(45))
            guard !Task.isCancelled else { return }
            await self?.release()
        }
    }

    private func release() { model = nil }
}

/// Whether the app is on screen, for work that waits to be looked at.
///
/// Known from the moment the app begins to open, ahead of the scene being ready:
/// the work used to look a moment too early, take the app for still away, and
/// then wait for twenty seconds with the lyrics open.
@MainActor
final class AppInFront {
    static let shared = AppInFront()

    private(set) var now = true
    private var waiting: [UUID: CheckedContinuation<Void, Never>] = [:]

    private init() {
        #if os(iOS)
        now = UIApplication.shared.applicationState != .background
        // These live as long as the app, so the observers are never removed.
        let center = NotificationCenter.default
        _ = center.addObserver(forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: .main) { _ in
            MainActor.assumeIsolated { AppInFront.shared.now = false }
        }
        for name in [UIApplication.willEnterForegroundNotification, UIApplication.didBecomeActiveNotification] {
            _ = center.addObserver(forName: name, object: nil, queue: .main) { _ in
                MainActor.assumeIsolated { AppInFront.shared.opened() }
            }
        }
        #endif
    }

    private func opened() {
        now = true
        let all = waiting.values
        waiting = [:]
        for one in all { one.resume() }
    }

    /// Returns at once with the app open, and otherwise as it opens, or when the
    /// work was given up.
    func wait() async {
        guard !now, !Task.isCancelled else { return }
        let id = UUID()
        await withTaskCancellationHandler {
            await withCheckedContinuation { one in
                // Opened or given up on the way here.
                if now || Task.isCancelled { one.resume() } else { waiting[id] = one }
            }
        } onCancel: {
            Task { @MainActor in self.waiting.removeValue(forKey: id)?.resume() }
        }
    }
}

/// Where the compiled lyric model lives once it has been downloaded, and
/// whether the listener wants it used.
enum LyricModelFile {
    /// Off until asked for: it is the heaviest thing lyrics can do, and an older
    /// device keeps the lighter timing it always had.
    static let switchKey = "lyric_word_timing"
    static var wanted: Bool { UserDefaults.standard.bool(forKey: switchKey) }

    static let name = AutomixModelStore.ModelSpec.lyricsCompiledName

    static var url: URL {
        let root = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? FileManager.default.temporaryDirectory
        return root.appendingPathComponent("BitChord/Models/\(name)", isDirectory: true)
    }

    /// Nil when it is switched off or not here: nothing then loads it.
    static var compiled: URL? { wanted && FileManager.default.fileExists(atPath: url.path) ? url : nil }
}
