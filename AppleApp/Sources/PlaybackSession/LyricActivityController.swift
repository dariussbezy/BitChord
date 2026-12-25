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
/// Holding the island open is the exception: iOS opens it for an update that
/// alerts, for a few seconds and over whatever app is in use, and an alert for
/// each line keeps it so.
///
/// The system lets an app start an activity only while it is open. One is
/// therefore started as soon as a song with timed lyrics plays, and kept across
/// songs without lyrics.
@MainActor
final class LyricActivityController {
    static let shared = LyricActivityController()
    static let settingKey = "lyrics_live_activity"
    static let staysKey = "lyrics_island_stays"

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
    private var alertedAt = Date.distantPast
    private var waiting: (words: Words, alert: Bool)?
    private var sending: (turn: Int, since: Date)?
    private var turn = 0
    private let reader = SungLineReader()
    private var retryAfter = Date.distantPast
    private var stoppedSince: Date?
    /// The listener swiped the card away: it stays away until the next launch.
    private var dismissed = false
    private var prepared = false
    /// The phone is being locked: no alert may light it up again.
    private var quietUntil = Date.distantPast

    /// As many lines as an update carries, and after how many of them the next
    /// is sent. The small island has the words of only the first few.
    private static let carried = 10, spent = 3
    /// Of the four kilobytes an update may have.
    private static let roomForText = 2_400
    /// A line sooner than this after an alert finds the island still open, and
    /// one that lasts longer than this needs another to keep it so.
    private static let alertGap: TimeInterval = 2.5, alertHold: TimeInterval = 4.5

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
                start(song, player)
            }
            return
        }
        guard activity != nil else { return }
        follow(song, player)
    }

    /// The phone is being locked, or is.
    var locking: Bool { Date() < quietUntil || !UIApplication.shared.isProtectedDataAvailable }

    /// The pin in the opened island.
    func pin(_ player: PlaybackController) {
        PlatformSettings.shared.putBoolean(key: Self.staysKey, value: !Self.stays)
        guard activity != nil, let song = player.current else { return }
        send(compose(song, player), alert: false)
    }

    private static var stays: Bool {
        PlatformSettings.shared.getBoolean(key: staysKey, default: true)
    }

    // MARK: - What is sent, and when

    private func follow(_ song: QueueEntry, _ player: PlaybackController) {
        let now = Date(), clock = reader.clock(player), found = reader.number(at: clock)
        let turned = found != row
        row = found
        let hold = holdsOpen(player) && wantsAlert(turned: turned, sung: reader.timed && found >= 0, now: now)
        guard hold || outdated(song, player, clock: clock, turned: turned, now: now) else { return }
        if hold { alertedAt = now }
        send(compose(song, player), alert: hold)
    }

    private func holdsOpen(_ player: PlaybackController) -> Bool {
        // Only over an app in use, and not next to the floating window.
        Self.stays && player.isPlaying && UIApplication.shared.applicationState == .background
            && !locking && !LyricsWindow.shared.open
    }

    private func wantsAlert(turned: Bool, sung: Bool, now: Date) -> Bool {
        guard sung else { return false }
        let since = now.timeIntervalSince(alertedAt)
        return turned ? since > Self.alertGap : since > Self.alertHold
    }

    private func outdated(_ song: QueueEntry, _ player: PlaybackController, clock: Int64, turned: Bool, now: Date) -> Bool {
        guard let sent, sent.song == song.id, sent.edition == reader.edition, sent.playing == player.isPlaying,
              sent.rate == player.effectivePlaybackRate, sent.words.stays == Self.stays else { return true }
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
        func line(_ step: SungLineReader.Script.Step) -> Words.Line {
            Words.Line(
                row: step.number, from: now.addingTimeInterval(Double(step.ms - clock) / 1000 / max(rate, 0.1)),
                text: step.line.map { String($0.prefix(160)) }
            )
        }
        var words = Words(now: line(script.now), ahead: [], next: nil, stays: Self.stays)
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
    private func send(_ next: Sent, alert: Bool) {
        sent = next
        waiting = (next.words, alert || waiting?.alert == true)
        if let sending, Date().timeIntervalSince(sending.since) < 5 { return }
        turn += 1
        let mine = turn
        sending = (mine, Date())
        Task { [weak self] in
            while let self, self.sending?.turn == mine, let next = self.waiting, let activity = self.activity {
                self.waiting = nil
                let began = Date()
                self.sending = (mine, began)
                await activity.update(
                    Self.content(next.words), alertConfiguration: next.alert ? Self.alert(next.words) : nil
                )
                let took = Date().timeIntervalSince(began)
                if took > 2 { PlaybackDebugLog.shared.record("lyric activity update took \(Int(took)) s") }
            }
            if let self, self.sending?.turn == mine { self.sending = nil }
        }
    }

    /// Opens the island. Its sound is a tenth of a second of silence: iOS wants
    /// one, and its own would play over the song. The words are for a watch.
    private static func alert(_ words: Words) -> AlertConfiguration {
        AlertConfiguration(title: "Lyrics", body: "\(words.now.text ?? "♪")", sound: .named("LyricSilence.wav"))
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
        // These live as long as the app, so the observers are never removed.
        _ = NotificationCenter.default.addObserver(
            forName: UIApplication.protectedDataWillBecomeUnavailableNotification, object: nil, queue: .main
        ) { _ in
            // Said as the phone is locked, some ten seconds before it is so.
            MainActor.assumeIsolated { Self.shared.quietUntil = Date().addingTimeInterval(15) }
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
