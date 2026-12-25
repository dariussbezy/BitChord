import AVFoundation
import BitChordShared
import Foundation
import Observation

/// Plays the mix between two queued songs before the queue gets there.
///
/// The pair is resolved, studied and planned as the queue itself does it, and
/// the engine's own mixer writes the result to a file, so what is heard here is
/// what will be heard then. The song that was playing waits meanwhile.
@MainActor
@Observable
final class MixPreviewer {
    enum Stage: Equatable {
        case loading, mixing, playing, failed
    }

    /// Nil when there is nothing to show.
    private(set) var stage: Stage?
    private(set) var outgoing = ""
    private(set) var incoming = ""
    /// How much of the preview has been heard, and where in it the songs
    /// overlap. Fractions of its length.
    private(set) var progress = 0.0
    private(set) var blendStart = 0.0
    private(set) var blendEnd = 0.0

    @ObservationIgnored private var task: Task<Void, Never>?
    @ObservationIgnored private var player: AVAudioPlayer?

    /// What is heard of each song on its own, before and after the overlap.
    private nonisolated static let aroundSeconds = 9.0

    private struct Failure: Error {}

    func preview(from first: QueueEntry, into second: QueueEntry, in controller: PlaybackController) {
        stop()
        outgoing = first.title
        incoming = second.title
        progress = 0
        blendStart = 0
        blendEnd = 0
        stage = .loading
        task = Task { [weak self, weak controller] in
            guard let self, let controller else { return }
            do {
                try await self.run(first, second, controller)
                if !Task.isCancelled { self.stage = nil }
            } catch {
                guard !Task.isCancelled else { return }
                PlaybackDebugLog.shared.record("mix preview failed: \(error)", about: second.id)
                self.stage = .failed
                try? await Task.sleep(for: .seconds(4))
                if !Task.isCancelled { self.stage = nil }
            }
        }
    }

    func stop() {
        task?.cancel()
        task = nil
        player?.stop()
        player = nil
        stage = nil
    }

    private func run(_ first: QueueEntry, _ second: QueueEntry, _ controller: PlaybackController) async throws {
        // Kept from being cleared away while they are read.
        let pins = [first.id, second.id]
        for id in pins { PlaybackController.retainVerificationStream(id) }
        defer { for id in pins { PlaybackController.releaseVerificationStream(id) } }

        let prefs = PlaybackController.ResolvePrefs.current()
        let loaded = controller.current?.id == first.id ? controller.repeatableCurrentSource() : nil
        let from: PlaybackController.ResolvedSource
        if let loaded { from = loaded } else { from = try await Self.source(first, prefs) }
        let into = try await Self.source(second, prefs)
        try await Self.arrived(from.source)
        try await Self.arrived(into.source)
        try Task.checkCancellation()

        stage = .mixing
        let job = Job(
            from: from, into: into,
            fromTitle: first.title, fromArtist: first.artist, fromText: first.itemText,
            intoTitle: second.title, intoArtist: second.artist, intoText: second.itemText,
            fromSeconds: Self.seconds(first, from), intoSeconds: Self.seconds(second, into),
            album: !controller.shuffleEnabled && first.sameAlbum(as: second),
            effects: controller.pacing.allowsEffect(for: TransitionPair(outgoing: first.id, incoming: second.id)),
            understands: controller.automixPerformanceMode != "EFFICIENT",
            crossfade: Double(PlatformSettings.shared.getInt(key: "crossfade_seconds", default: 0)),
            loudness: controller.routeAwareLoudnessMode,
            file: FileManager.default.temporaryDirectory.appendingPathComponent("mix-preview-\(UUID().uuidString).wav")
        )
        defer { try? FileManager.default.removeItem(at: job.file) }
        let made = try await Self.render(job, engine: controller.engine)
        try Task.checkCancellation()
        try await play(job.file, made, controller)
    }

    // MARK: - Preparing the pair

    /// Everything the mix needs, so nothing is asked of the main thread later.
    private struct Job: @unchecked Sendable {
        let from: PlaybackController.ResolvedSource
        let into: PlaybackController.ResolvedSource
        let fromTitle: String, fromArtist: String, fromText: String
        let intoTitle: String, intoArtist: String, intoText: String
        let fromSeconds: Double, intoSeconds: Double
        let album: Bool, effects: Bool, understands: Bool
        let crossfade: Double
        let loudness: LoudnessMode
        let file: URL
    }

    private static func seconds(_ entry: QueueEntry, _ source: PlaybackController.ResolvedSource) -> Double {
        entry.durationSeconds > 0 ? entry.durationSeconds : Double(source.durationSec ?? 0)
    }

    private nonisolated static func source(
        _ entry: QueueEntry, _ prefs: PlaybackController.ResolvePrefs
    ) async throws -> PlaybackController.ResolvedSource {
        let found = try await PlaybackController.resolveSource(entry, prefs: prefs, preparationBudget: 8)
        let ready = try await PlaybackController.bufferPreparedSource(found, mediaId: entry.id)
        ready.leftover?.cancel()
        guard !ready.source.isLiveHLS else { throw Failure() }
        return ready.source
    }

    /// Waits for a song that is still downloading. One read over the network
    /// has nothing to wait for.
    private nonisolated static func arrived(_ path: String) async throws {
        let deadline = Date().addingTimeInterval(90)
        while !PlaybackController.fileSettled(path) {
            guard Date() < deadline, !FileManager.default.fileExists(atPath: path + ".failed") else { throw Failure() }
            try await Task.sleep(for: .milliseconds(250))
        }
    }

    private nonisolated static func render(_ job: Job, engine: PlayerEngine) async throws -> MixPreviewRec {
        // The listener is waiting for this one, so it does not queue behind
        // the background's studies.
        let turn = UUID()
        await AnalysisTurns.shared.hurry(turn)
        return try await AnalysisTurns.take(id: turn) {
            if MusicUnderstandingAnalyzer.isAvailable {
                for (source, length) in [(job.from, job.fromSeconds), (job.into, job.intoSeconds)] {
                    _ = await MusicUnderstandingAnalyzer.analyzeAndSeed(
                        filePath: source.source, allowAccelerator: job.understands,
                        decode: { path, destination in
                            engine.writeAnalysisWav(
                                source: path, dest: destination.path, headers: source.headers,
                                maxSeconds: length > 0 ? length + 5 : 0, targetRate: nil
                            )
                        }
                    )
                }
            }
            try Task.checkCancellation()
            let raw = engine.planAutomix(
                outgoingPath: job.from.source, incomingPath: job.into.source,
                outgoingText: job.fromText, incomingText: job.intoText,
                albumSequential: job.album, crossfadeSeconds: job.crossfade,
                outgoingDurationSeconds: job.fromSeconds, incomingDurationSeconds: job.intoSeconds,
                outgoingHeaders: job.from.headers, incomingHeaders: job.into.headers,
                allowEffects: job.effects,
                outgoingIsPlaying: false
            )
            let plan = constrainAutomixPlanForSources(
                plan: raw, outgoingSource: job.from.source, incomingSource: job.into.source,
                outgoingDuration: job.fromSeconds, incomingDuration: job.intoSeconds
            )
            try Task.checkCancellation()
            return try renderMixPreview(
                outgoing: LoadRequest(
                    source: job.from.source, title: job.fromTitle, artist: job.fromArtist,
                    startSeconds: 0, plan: nil, headers: job.from.headers,
                    claimedKbps: Swift.UInt32(clamping: job.from.kbps), loudnessDb: job.from.loudnessDb,
                    durationSeconds: job.fromSeconds > 0 ? job.fromSeconds : nil
                ),
                incoming: LoadRequest(
                    source: job.into.source, title: job.intoTitle, artist: job.intoArtist,
                    startSeconds: plan.cueSeconds, plan: plan, headers: job.into.headers,
                    claimedKbps: Swift.UInt32(clamping: job.into.kbps), loudnessDb: job.into.loudnessDb,
                    durationSeconds: job.intoSeconds > 0 ? job.intoSeconds : nil
                ),
                crossfadeSeconds: job.crossfade, loudness: job.loudness,
                leadSeconds: aroundSeconds, tailSeconds: aroundSeconds, dest: job.file.path
            )
        }
    }

    // MARK: - Playing it

    private func play(_ file: URL, _ made: MixPreviewRec, _ controller: PlaybackController) async throws {
        let player = try AVAudioPlayer(contentsOf: file)
        let song = controller.current?.id
        let resumes = controller.isPlaying
        let sessionWasActive = AudioSessionManager.isActive
        func goOn() {
            if resumes, controller.current?.id == song, controller.state == .paused { controller.togglePlayPause() }
        }
        if resumes { controller.pausePlayback() }
        _ = try? await AudioSessionManager.activate()
        // Stopped, or playback started again, while the session came up.
        guard !Task.isCancelled, !controller.isPlaying else { goOn(); return }
        guard player.play() else { goOn(); throw Failure() }
        self.player = player
        let length = max(made.seconds, 0.1)
        blendStart = min(max(made.blendStart / length, 0), 1)
        blendEnd = min(max(made.blendEnd / length, blendStart), 1)
        stage = .playing
        var heard = 0.0
        while !Task.isCancelled, player.isPlaying, !controller.isPlaying {
            heard = max(heard, player.currentTime)
            progress = min(1, heard / length)
            try? await Task.sleep(for: .milliseconds(100))
        }
        let cancelled = Task.isCancelled
        player.stop()
        if self.player === player { self.player = nil }
        // The song goes on after the preview, or after it was stopped here. A
        // call or an alarm that cut it short is not a reason to start music.
        if resumes, cancelled || heard > length - 1.5 {
            goOn()
        } else if !sessionWasActive {
            controller.deactivateAudioSessionIfIdle()
        }
    }
}
