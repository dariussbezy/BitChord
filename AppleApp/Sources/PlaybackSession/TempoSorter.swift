import BitChordShared
import Foundation
import Observation

/// Every song's tempo and key, once heard, kept for good.
actor TempoLibrary {
    static let shared = TempoLibrary()

    struct Fact: Codable, Equatable, Sendable {
        /// Zero when the song has no steady beat to count.
        var bpm: Double
        var key: String?
    }

    private let file: URL
    private var facts: [String: Fact]?

    init(directory: URL? = nil) {
        let folder = directory ?? FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        file = folder.appendingPathComponent("tempo-library.json")
    }

    func fact(for id: String) -> Fact? { loaded()[id] }

    func keep(_ fact: Fact, for id: String) {
        var all = loaded()
        all[id] = fact
        facts = all
        try? FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        if let data = try? JSONEncoder().encode(all) { try? data.write(to: file, options: .atomic) }
    }

    private func loaded() -> [String: Fact] {
        if let facts { return facts }
        let read = (try? Data(contentsOf: file)).flatMap { try? JSONDecoder().decode([String: Fact].self, from: $0) } ?? [:]
        facts = read
        return read
    }
}

/// Finds the tempo and key of a list of songs, one at a time, so they can be
/// put in an order that mixes well.
@MainActor
@Observable
final class TempoSorter {
    static let shared = TempoSorter()

    struct Progress: Equatable {
        var done: Int
        var total: Int
    }

    struct Outcome: Sendable {
        /// The songs' places in the list, in the order to play them.
        let order: [Int]
        /// How many could not be measured and close the list.
        let unknown: Int
    }

    /// Longer lists are ordered up to here; the rest follow as they were.
    static let most = 200

    /// Nil when nothing is being measured.
    private(set) var progress: Progress?
    @ObservationIgnored private var job: Task<Outcome?, Never>?

    func cancel() {
        job?.cancel()
        job = nil
        progress = nil
    }

    /// Nil when it was cancelled. With `keepFirst` the first song stays where it
    /// is: it is the one playing.
    func order(_ songs: [QueueEntry], keepFirst: Bool) async -> Outcome? {
        cancel()
        let measured = Array(songs.prefix(Self.most))
        progress = Progress(done: 0, total: measured.count)
        let job = Task { () -> Outcome? in
            var facts: [TempoKeyRec] = []
            for (index, song) in measured.enumerated() {
                let fact = await Self.fact(for: song)
                if Task.isCancelled { return nil }
                facts.append(TempoKeyRec(bpm: fact?.bpm ?? 0, camelotKey: fact?.key))
                self.progress = Progress(done: index + 1, total: measured.count)
            }
            let heard = facts
            let order = await Task.detached(priority: .userInitiated) {
                mixFriendlyOrder(songs: heard, keepFirst: keepFirst).map { Int($0) }
            }.value
            return Outcome(
                order: order + Array(measured.count..<songs.count),
                unknown: facts.filter { $0.bpm <= 0 }.count + songs.count - measured.count
            )
        }
        self.job = job
        let result = await job.value
        // Another list took over meanwhile; what is on screen is about that one.
        if self.job == job {
            self.job = nil
            progress = nil
        }
        return result
    }

    private static func fact(for song: QueueEntry) async -> TempoLibrary.Fact? {
        if let known = await TempoLibrary.shared.fact(for: song.id) { return known }
        if ThermalRelief.shared.hot { try? await Task.sleep(for: .seconds(3)) }
        guard !Task.isCancelled else { return nil }
        // Held until it has been read: a finished download may be cleared away.
        PlaybackController.retainVerificationStream(song.id)
        defer { PlaybackController.releaseVerificationStream(song.id) }
        guard let path = await path(of: song), !Task.isCancelled else { return nil }
        let seconds = song.durationSeconds
        let heard = await AnalysisTurns.take {
            await Task.detached(priority: .utility) { trackTempoKey(source: path, durationSeconds: seconds) }.value
        }
        guard let heard else { return nil }
        let fact = TempoLibrary.Fact(bpm: heard.bpm, key: heard.camelotKey)
        await TempoLibrary.shared.keep(fact, for: song.id)
        return fact
    }

    /// The song's file: on this device already, or, away from mobile data,
    /// fetched as playing it would and kept for when it is played.
    private static func path(of song: QueueEntry) async -> String? {
        let files = FileManager.default
        if song.isLocal, song.source.hasPrefix("/"), files.fileExists(atPath: song.source) { return song.source }
        if let asset = await DownloadStore.shared.playbackAsset(for: song) { return asset.path }
        if let cached = await StreamFileCache.shared.path(for: song.id, allowGrowing: false, allowQualityFallback: true) {
            return cached
        }
        let network = NetworkQuality.shared
        guard network.connected, !network.metered, !OfflinePlaybackPolicy.isEnabled,
              let found = try? await PlaybackController.resolveSource(song, prefs: .current(), preparationBudget: 6)
        else { return nil }
        found.leftover?.cancel()
        let path = found.source.source
        guard path.hasPrefix("/") else { return nil }
        let deadline = Date().addingTimeInterval(60)
        while !PlaybackController.fileSettled(path) {
            guard !Task.isCancelled, Date() < deadline, !files.fileExists(atPath: path + ".failed") else { return nil }
            try? await Task.sleep(for: .milliseconds(300))
        }
        return files.fileExists(atPath: path) ? path : nil
    }
}

extension PlaybackController {
    /// Puts what is still to come in `section` in an order that mixes well after
    /// the song playing. Nil when it was cancelled or there is nothing to order,
    /// otherwise how many songs could not be measured.
    func orderByTempo(_ section: QueueSection) async -> Int? {
        let tier: PlaybackQueuePolicy.QueueTier
        switch section {
        case .history: return nil
        case .manual: tier = .user
        case .context: tier = .context
        case .autoplay: tier = .autoplay
        }
        guard let playing = current else { return nil }
        let songs = [playing] + entries(in: section) + unqueuedRows(of: tier)
        guard songs.count > 2, let result = await TempoSorter.shared.order(songs, keepFirst: true) else { return nil }

        // The queue has moved on while the songs were measured, so the order is
        // applied to whatever of them is still to come.
        var place: [String: Int] = [:]
        for (rank, index) in result.order.enumerated() where index > 0 && place[songs[index].id] == nil {
            place[songs[index].id] = rank
        }
        let positions = PlaybackQueuePolicy.upcomingIndices(queue, after: playingIndex, tier: tier)
        let rest = unqueuedRows(of: tier)
        let sorted = (positions.map { queue[$0] } + rest).enumerated().sorted { a, b in
            let left = place[a.element.id] ?? .max, right = place[b.element.id] ?? .max
            return left == right ? a.offset < b.offset : left < right
        }.map(\.element)
        guard !positions.isEmpty else { return nil }
        tempoOrdered = true
        if tier == .context, contextWindowCursor <= contextWindowEntries.count {
            // The long list's own copy of the rows follows them, so Previous and
            // the rows still to be taken in agree with the queue.
            let queued = contextWindowCursor - positions.count
            if queued >= 0, Set(contextWindowEntries[queued..<contextWindowCursor].map(\.id)) == Set(positions.map { queue[$0].id }) {
                contextWindowEntries.replaceSubrange(queued..., with: sorted)
            } else {
                contextWindowEntries.replaceSubrange(contextWindowCursor..., with: sorted.suffix(rest.count))
            }
        }
        queue = PlaybackQueuePolicy.replacing(queue, at: positions, with: Array(sorted.prefix(positions.count)))
        queueEditRevision &+= 1
        queueUndoManager.invalidate()
        persistSession()
        syncEngineQueueNext()
        return result.unknown
    }

    /// Rows of a long list the queue has not taken in yet.
    private func unqueuedRows(of tier: PlaybackQueuePolicy.QueueTier) -> [QueueEntry] {
        guard tier == .context, contextWindowCursor < contextWindowEntries.count else { return [] }
        return Array(contextWindowEntries[contextWindowCursor...])
    }
}
