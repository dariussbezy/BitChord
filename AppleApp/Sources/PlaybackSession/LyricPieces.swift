import Foundation

/// A lyric line cut into pieces that each fit one row, for a place that shows
/// one row and no more of it. The pieces come up in turn as they are sung.
struct LyricPieces: Equatable {
    struct Piece: Equatable {
        var text: String
        /// When its first word is sung, on the song's clock.
        var startMs: Int64
    }

    var pieces: [Piece]

    /// The one being sung.
    func index(at ms: Int64) -> Int {
        max(0, (pieces.lastIndex { $0.startMs <= ms }) ?? 0)
    }

    /// Where to begin a new piece among `words`: as few pieces as fit, about as
    /// long as each other, and rather after a comma than in the middle of a
    /// thought. `width` is of the words from one to another as they are written.
    static func cuts(_ words: [String], room: Double, width: (Range<Int>) -> Double) -> [Int] {
        guard words.count > 1, width(0..<words.count) > room else { return [] }
        // The fewest pieces, by filling each.
        var least = 1, first = 0
        for end in 1...words.count where end - first > 1 && width(first..<end) > room {
            least += 1
            first = end - 1
        }
        guard least > 1 else { return [] }
        // The best way to make that many: `best[n][end]` is the cost of the words
        // before `end` in `n` pieces, and where the last of those begins.
        let count = words.count
        var best = Array(repeating: Array(repeating: (cost: Double.infinity, from: 0), count: count + 1), count: least + 1)
        best[0][0] = (0, 0)
        for n in 1...least {
            for end in n...count {
                for from in stride(from: end - 1, through: n - 1, by: -1) {
                    let taken = width(from..<end)
                    // A word too long for the room still has to go somewhere.
                    if taken > room, end - from > 1 { break }
                    guard best[n - 1][from].cost.isFinite else { continue }
                    let spare = max(0, room - taken) / room
                    let rests = end == count || words[end - 1].last.map { ",.;:!?…–—)".contains($0) } == true
                    let cost = best[n - 1][from].cost + spare * spare + (rests ? 0 : 0.12)
                    if cost < best[n][end].cost { best[n][end] = (cost, from) }
                }
            }
        }
        guard best[least][count].cost.isFinite else { return [] }
        var cuts: [Int] = [], end = count
        for n in stride(from: least, to: 0, by: -1) {
            end = best[n][end].from
            if end > 0 { cuts.append(end) }
        }
        return cuts.reversed()
    }

    /// `starts` is when each word is sung, where that is known; the others go by
    /// how far along the line they stand, from `from` until `until`.
    init(words: [String], starts: [Int64?], from: Int64, until: Int64, room: Double,
         written: ([String]) -> String, measure: (String) -> Double) {
        let cuts = Self.cuts(words, room: room) { measure(written(Array(words[$0]))) }
        let bounds = [0] + cuts + [words.count]
        let letters = Double(max(1, words.reduce(0) { $0 + $1.count }))
        var last = from
        pieces = zip(bounds, bounds.dropFirst()).map { first, end in
            var start = from
            if first > 0 {
                let before = Double(words[..<first].reduce(0) { $0 + $1.count })
                start = (starts.indices.contains(first) ? starts[first] : nil)
                    ?? from + Int64(Double(max(0, until - from)) * before / letters)
                // Never two at once, whatever the times say.
                start = max(start, last + 1)
            }
            last = start
            return Piece(text: written(Array(words[first..<end])), startMs: start)
        }
    }
}
