#if os(iOS)
import ActivityKit
import BitChordShared
import Foundation
import UIKit

/// Sends the lines of the song to the Dynamic Island and the Lock Screen.
///
/// It rides the player's own quarter-second tick, so it adds no timer, and it
/// says something only while the app is not on screen: the system never shows an
/// app its own activity.
///
/// iOS lets only an update every several seconds through, which left an old
/// line standing. So each one carries the lines to come and when they are sung,
/// and another is sent only when those run low or the song did something else.
///
/// None of them alerts. An alert is the one thing that opens the island over
/// another app, but only for seconds, and the phone vibrates for each: the
/// floating window is for words that stay (`LyricsWindow`).
///
/// The system lets an app start an activity only while it is open. One is
/// therefore started as soon as a song with timed lyrics plays, and kept across
/// songs without lyrics.
///
/// It goes when the song is paused for longer than a moment. iOS stops the app
/// itself soon after that, and an activity nobody ends stays up for hours. One
/// that went while the app was away is back once the app is opened.
@MainActor
final class LyricActivityController {
    static let shared = LyricActivityController()
    static let settingKey = "lyrics_live_activity"

    typealias Words = LyricActivityAttributes.ContentState

    /// What was sent last, and what the song was doing.
    private struct Sent {
        var words: Words
        var song: String
        var edition: Int
        var playing: Bool
        var rate: Double
        var clock: Int64
        var at: Date
        var whole: Bool
    }

    private var activity: Activity<LyricActivityAttributes>?
    private var sent: Sent?
    /// The row the last tick found.
    private var row: Int?
    private var waiting: Words?
    private var sending: (turn: Int, since: Date)?
    private var turn = 0
    private let reader = SungLineReader()
    private var retryAfter = Date.distantPast
    /// Since when nothing plays.
    private var stillSince: Date?
    /// The song went on again after its words had gone.
    private var asksAway = false
    /// Asks iOS for the seconds it takes to take a paused song's words away.
    private var leaving = UIBackgroundTaskIdentifier.invalid
    /// The listener swiped the card away: it stays away until the next launch.
    private var dismissed = false
    private var prepared = false
    private var lockedAt = Date.distantPast

    /// As many lines as an update carries, and after how many of them the next
    /// is sent. The small island has the words of only the first few.
    private static let carried = 10, spent = 3
    /// How long the words of a paused song stay.
    private static let pauseSeconds = 5.0
    /// Of the four kilobytes an update may have.
    private static let roomForText = 2_400

    /// Off until the listener asks for it.
    var on: Bool { PlatformSettings.shared.getBoolean(key: Self.settingKey, default: false) }

    /// The words are in the island.
    var shows: Bool { activity != nil && sent?.playing != false }

    /// From the player's menu. It shows with the next tick.
    func set(_ on: Bool) {
        PlatformSettings.shared.putBoolean(key: Self.settingKey, value: on)
        dismissed = false
        retryAfter = .distantPast
    }

    func tick(_ player: PlaybackController) {
        if !prepared { prepare() }
        guard on,
              let song = player.current else { end(); return }
        // Between two songs it stands still for a moment too, and an activity
        // ended in the background cannot be started again there.
        if player.state == .stopped || player.state == .paused {
            let since = stillSince ?? Date()
            stillSince = since
            guard activity != nil else { return }
            hold()
            if Date().timeIntervalSince(since) > (player.state == .paused ? Self.pauseSeconds : 4) {
                end()
            } else if player.state == .paused, UIApplication.shared.applicationState != .active {
                // The lines sent count on by themselves: these stand still.
                reader.read(player.lyrics)
                follow(song, player)
            }
            return
        }
        if stillSince != nil {
            stillSince = nil
            asksAway = activity == nil
            letGo()
        }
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
                start(song, player)
            }
            return
        }
        if activity == nil, asksAway, reader.timed, player.isPlaying {
            // iOS may refuse one with the app away. Asked once, and otherwise
            // when the app is next open.
            asksAway = false
            start(song, player)
            retryAfter = .distantPast
        }
        guard activity != nil else { return }
        follow(song, player)
    }

    /// The phone is being locked, or is.
    var locking: Bool { Date().timeIntervalSince(lockedAt) < 15 || !UIApplication.shared.isProtectedDataAvailable }

    // MARK: - What is sent, and when

    private func follow(_ song: QueueEntry, _ player: PlaybackController) {
        let now = Date(), clock = reader.clock(player), found = reader.number(at: clock)
        let turned = found != row
        row = found
        guard outdated(song, player, clock: clock, turned: turned, now: now) else { return }
        send(compose(song, player))
    }

    private func outdated(_ song: QueueEntry, _ player: PlaybackController, clock: Int64, turned: Bool, now: Date) -> Bool {
        guard let sent, sent.song == song.id, sent.edition == reader.edition, sent.playing == player.isPlaying,
              sent.rate == player.effectivePlaybackRate else { return true }
        let passed = now.timeIntervalSince(sent.at)
        let expected = sent.clock + (sent.playing ? Int64(passed * 1000 * sent.rate) : 0)
        // Somewhere else in the song than the lines sent count on. A stream that
        // stands still drifts all the time, and is not worth an update each tick.
        let drift = abs(expected - clock)
        if drift > 400, drift > 2_000 || passed > 2 { return true }
        // Before the words sent last are taken for old ones.
        if sent.playing, passed > 150 { return true }
        guard turned else { return false }
        let left = sent.words.ahead.filter { $0.from > now }.count
        return left > 0 ? sent.words.ahead.count - left >= Self.spent : !sent.whole
    }

    private func compose(_ song: QueueEntry, _ player: PlaybackController) -> Sent {
        let now = Date(), clock = reader.clock(player), rate = player.effectivePlaybackRate
        let script = reader.script(from: clock, count: player.isPlaying ? Self.carried : 0)
        let known = sent.map { [$0.words.now] + $0.words.ahead } ?? []
        func line(_ step: SungLineReader.Script.Step) -> Words.Line {
            let text = step.line.map { String($0.prefix(160)) }
            let from = now.addingTimeInterval(Double(step.ms - clock) / 1000 / max(rate, 0.1))
            // A line already sent keeps its moment to the letter: one that moved
            // by a hair would be drawn anew, and blink.
            let same = known.first { $0.row == step.number && $0.text == text && abs($0.from.timeIntervalSince(from)) < 0.3 }
            return same ?? Words.Line(row: step.number, from: from, text: text)
        }
        var words = Words(now: line(script.now), ahead: [], next: nil)
        var room = Self.roomForText - (words.now.text?.utf8.count ?? 0)
        for step in script.ahead {
            let coming = line(step)
            room -= coming.text?.utf8.count ?? 0
            guard room > 0 else { break }
            words.ahead.append(coming)
        }
        let all = words.ahead.count == script.ahead.count
        words.next = (all ? script.next : script.ahead[words.ahead.count...].first { $0.line != nil }?.line)
            .map { String($0.prefix(160)) }
        return Sent(
            words: words, song: song.id, edition: reader.edition, playing: player.isPlaying, rate: rate,
            clock: clock, at: now, whole: all && script.whole
        )
    }

    private func start(_ song: QueueEntry, _ player: PlaybackController) {
        guard !dismissed, Date() >= retryAfter, ActivityAuthorizationInfo().areActivitiesEnabled else { return }
        let first = compose(song, player)
        do {
            activity = try Activity.request(
                attributes: LyricActivityAttributes(), content: Self.content(first.words), pushType: nil
            )
            sent = first
        } catch {
            retryAfter = Date().addingTimeInterval(60)
            PlaybackDebugLog.shared.record("lyric activity refused: \(error.localizedDescription)")
        }
    }

    /// One update at a time, and only the newest of those that waited. One that
    /// takes the system too long is not waited for.
    private func send(_ next: Sent) {
        sent = next
        waiting = next.words
        if let sending, Date().timeIntervalSince(sending.since) < 5 { return }
        turn += 1
        let mine = turn
        sending = (mine, Date())
        Task { [weak self] in
            while let self, self.sending?.turn == mine, let next = self.waiting, let activity = self.activity {
                self.waiting = nil
                let began = Date()
                self.sending = (mine, began)
                await activity.update(Self.content(next))
                let took = Date().timeIntervalSince(began)
                if took > 2 { PlaybackDebugLog.shared.record("lyric activity update took \(Int(took)) s") }
            }
            if let self, self.sending?.turn == mine { self.sending = nil }
        }
    }

    private static func content(_ words: Words) -> ActivityContent<Words> {
        // After this long without news the words are no longer shown.
        ActivityContent(state: words, staleDate: (words.ahead.last?.from ?? Date()).addingTimeInterval(240))
    }

    private func forget() {
        activity = nil
        sent = nil
        row = nil
        waiting = nil
    }

    private func end() {
        guard let activity else { return }
        forget()
        Task {
            await activity.end(nil, dismissalPolicy: .immediate)
            letGo()
        }
    }

    /// Keeps the app running until the words of a song that stands still are
    /// away: iOS would stop it before.
    private func hold() {
        guard leaving == .invalid else { return }
        leaving = UIApplication.shared.beginBackgroundTask(withName: "lyric activity") { [weak self] in
            MainActor.assumeIsolated {
                self?.end()
                self?.letGo()
            }
        }
    }

    private func letGo() {
        guard leaving != .invalid else { return }
        UIApplication.shared.endBackgroundTask(leaving)
        leaving = .invalid
    }

    private func prepare() {
        prepared = true
        // A card left by a copy of the app that was killed.
        Task {
            for old in Activity<LyricActivityAttributes>.activities where old.id != self.activity?.id {
                await old.end(nil, dismissalPolicy: .immediate)
            }
        }
        // These live as long as the app, so the observers are never removed.
        _ = NotificationCenter.default.addObserver(
            forName: UIApplication.protectedDataWillBecomeUnavailableNotification, object: nil, queue: .main
        ) { _ in
            // Said as the phone is locked, some ten seconds before it is so.
            MainActor.assumeIsolated { Self.shared.lockedAt = Date() }
        }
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
