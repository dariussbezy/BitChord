import BitChordShared
import Foundation

/// The line being sung and the one after it, for what shows lyrics away from
/// the player: the Dynamic Island and the floating window.
@MainActor
final class SungLineReader {
    struct Lines: Equatable {
        /// Nil in a break, and for a song without timed lyrics.
        var line: String?
        var next: String?
    }

    private var timeline: LyricTimeline?
    private var lines: [LyricLineDto] = []

    /// The lyric on hand says when its lines are sung.
    var timed: Bool { timeline != nil }

    /// Prepared once per lyric, not once per question.
    func read(_ lines: [LyricLineDto]) {
        if self.lines.count == lines.count, zip(self.lines, lines).allSatisfy({ $0 === $1 }) { return }
        self.lines = lines
        timeline = !lines.isEmpty && LyricFocus.shared.isSynced(lines: lines)
            ? LyricTimeline(lines: lines, synced: true) : nil
    }

    private func clock(_ player: PlaybackController, leadMs: Int64) -> Int64 {
        max(0, Int64(player.livePosition(at: Date()) * 1000) - Int64(LyricsOffsetBridge.offsetMs()) + leadMs)
    }

    /// `leadMs` ahead of the song, for the time a line takes to be shown.
    func sung(by player: PlaybackController, leadMs: Int64 = 0) -> Lines {
        guard let timeline else { return Lines() }
        let focus = timeline.focus(at: clock(player, leadMs: leadMs), document: nil)
        var out = Lines()
        let from: Int
        if focus.active.isEmpty {
            from = focus.gap.map { $0 + 1 } ?? focus.lead
        } else {
            out.line = text(at: focus.lead)
            from = focus.lead + 1
        }
        if let next = lines.indices.first(where: { $0 >= from && !lines[$0].isGap }) { out.next = text(at: next) }
        return out
    }

    /// Seconds until another line is due, by the song's own clock.
    func untilNext(_ player: PlaybackController) -> Double? {
        let now = clock(player, leadMs: 0)
        return timeline?.nextChange(after: now).map { Double($0 - now) / 1000 }
    }

    private func text(at index: Int) -> String? {
        guard lines.indices.contains(index) else { return nil }
        let text = lines[index].text.trimmingCharacters(in: .whitespacesAndNewlines)
        return text.isEmpty ? nil : text
    }
}
