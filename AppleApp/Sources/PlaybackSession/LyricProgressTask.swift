#if os(iOS)
import BackgroundTasks
import BitChordShared
import Foundation
import UIKit

/// The lyrics in the kind of Live Activity iOS draws for a download: the sung
/// line as its title, the coming one under it, and the song as the progress.
///
/// Off until asked for. It is how Brave shows its downloads, and it stays open
/// where an app's own activity closes at a touch. What it looks like is up to
/// iOS, and so is when it ends. It has one row for each of the two, so a longer
/// line comes in pieces as it is sung.
///
/// iOS leaves a failed task standing with a warning sign, and an app has no way
/// to take it down. It calls one failed when its progress stands still for about
/// half a minute, so this one always moves, whatever the song does; and when it
/// ends the task by itself, it is told at once that all went well.
///
/// Its one documented control is Stop, which iOS tells apart from its own ending
/// of the task by nothing, and that happens on any warm phone. So neither
/// touches the song. The progress is offered as one that can be paused and
/// resumed, for the day iOS has buttons for that.
@MainActor
final class LyricProgressTask {
    static let shared = LyricProgressTask()
    static let settingKey = "lyrics_island_progress"

    /// `BGContinuedProcessingTask`, which is newer than the oldest iOS here.
    private var task: BGTask?
    private weak var player: PlaybackController?
    private let reader = SungLineReader()
    /// When iOS was last asked for the task, until it begins.
    private var asked: Date?
    private var retryAfter = Date.distantPast
    private var stillSince: Date?
    /// The song went on again with the app away, where iOS may refuse a new task:
    /// it is asked for once, and otherwise when the app is next open.
    private var asksAway = false
    /// Paused from the activity itself, which then waits to be resumed from.
    private var pausedThere = false
    private var shown: (title: String, subtitle: String)?
    /// What the progress counts for the song playing: it only ever goes up, from
    /// one song to the next as well.
    private var stretch: (song: String, from: Int64, span: Int64)?
    private var movedAt = Date.distantPast
    /// Why there is nothing to see, for the menu to say.
    private(set) var problem: String?

    /// The row iOS gives the title in the Dynamic Island, and its type.
    private static let room = 178.0
    private static let font = UIFont.systemFont(ofSize: 17, weight: .semibold)

    /// How long it outlives the song: paused in the app, and paused from it.
    private static let pauseSeconds = 5.0, pausedThereSeconds = 20.0
    /// How often the progress moves.
    private static let step = 3.0

    /// The words are in the island.
    var shows: Bool { task != nil }

    /// One of the two at a time: the app's own activity goes first.
    var on: Bool {
        PlatformSettings.shared.getBoolean(key: Self.settingKey, default: false) && !LyricActivityController.shared.on
    }

    func set(_ on: Bool) {
        PlatformSettings.shared.putBoolean(key: Self.settingKey, value: on)
        retryAfter = .distantPast
        problem = nil
        if !on { finish() }
    }

    // MARK: - With iOS

    static var supported: Bool {
        if #available(iOS 26.0, *) { return true }
        return false
    }

    /// The name the app declares for the task. It has to begin with the app's own,
    /// which a signing app may have changed.
    private static let identifier: String? = {
        guard let app = Bundle.main.bundleIdentifier,
              let declared = Bundle.main.object(forInfoDictionaryKey: "BGTaskSchedulerPermittedIdentifiers") as? [String]
        else { return nil }
        return declared.first { $0 == app + ".lyrics" }
    }()
    private static var registered = false
    /// The name the last one was asked for under. Each has its own: iOS keeps the
    /// row of one that ended for as long as it likes, and one asked for under the
    /// same name meanwhile is taken for it.
    private var name: String?

    /// From the app's init, once.
    static func register() {
        guard #available(iOS 26.0, *), !registered, let identifier else { return }
        registered = register(identifier)
    }

    @available(iOS 26.0, *)
    private static func register(_ name: String) -> Bool {
        BGTaskScheduler.shared.register(forTaskWithIdentifier: name, using: .main) { task in
            MainActor.assumeIsolated {
                guard let task = task as? BGContinuedProcessingTask else { return task.setTaskCompleted(success: true) }
                shared.began(task)
            }
        }
    }

    @available(iOS 26.0, *)
    private func ask(title: String, subtitle: String, away: Bool) {
        guard Self.registered, let identifier = Self.identifier else {
            refused(String(localized: "This copy was signed under another name, so iOS does not allow it"))
            return
        }
        let own = identifier + "." + String(UUID().uuidString.prefix(8))
        let name = Self.register(own) ? own : identifier
        self.name = name
        let request = BGContinuedProcessingTaskRequest(identifier: name, title: title, subtitle: subtitle)
        request.strategy = .fail
        do {
            try BGTaskScheduler.shared.submit(request)
            asked = Date()
        } catch {
            if away {
                PlaybackDebugLog.shared.record("lyric task refused with the app away: \(error.localizedDescription)")
            } else {
                refused(error.localizedDescription)
            }
        }
    }

    private func refused(_ why: String) {
        asked = nil
        retryAfter = Date().addingTimeInterval(60)
        if problem != why { PlaybackDebugLog.shared.record("lyric task refused: \(why)") }
        problem = why
    }

    @available(iOS 26.0, *)
    private func began(_ task: BGContinuedProcessingTask) {
        asked = nil
        guard on, let player, let song = player.current else { return Self.complete(task) }
        self.task = task
        problem = nil
        shown = nil
        stretch = nil
        movedAt = .distantPast
        PlaybackDebugLog.shared.record("lyric task began")
        task.expirationHandler = { [weak self, weak task] in
            // Before this returns: a task still open by then has failed, to iOS.
            guard let task else { return }
            Self.complete(task)
            let ended = ObjectIdentifier(task)
            Task { @MainActor in
                // Not one that has been followed by another since.
                guard let self, let now = self.task, ObjectIdentifier(now) == ended else { return }
                self.stopped()
            }
        }
        task.progress.isPausable = true
        task.progress.pausingHandler = { [weak self] in
            Task { @MainActor in self?.pressed(pause: true) }
        }
        task.progress.resumingHandler = { [weak self] in
            Task { @MainActor in self?.pressed(pause: false) }
        }
        update(task, song, player)
    }

    /// Done, down to its last step: one that ends short of it has failed, to iOS.
    @available(iOS 26.0, *)
    nonisolated private static func complete(_ task: BGContinuedProcessingTask) {
        if task.progress.totalUnitCount < 1 { task.progress.totalUnitCount = 1 }
        task.progress.completedUnitCount = task.progress.totalUnitCount
        task.setTaskCompleted(success: true)
    }

    /// Stop was pressed, or iOS wanted the task to end. The song plays on.
    private func stopped() {
        PlaybackDebugLog.shared.record("lyric task ended by iOS or its Stop button")
        forget()
        // Not back at once beside the row of the one that ended.
        retryAfter = Date().addingTimeInterval(120)
        asksAway = false
    }

    private func pressed(pause: Bool) {
        guard task != nil, let player else { return }
        pausedThere = pause
        if player.isPlaying == pause { player.togglePlayPause() }
    }

    private func finish() {
        if #available(iOS 26.0, *), asked != nil, let name {
            BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: name)
        }
        asked = nil
        if #available(iOS 26.0, *), let task = task as? BGContinuedProcessingTask { Self.complete(task) }
        forget()
    }

    private func forget() {
        task = nil
        shown = nil
        pausedThere = false
    }

    // MARK: - With the song

    /// On the player's own tick.
    func tick(_ player: PlaybackController) {
        guard #available(iOS 26.0, *) else { return }
        self.player = player
        guard on, let song = player.current else {
            if task != nil || asked != nil { finish() }
            return
        }
        if player.state == .stopped || player.state == .paused {
            let since = stillSince ?? Date()
            stillSince = since
            let stays = pausedThere ? Self.pausedThereSeconds : Self.pauseSeconds
            if task != nil || asked != nil, Date().timeIntervalSince(since) > stays { finish() }
            return
        }
        if stillSince != nil {
            stillSince = nil
            asksAway = task == nil
        }
        if player.isPlaying { pausedThere = false }
        reader.read(player.lyrics)
        guard let task = task as? BGContinuedProcessingTask else {
            if let asked, Date().timeIntervalSince(asked) > 15 {
                finish()
                if UIApplication.shared.applicationState == .active { refused(String(localized: "iOS did not start it")) }
            }
            let open = UIApplication.shared.applicationState == .active
            guard asked == nil, reader.timed, player.isPlaying, open ? Date() >= retryAfter : asksAway else { return }
            asksAway = false
            let words = self.words(song, player)
            ask(title: words.title, subtitle: words.subtitle, away: !open)
            return
        }
        // Resumed in the app: its own button says so again.
        if player.isPlaying, task.progress.isPaused { task.progress.resume() }
        update(task, song, player)
    }

    /// The song's name and artist stand in where there are no words.
    private func words(_ song: QueueEntry, _ player: PlaybackController) -> (title: String, subtitle: String) {
        guard reader.timed else { return (song.title, song.artist) }
        let sung = reader.sungInPieces(by: player, room: Self.room) { text in
            Double((text as NSString).size(withAttributes: [.font: Self.font]).width)
        }
        return (sung.line ?? "♪", sung.next ?? song.title)
    }

    @available(iOS 26.0, *)
    private func update(_ task: BGContinuedProcessingTask, _ song: QueueEntry, _ player: PlaybackController) {
        let words = self.words(song, player)
        if shown?.title != words.title || shown?.subtitle != words.subtitle {
            shown = words
            task.updateTitle(words.title, subtitle: words.subtitle)
        }
        let now = Date()
        guard stretch?.song != song.id || now.timeIntervalSince(movedAt) >= Self.step else { return }
        movedAt = now
        let progress = task.progress
        if stretch?.song != song.id {
            // A song after another begins a little way in: the count may not go
            // back, and this keeps most of the ring for the song.
            let from = progress.completedUnitCount
            let span = from < Int64.max / 100 ? max(60_000, from * 6) : 60_000
            stretch = (song.id, from, span)
            progress.totalUnitCount = from + span
        }
        guard let stretch else { return }
        let part = player.duration > 0 ? min(1, max(0, player.livePosition(at: now) / player.duration)) : 0
        // Never quite done, and never standing still: a stream that waits for the
        // network, a song gone back in, or one without an end moves a hair.
        let at = max(progress.completedUnitCount + 1, stretch.from + Int64(Double(stretch.span) * 0.98 * part))
        if at >= progress.totalUnitCount { progress.totalUnitCount = at + stretch.span / 50 }
        progress.completedUnitCount = at
    }
}
#endif
