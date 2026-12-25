#if os(iOS)
import Foundation

/// One thing the lyric activity shows, and from when.
struct LyricPage: Identifiable, Equatable {
    let id: Int
    let from: Date
    /// Nil in a break.
    let text: String?
    /// What comes after it.
    let next: String?
}

/// One picture on the pile: a page at rest, or on its way to the place of the
/// page before it.
struct LyricSheet: Identifiable, Equatable {
    let id: Int
    let from: Date
    let page: LyricPage
    /// The page it takes over from, while it is on its way.
    var before: LyricPage?
    var progress = 1.0

    init(_ page: LyricPage) {
        id = page.id * 10
        from = page.from
        self.page = page
    }

    private init(_ page: LyricPage, after before: LyricPage, step: Int, from: Date, progress: Double) {
        id = page.id * 10 + step
        self.from = from
        self.page = page
        self.before = before
        self.progress = progress
    }

    /// An activity cannot animate by itself between two updates, so the way from
    /// one line to the next is a row of pictures, each up for one step of it.
    private static let steps = [0.26, 0.5, 0.7, 0.85, 0.95]
    static let step = 0.055
    /// The lines that get one. More are sent than are sung before the next
    /// update, and iOS keeps a timer for every picture.
    private static let moved = 5

    static func moving(_ pages: [LyricPage]) -> [LyricSheet] {
        pages.indices.flatMap { index -> [LyricSheet] in
            let page = pages[index], rest = LyricSheet(page)
            guard index > 0, index <= moved else { return [rest] }
            let before = pages[index - 1]
            let length = step * Double(steps.count)
            // Two lines almost at once: no room to move between them.
            guard page.from.timeIntervalSince(before.from) > length * 1.5 else { return [rest] }
            return steps.enumerated().map { number, progress in
                LyricSheet(
                    page, after: before, step: number + 1,
                    from: page.from.addingTimeInterval(Double(number) * step - length), progress: progress
                )
            } + [rest]
        }
    }
}

extension LyricActivityAttributes.ContentState {
    /// The lines, for where a whole one fits.
    var pages: [LyricPage] {
        let lines = [now] + ahead, names = self.names
        return lines.indices.map { index in
            let coming = lines[(index + 1)...].first { $0.text != nil }?.text ?? next
            return LyricPage(id: names[index], from: lines[index].from, text: lines[index].text, next: coming)
        }
    }

    /// One for each line. Voices that overlap can come back to the same row.
    private var names: [Int] {
        var seen: [Int: Int] = [:]
        return ([now] + ahead).map { line in
            let times = seen[line.row, default: 0]
            seen[line.row] = times + 1
            return line.row * 10 + min(times, 9)
        }
    }

    /// The same in pieces of two or three words, for beside the camera, where a
    /// line was cut off after its first ones. A line's pieces share its time by
    /// their length.
    func pieces(limit: Int = 14) -> [LyricPage] {
        let lines = [now] + ahead, names = self.names
        var made: [(id: Int, from: Date, text: String?)] = []
        for (index, line) in lines.enumerated() where made.count < limit {
            guard let text = line.text else {
                made.append((names[index] * 100, line.from, nil))
                continue
            }
            // Sung no slower than this, or a line before a wait would drag.
            var span = max(1.2, Double(text.count) * 0.15)
            if index + 1 < lines.count { span = min(span, lines[index + 1].from.timeIntervalSince(line.from)) }
            let parts = Self.split(text, most: max(1, min(5, Int(span / 0.7))))
            let letters = max(1, parts.reduce(0) { $0 + $1.count })
            var before = 0
            for (place, part) in parts.enumerated() {
                let from = line.from.addingTimeInterval(span * Double(before) / Double(letters))
                made.append((names[index] * 100 + min(place, 99), from, part))
                before += part.count
            }
        }
        made = Array(made.prefix(limit))
        return made.indices.map { index in
            LyricPage(
                id: made[index].id, from: made[index].from, text: made[index].text,
                next: made[(index + 1)...].first { $0.text != nil }?.text
            )
        }
    }

    /// Pieces of about fifteen letters, no more than `most`, broken between
    /// words, or anywhere in writing that has no spaces.
    static func split(_ text: String, most: Int) -> [String] {
        let words = text.split(separator: " ").map(String.init)
        let spaced = words.count > 1
        let units = spaced ? words : text.count > 12 && text.unicodeScalars.contains { $0.value > 0x2E7F } ? text.map(String.init) : [text]
        let room = spaced ? 15 : 8
        let total = units.reduce(0) { $0 + $1.count } + (spaced ? units.count - 1 : 0)
        let wanted = min(most, units.count, (total + room - 1) / room)
        guard wanted > 1 else { return [text] }
        var parts: [String] = [], part = "", used = 0
        for (index, unit) in units.enumerated() {
            let left = wanted - parts.count
            let share = Double(total - used) / Double(max(1, left))
            let grown = part.isEmpty ? unit : part + (spaced ? " " : "") + unit
            // The piece is closed when this unit would take it further past its
            // share than leaving it out would keep it short.
            if !part.isEmpty, left > 1, Double(grown.count) - share > share - Double(part.count),
               units.count - index >= left - 1 {
                parts.append(part)
                used += part.count + (spaced ? 1 : 0)
                part = unit
            } else {
                part = grown
            }
        }
        if !part.isEmpty { parts.append(part) }
        return parts
    }
}
#endif
