#if os(iOS)
import BackgroundTasks
import BitChordShared
import Foundation
import UIKit

/// The lyrics in the kind of Live Activity iOS draws for a download: the sung
/// line as its title, the coming one under it, and the song as the progress.
///
/// A trial, off until asked for. It is how Brave shows its downloads, and it may
/// stay open where an app's own activity closes at a touch; Apple does not say.
/// What it looks like is up to iOS, and so is when it ends.
///
/// Its one documented control is Stop, which iOS tells apart from its own ending
/// of the task by nothing. The song is paused for it when somebody can have
/// pressed it, on an unlocked phone. The progress is offered as one that can be
/// paused and resumed as well, for the day iOS has buttons for that.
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
    /// Paused from the activity itself, which then waits to be resumed from.
    private var pausedThere = false
    private var shown: (title: String, subtitle: String)?
    private var second: Int64 = -1
    /// Why there is nothing to see, for the menu to say.
    private(set) var problem: String?

    /// How long it outlives the song: paused in the app, and paused from it.
    private static let pauseSeconds = 5.0, pausedThereSeconds = 60.0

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

    /// From the app's init, once.
    static func register() {
        guard #available(iOS 26.0, *), !registered, let identifier else { return }
        registered = BGTaskScheduler.shared.register(forTaskWithIdentifier: identifier, using: .main) { task in
            MainActor.assumeIsolated {
                guard let task = task as? BGContinuedProcessingTask else { return task.setTaskCompleted(success: false) }
                shared.began(task)
            }
        }
    }

    @available(iOS 26.0, *)
    private func ask(title: String, subtitle: String) {
        guard Self.registered, let identifier = Self.identifier else {
            refused(String(localized: "This copy was signed under another name, so iOS does not allow it"))
            return
        }
        let request = BGContinuedProcessingTaskRequest(identifier: identifier, title: title, subtitle: subtitle)
        request.strategy = .fail
        do {
            try BGTaskScheduler.shared.submit(request)
            asked = Date()
        } catch {
            refused(error.localizedDescription)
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
        guard on, let player, let song = player.current else { return task.setTaskCompleted(success: true) }
        self.task = task
        problem = nil
        shown = nil
        second = -1
        PlaybackDebugLog.shared.record("lyric task began")
        task.expirationHandler = { [weak self, weak task] in
            Task { @MainActor in
                // Not one that has been followed by another since.
                guard let self, let task, self.task === task else { return }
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

    /// Stop was pressed, or iOS wants the task to end.
    private func stopped() {
        let byHand = UIApplication.shared.applicationState != .active && UIApplication.shared.isProtectedDataAvailable
        PlaybackDebugLog.shared.record("lyric task stopped\(byHand ? ", the song with it" : "")")
        task?.setTaskCompleted(success: false)
        forget()
        if byHand, let player, player.isPlaying { player.togglePlayPause() }
    }

    private func pressed(pause: Bool) {
        guard task != nil, let player else { return }
        pausedThere = pause
        if player.isPlaying == pause { player.togglePlayPause() }
    }

    private func finish() {
        if #available(iOS 26.0, *), asked != nil, let identifier = Self.identifier {
            BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: identifier)
        }
        asked = nil
        task?.setTaskCompleted(success: true)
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
        stillSince = nil
        if player.isPlaying { pausedThere = false }
        reader.read(player.lyrics)
        guard let task = task as? BGContinuedProcessingTask else {
            if let asked, Date().timeIntervalSince(asked) > 15 {
                finish()
                refused(String(localized: "iOS did not start it"))
            }
            // It may only be asked for while the app is open.
            guard asked == nil, reader.timed, player.isPlaying, Date() >= retryAfter,
                  UIApplication.shared.applicationState == .active else { return }
            let words = self.words(song, player)
            ask(title: words.title, subtitle: words.subtitle)
            return
        }
        // Resumed in the app: its own button says so again.
        if player.isPlaying, task.progress.isPaused { task.progress.resume() }
        update(task, song, player)
    }

    /// The song's name and artist stand in where there are no words.
    private func words(_ song: QueueEntry, _ player: PlaybackController) -> (title: String, subtitle: String) {
        guard reader.timed else { return (song.title, song.artist) }
        let sung = reader.sung(by: player)
        return (sung.line ?? "♪", sung.next ?? song.title)
    }

    @available(iOS 26.0, *)
    private func update(_ task: BGContinuedProcessingTask, _ song: QueueEntry, _ player: PlaybackController) {
        let words = self.words(song, player)
        if shown?.title != words.title || shown?.subtitle != words.subtitle {
            shown = words
            task.updateTitle(words.title, subtitle: words.subtitle)
        }
        // Never quite done: a finished progress is a finished task.
        let length = max(2, Int64(player.duration)), at = min(length - 1, max(0, Int64(player.livePosition(at: Date()))))
        guard at != second else { return }
        second = at
        if task.progress.totalUnitCount != length { task.progress.totalUnitCount = length }
        task.progress.completedUnitCount = at
    }
}
#endif
