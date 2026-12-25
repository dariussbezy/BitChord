#if os(iOS)
import ActivityKit
import Foundation

/// What the Dynamic Island and the Lock Screen card say about the lyrics.
///
/// iOS hands an app's updates on only every several seconds, and slower lines
/// than that are rare. Each update therefore carries the lines to come with the
/// moment each is sung, and what draws them brings them up by itself.
/// The system allows an activity four kilobytes.
struct LyricActivityAttributes: ActivityAttributes {
    struct ContentState: Codable, Hashable {
        struct Line: Codable, Hashable {
            /// Which row of the lyric it is, so that a line keeps its place from
            /// one update to the next.
            var row: Int
            var from: Date
            /// Nil in a break, and for a song without lyrics.
            var text: String?
        }

        /// The line being sung when this was sent.
        var now: Line
        /// Those after it, while the song plays.
        var ahead: [Line]
        /// The line after the last of them.
        var next: String?
        /// The island stays open while other apps are used.
        var stays: Bool
    }
}
#endif
