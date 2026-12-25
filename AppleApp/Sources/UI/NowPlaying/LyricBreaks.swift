import CoreText
import SwiftUI
#if os(iOS)
import UIKit
private typealias LyricFont = UIFont
#else
import AppKit
private typealias LyricFont = NSFont
#endif

/// How a page sets its lyric lines: how wide they may be, and in what type.
struct LyricSetting: Equatable {
    var width: CGFloat
    /// The size on screen, with the reader's text size already in it.
    var size: CGFloat
    /// The reader has Bold Text on.
    var bolder = false
    /// The one-line strip's type, not the page's.
    var strip = false

    fileprivate func font(size: CGFloat) -> CTFont {
        let weight: LyricFont.Weight = strip ? (bolder ? .bold : .semibold) : (bolder ? .black : .heavy)
        let plain = LyricFont.systemFont(ofSize: size, weight: weight)
        guard strip, let rounded = plain.fontDescriptor.withDesign(.rounded) else { return plain as CTFont }
        #if os(iOS)
        return UIFont(descriptor: rounded, size: size) as CTFont
        #else
        return (NSFont(descriptor: rounded, size: size) ?? plain) as CTFont
        #endif
    }
}

/// Where a lyric's line is broken, decided once.
///
/// A line is drawn in two ways: as text while it waits, and as pictures of its
/// words while it is sung. Left to break by themselves the two did not agree
/// when a word only just fitted, and that word changed rows as the singing
/// reached the line and again as it left. Both are given the breaks made here,
/// and neither may make its own.
enum LyricBreaks {
    enum Piece: Equatable {
        /// What stands between two words: nothing to light.
        case between(String)
        /// A word, or a part of one that had to be broken, and which it is.
        case word(String, Int)
    }

    /// Where new rows begin, in UTF-16 units of `text`.
    static func places(in text: String, setting: LyricSetting, size: CGFloat) -> [Int] {
        guard setting.width > size else { return [] }
        let string = NSAttributedString(string: text, attributes: [
            NSAttributedString.Key(kCTFontAttributeName as String): setting.font(size: size)
        ])
        let typesetter = CTTypesetterCreateWithAttributedString(string)
        var places: [Int] = [], start = 0
        while start < string.length {
            let count = CTTypesetterSuggestLineBreak(typesetter, start, Double(setting.width))
            guard count > 0 else { break }
            start += count
            if start < string.length { places.append(start) }
        }
        return places
    }

    /// The words of a line with a new row at each of `places`, which count in
    /// UTF-16 units of the line as ``LyricLetters/text(_:)`` writes it.
    static func pieces(_ words: [String], at places: [Int]) -> [Piece] {
        var out: [Piece] = [], left = places[...], at = 0
        for (index, word) in words.enumerated() {
            if index > 0 {
                let space = !LyricLetters.joined(words[index - 1], word)
                if space { at += 1 }
                if left.first == at {
                    // The space a row ends with gives way to the new row.
                    left.removeFirst()
                    out.append(.between("\n"))
                } else if space {
                    out.append(.between(" "))
                }
            }
            let end = at + word.utf16.count
            var rest = word[...]
            while let place = left.first, place < end {
                left.removeFirst()
                let cut = String.Index(utf16Offset: place - at, in: word)
                guard cut > rest.startIndex else { continue }
                var row = rest[..<cut]
                while row.last == " " { row.removeLast() }
                if !row.isEmpty { out.append(.word(String(row), index)) }
                out.append(.between("\n"))
                rest = word[cut...]
            }
            if !rest.isEmpty { out.append(.word(String(rest), index)) }
            at = end
        }
        return out
    }

    /// `text` with its rows apart.
    static func broken(_ text: String, at places: [Int]) -> String {
        guard !places.isEmpty else { return text }
        return pieces([text], at: places).reduce(into: "") { line, piece in
            switch piece {
            case .between(let gap): line += gap
            case .word(let word, _): line += word
            }
        }
    }
}

extension LyricRow {
    /// The same row with its lines broken for `setting`.
    func set(for setting: LyricSetting) -> LyricRow {
        guard !isGap else { return self }
        var row = self
        let places = LyricBreaks.places(in: leadText, setting: setting, size: setting.size)
        if !places.isEmpty {
            row.leadText = LyricBreaks.broken(leadText, at: places)
            if leadSwept != nil { row.leadSwept = PreparedLyrics.swept(leadWords, at: places) }
        }
        if let backingText {
            let places = LyricBreaks.places(in: backingText, setting: setting, size: setting.size * LyricStyle.backingScale)
            if !places.isEmpty {
                row.backingText = LyricBreaks.broken(backingText, at: places)
                if backingSwept != nil { row.backingSwept = PreparedLyrics.swept(backingWords, at: places) }
            }
        }
        return row
    }
}

/// The width the lyrics page last had, so that it opens with its lines already
/// broken for it.
enum LyricsPageWidth {
    nonisolated(unsafe) static var last: CGFloat = 0
}
