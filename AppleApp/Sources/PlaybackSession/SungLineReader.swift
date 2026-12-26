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

    /// What a lyric does from one moment on, for a place that cannot be told
    /// every time a line changes.
    struct Script {
        struct Step {
            var number: Int
            var ms: Int64
            var line: String?
        }

        /// The line at that moment, and when it began.
        var now: Step
        var ahead: [Step] = []
        /// The line after the last of those.
        var next: String?
        /// There is no change left after those.
        var whole = false
    }

    private var timeline: LyricTimeline?
    private var lines: [LyricLineDto] = []
    private var starts: [Int64] = []
    /// Lines already cut into pieces, for one room and one measure.
    private var cut: [Int: LyricPieces] = [:]
    /// Goes up with every new lyric, or new timing of one.
    private(set) var edition = 0

    /// The lyric on hand says when its lines are sung.
    var timed: Bool { timeline != nil }

    /// Prepared once per lyric, not once per question.
    func read(_ lines: [LyricLineDto]) {
        if self.lines.count == lines.count, zip(self.lines, lines).allSatisfy({ $0 === $1 }) { return }
        self.lines = lines
        cut = [:]
        timeline = !lines.isEmpty && LyricFocus.shared.isSynced(lines: lines)
            ? LyricTimeline(lines: lines, synced: true) : nil
        starts = timeline == nil ? [] : LyricTimeline.startTimes(lines)
        edition += 1
    }

    /// Where the song is, on the lyric's own clock.
    func clock(_ player: PlaybackController) -> Int64 {
        max(0, Int64(player.livePosition(at: Date()) * 1000) - Int64(LyricsOffsetBridge.offsetMs()))
    }

    /// The row being sung, or the break; -1 before the first line.
    func number(at ms: Int64) -> Int {
        guard let focus = timeline?.focus(at: ms, document: nil) else { return -1 }
        return focus.active.isEmpty ? focus.gap ?? -1 : focus.lead
    }

    func sung(by player: PlaybackController) -> Lines {
        guard timeline != nil else { return Lines() }
        let row = number(at: clock(player))
        return Lines(line: text(at: row), next: text(after: row))
    }

    /// The same for a place with one row for each, `room` wide: a longer line
    /// comes in pieces as it is sung, the next of them as what is next.
    func sungInPieces(by player: PlaybackController, room: Double, measure: (String) -> Double) -> Lines {
        guard timeline != nil else { return Lines() }
        let ms = clock(player), row = number(at: ms)
        let coming = { [self] () -> String? in
            lines.indices.first { $0 > row && !lines[$0].isGap }.flatMap { pieces(of: $0, room: room, measure: measure)?.pieces.first?.text }
        }
        guard let line = pieces(of: row, room: room, measure: measure) else { return Lines(line: nil, next: coming()) }
        let now = line.index(at: ms)
        return Lines(line: line.pieces[now].text, next: now + 1 < line.pieces.count ? line.pieces[now + 1].text : coming())
    }

    private func pieces(of row: Int, room: Double, measure: (String) -> Double) -> LyricPieces? {
        if let made = cut[row] { return made }
        guard let text = text(at: row) else { return nil }
        let line = lines[row], start = starts.indices.contains(row) ? starts[row] : line.timeMs
        let timed = line.words.filter { !$0.text.trimmingCharacters(in: .whitespaces).isEmpty }
        let words = timed.isEmpty ? text.split(whereSeparator: \.isWhitespace).map(String.init)
            : timed.map { $0.text.trimmingCharacters(in: .whitespaces) }
        // Until its known end, or for most of the way to the next line.
        let next = row + 1 < starts.count ? starts[row + 1] : start + 6_000
        let until = line.hasKnownEnd && line.endMs > start ? line.endMs : start + min(6_000, max(0, next - start) * 9 / 10)
        let made = LyricPieces(
            words: words, starts: timed.map { $0.startMs > 0 ? $0.startMs : nil }, from: start, until: until,
            room: room, written: LyricLetters.text, measure: measure
        )
        cut[row] = made
        return made
    }

    /// The line at `ms`, and up to `count` changes within the next two minutes.
    func script(from ms: Int64, count: Int) -> Script {
        var row = number(at: ms)
        var script = Script(now: .init(
            number: row, ms: starts.indices.contains(row) ? starts[row] : ms, line: text(at: row)
        ))
        var at = ms
        while script.ahead.count < count, at < ms + 120_000 {
            guard let change = timeline?.nextChange(after: at) else { script.whole = true; break }
            at = change
            let coming = number(at: at)
            guard coming != row else { continue }
            row = coming
            script.ahead.append(.init(number: row, ms: at, line: text(at: row)))
        }
        script.next = text(after: row)
        return script
    }

    /// Seconds until another line is due, by the song's own clock.
    func untilNext(_ player: PlaybackController) -> Double? {
        let now = clock(player)
        return timeline?.nextChange(after: now).map { Double($0 - now) / 1000 }
    }

    private func text(at index: Int) -> String? {
        guard lines.indices.contains(index) else { return nil }
        let text = lines[index].text.trimmingCharacters(in: .whitespacesAndNewlines)
        return text.isEmpty ? nil : text
    }

    private func text(after index: Int) -> String? {
        lines.indices.first { $0 > index && !lines[$0].isGap }.flatMap { text(at: $0) }
    }
}
