#if os(iOS)
import ActivityKit
import Foundation

/// What the Dynamic Island and the Lock Screen card say about the lyrics.
/// Words only: the cover is read from [WidgetSnapshot], and the system allows
/// an activity four kilobytes.
struct LyricActivityAttributes: ActivityAttributes {
    struct ContentState: Codable, Hashable {
        var title: String
        var artist: String
        /// The line being sung. Nil in a break, and for a song without lyrics.
        var line: String?
        /// The line after it.
        var next: String?
        var playing: Bool
    }
}
#endif
