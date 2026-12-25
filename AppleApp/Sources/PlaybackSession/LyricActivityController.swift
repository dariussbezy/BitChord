#if os(iOS)
import ActivityKit
import BitChordShared
import Foundation
import UIKit

/// Sends the line being sung to the Dynamic Island and the Lock Screen.
///
/// It rides the player's own quarter-second tick, so it adds no timer, and it
/// says something only when the line changes and the app is not on screen: the
/// system never shows an app its own activity.
///
/// The system lets an app start an activity only while it is open. One is
/// therefore started as soon as a song with timed lyrics plays, and kept across
/// songs without lyrics, where it shows the title.
@MainActor
final class LyricActivityController {
    static let shared = LyricActivityController()
    static let settingKey = "lyrics_live_activity"

    typealias Words = LyricActivityAttributes.ContentState

    private var activity: Activity<LyricActivityAttributes>?
    private var shown: Words?
    private var waiting: Words?
    private var sending: Task<Void, Never>?
    private let reader = SungLineReader()
    private var retryAfter = Date.distantPast
    private var stoppedSince: Date?
    /// The listener swiped the card away: it stays away until the next launch.
    private var dismissed = false
    private var prepared = false

    /// How far ahead a line is sent, for the time the system takes to draw it.
    private static let leadMs: Int64 = 350
    /// After this long without news the words are no longer shown.
    private static let staleAfter: TimeInterval = 20 * 60

    func tick(_ player: PlaybackController) {
        if !prepared { prepare() }
        guard PlatformSettings.shared.getBoolean(key: Self.settingKey, default: true),
              let song = player.current else { end(); return }
        if player.state == .stopped {
            // Between two songs this lasts a moment, and an activity ended in
            // the background cannot be started again there.
            let since = stoppedSince ?? Date()
            stoppedSince = since
            if Date().timeIntervalSince(since) > 4 { end() }
            return
        }
        stoppedSince = nil
        switch activity?.activityState {
        case .dismissed: dismissed = true; forget()
        case .ended: forget()
        default: break
        }

        reader.read(player.lyrics)
        guard UIApplication.shared.applicationState != .active else {
            if !reader.timed {
                if !player.lyricsLoading { end() }
            } else if activity == nil, player.isPlaying {
                start(words(for: song, player))
            }
            return
        }
        guard activity != nil else { return }
        send(words(for: song, player))
    }

    private func words(for song: QueueEntry, _ player: PlaybackController) -> Words {
        let sung = reader.sung(by: player, leadMs: player.isPlaying ? Self.leadMs : 0)
        return Words(
            title: String(song.title.prefix(120)), artist: String(song.artist.prefix(120)),
            line: sung.line.map { String($0.prefix(200)) }, next: sung.next.map { String($0.prefix(200)) },
            playing: player.isPlaying || player.isBuffering
        )
    }

    private func start(_ words: Words) {
        guard !dismissed, Date() >= retryAfter, ActivityAuthorizationInfo().areActivitiesEnabled else { return }
        do {
            activity = try Activity.request(
                attributes: LyricActivityAttributes(), content: Self.content(words), pushType: nil
            )
            shown = words
        } catch {
            retryAfter = Date().addingTimeInterval(60)
            PlaybackDebugLog.shared.record("lyric activity refused: \(error.localizedDescription)")
        }
    }

    /// One update at a time, and only the newest of those that waited.
    private func send(_ words: Words) {
        guard words != shown else { return }
        shown = words
        waiting = words
        guard sending == nil else { return }
        sending = Task { [weak self] in
            while let self, let words = self.waiting, let activity = self.activity {
                self.waiting = nil
                await activity.update(Self.content(words))
            }
            self?.sending = nil
        }
    }

    private static func content(_ words: Words) -> ActivityContent<Words> {
        ActivityContent(state: words, staleDate: Date().addingTimeInterval(staleAfter))
    }

    private func forget() {
        activity = nil
        shown = nil
        waiting = nil
    }

    private func end() {
        guard let activity else { return }
        forget()
        Task { await activity.end(nil, dismissalPolicy: .immediate) }
    }

    private func prepare() {
        prepared = true
        // A card left by a copy of the app that was killed.
        Task {
            for old in Activity<LyricActivityAttributes>.activities where old.id != self.activity?.id {
                await old.end(nil, dismissalPolicy: .immediate)
            }
        }
        // Lives as long as the app, so the observer is never removed.
        _ = NotificationCenter.default.addObserver(
            forName: UIApplication.willTerminateNotification, object: nil, queue: nil
        ) { _ in
            let ended = DispatchSemaphore(value: 0)
            Task.detached {
                for activity in Activity<LyricActivityAttributes>.activities {
                    await activity.end(nil, dismissalPolicy: .immediate)
                }
                ended.signal()
            }
            _ = ended.wait(timeout: .now() + 1)
        }
    }
}
#endif
