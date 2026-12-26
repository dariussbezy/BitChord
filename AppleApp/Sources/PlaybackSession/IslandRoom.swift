#if os(iOS)
import Foundation
import UIKit

/// Leaves the Dynamic Island to the lyrics while they are there.
///
/// iOS shows one of the two things an app has in the island at full width, and
/// the player wins it over the words at the first touch. The only way for an app
/// to have no player there is to play alongside other apps, and then the Lock
/// Screen and the headphone buttons have none either. So it is done for just as
/// long as the words are up over another app, and taken back when the phone is
/// locked, when the song stops and when BitChord is opened.
@MainActor
final class IslandRoom {
    static let shared = IslandRoom()

    private static let state = Flag()
    /// Read by the audio session's own queue.
    nonisolated static var cleared: Bool { state.value }

    private final class Flag: @unchecked Sendable {
        private let lock = NSLock()
        private var on = false
        var value: Bool {
            get { lock.withLock { on } }
            set { lock.withLock { on = newValue } }
        }
    }

    private var away = 0
    /// iOS did not let the player come back with the app away: it does when the
    /// app is opened.
    private var stuck = false

    /// On the player's own tick.
    func tick(_ player: PlaybackController) {
        let gone = UIApplication.shared.applicationState == .background
        away = gone ? away + 1 : 0
        // Not at once: locking the phone looks the same for a moment.
        let wanted = away >= 2 && Customize.islandHasOnlyLyrics && !LyricActivityController.shared.locking
            && (player.isPlaying || player.isBuffering)
            && (LyricProgressTask.shared.shows || LyricActivityController.shared.shows)
        guard wanted != Self.cleared else { return }
        // Another app's sound would be cut off by the player coming back.
        if !wanted, gone, AudioSessionManager.isOtherAudioPlaying { return }
        set(wanted, player)
    }

    /// The app is open again, and about to take the audio session up.
    func opened(_ player: PlaybackController) {
        away = 0
        stuck = false
        if Self.cleared { set(false, player) }
    }

    private func set(_ cleared: Bool, _ player: PlaybackController) {
        guard cleared || !stuck else { return }
        let gone = UIApplication.shared.applicationState == .background
        Self.state.value = cleared
        player.nowPlayingHidden = cleared
        Task { [weak self] in
            let done = await AudioSessionManager.changeMixing()
            guard !done, !cleared, gone, let self, !Self.cleared else { return }
            self.giveUp()
        }
    }

    /// iOS stopped the song for wanting the player back with the app away. True
    /// when that is what it was: the song goes on, and the player waits.
    func tookBack(_ player: PlaybackController) -> Bool {
        guard !Self.cleared, !stuck, AudioSessionManager.sharingJustChanged,
              UIApplication.shared.applicationState == .background, Customize.islandHasOnlyLyrics else { return false }
        giveUp()
        player.outputRouteChanged()
        return true
    }

    private func giveUp() {
        PlaybackDebugLog.shared.record("island: iOS keeps the player hidden until the app is opened")
        stuck = true
        Self.state.value = true
    }
}
#endif
