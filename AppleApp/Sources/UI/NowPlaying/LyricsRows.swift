import SwiftUI
import BitChordShared

// How the lyric list is drawn, and how little of it has to move.
//
// The list used to sit inside a frame clock: every display frame re-ran the
// whole pane, asked the shared module three times which lines were being sung
// (each call walking the bridged list), re-split every line's words and rebuilt
// every row. That was one core, flat out, for as long as the lyrics were open.
//
// Now the work is split by how often it actually changes:
// - the document (rows, words, timings) is prepared once per lyric;
// - which lines are sung is read by a ticker that sleeps until the next line,
//   draws nothing and only hands the pane a new focus when it differs;
// - the line being sung is lit by Core Animation on the song's own timeline
//   ([SweptLine]) — nothing is drawn by the app between one line and the next.

/// Where the transport is, for the views that need to know between ticks.
///
/// Handed down rather than a position, so reading the clock is something only
/// the line being sung (and the ticker) does. A position parameter re-ran the
/// whole pane every time it moved.
struct LyricsClock {
    var playing: Bool
    /// How fast the song runs, for what keeps its own time.
    var rate: Double = 1
    var read: (Date) -> Double

    /// The lyric clock in milliseconds: the transport, `offsetMs` behind.
    func lyricMs(at date: Date, offsetMs: Int32) -> Int64 {
        max(0, Int64(read(date) * 1000) - Int64(offsetMs))
    }
}

/// Which lines are being sung, the line the list follows, and the break that is
/// playing. Equatable so the ticker only reports a change.
struct LyricFocusState: Equatable {
    var document: ObjectIdentifier?
    var active: [Int] = []
    var lead = 0
    var gap: Int?
}

/// The shared module's [LyricFocus] over plain arrays.
///
/// The same rules, line for line (`activeRows`, `scrollLead`, `leadRow`), but
/// read from arrays built once per document instead of from a bridged Kotlin
/// list on every frame. `LyricFocusTest` in the shared module is still the
/// specification; change both together.
struct LyricTimeline {
    private let starts: [Int64]
    private let ends: [Int64]
    private let holds: [Bool]
    private let gaps: [Bool]
    let synced: Bool

    static let scrollLeadMinMs: Int64 = 350
    static let scrollLeadMaxMs: Int64 = 500

    init(lines: [LyricLineDto], synced: Bool) {
        var starts: [Int64] = [], ends: [Int64] = [], holds: [Bool] = [], gaps: [Bool] = []
        starts.reserveCapacity(lines.count)
        ends.reserveCapacity(lines.count)
        holds.reserveCapacity(lines.count)
        gaps.reserveCapacity(lines.count)
        starts = Self.startTimes(lines)
        for line in lines {
            ends.append(line.endMs)
            holds.append(line.hasKnownEnd || line.background?.hasKnownEnd == true)
            gaps.append(line.isGap)
        }
        self.starts = starts
        self.ends = ends
        self.holds = holds
        self.gaps = gaps
        self.synced = synced
    }

    /// `LyricFocus.startTimes`: an untimed line in a partly timed lyric sits
    /// between the timed lines around it (and still to come past the last one)
    /// instead of reading as "started at zero", which made the last
    /// untimed line in the song the current one and threw the highlight to a
    /// chorus minutes away while BitChord was still timing the words.
    static func startTimes(_ lines: [LyricLineDto]) -> [Int64] {
        let raw = lines.map(startMs)
        let known = raw.indices.map { $0 == 0 || raw[$0] > 0 }
        if known.allSatisfy({ $0 }) { return raw }
        var starts = raw
        var previous = 0
        var index = 1
        while index < lines.count {
            if known[index] {
                previous = index
                index += 1
                continue
            }
            var next = index
            while next < lines.count, !known[next] { next += 1 }
            let base = raw[previous]
            for missing in index..<next {
                let steps = Int64(missing - previous)
                starts[missing] = next < lines.count
                    ? base + max(raw[next] - base, 0) * steps / Int64(next - previous)
                    : base + notYetMs + steps
            }
            index = next
        }
        return starts
    }

    /// Where the lines after the last timed one stand: a day ahead, until they
    /// are heard.
    private static let notYetMs: Int64 = 86_400_000

    /// A missing line stamp falls back to the first word's.
    static func startMs(_ line: LyricLineDto) -> Int64 {
        guard line.timeMs == 0 else { return line.timeMs }
        if let first = line.words.map(\.startMs).min() { return first }
        if let first = line.background?.words.map(\.startMs).min() { return first }
        return line.timeMs
    }

    private func lastStarted(by ms: Int64, skippingGaps: Bool = false) -> Int {
        var index = starts.count - 1
        while index >= 0 {
            if starts[index] <= ms, !(skippingGaps && gaps[index]) { return index }
            index -= 1
        }
        return -1
    }

    func focus(at ms: Int64, document: ObjectIdentifier?) -> LyricFocusState {
        guard synced, !starts.isEmpty else { return LyricFocusState(document: document) }
        let latest = lastStarted(by: ms)
        var active: [Int] = []
        if latest >= 0 {
            for index in 0...latest where !gaps[index] {
                if index == latest || (holds[index] && starts[index] <= ms && ms < ends[index]) {
                    active.append(index)
                }
            }
        }
        let lead: Int
        if let first = active.first {
            lead = first
        } else {
            lead = lastStarted(by: ms + scrollLead(latest: latest), skippingGaps: true)
        }
        return LyricFocusState(
            document: document,
            active: active,
            lead: lead < 0 ? 0 : min(lead, starts.count - 1),
            gap: latest >= 0 && gaps[latest] ? latest : nil
        )
    }

    /// The next moment the focus can differ: a line starting or ending, or the
    /// list moving ahead to the coming one.
    func nextChange(after ms: Int64) -> Int64? {
        guard synced else { return nil }
        var next: Int64?
        func offer(_ time: Int64) {
            if time > ms, next.map({ time < $0 }) ?? true { next = time }
        }
        let ahead = ms + scrollLead(latest: lastStarted(by: ms))
        if let coming = starts.first(where: { $0 > ahead }) { offer(ms + coming - ahead) }
        for index in starts.indices {
            offer(starts[index])
            if holds[index] { offer(ends[index]) }
            if starts[index] > ms + 10_000 { break }
        }
        return next
    }

    private func scrollLead(latest: Int) -> Int64 {
        guard latest >= 0, latest + 1 < starts.count else { return Self.scrollLeadMinMs }
        return min(max(starts[latest + 1] - ends[latest], Self.scrollLeadMinMs), Self.scrollLeadMaxMs)
    }
}

struct LyricWord: Equatable {
    let text: String
    let startMs: Int64
    let endMs: Int64
}

/// One lyric line, prepared for drawing: everything the row needs that does not
/// depend on the clock.
struct LyricRow: Identifiable {
    let id: Int
    let isGap: Bool
    /// The line has its own timings. False for the rows of a transcript that
    /// on-device alignment has not reached yet; those stay crisp.
    let timed: Bool
    let secondVoice: Bool
    let rightToLeft: Bool
    /// What the row says, and shows when it has no words of its own to light.
    var leadText: String
    var backingText: String?
    /// The same words with their timings attached. The row is drawn from these
    /// sung or not, so nothing about its layout changes as it starts.
    var leadSwept: Text?
    var backingSwept: Text?
    /// What those were made from, for making them again with their rows apart.
    let leadWords: [LyricWord]
    let backingWords: [LyricWord]
    let timeMs: Int64
    /// Where the break that this row stands for ends, for its dots.
    let untilMs: Int64
}

/// The lyric document as the pane draws it, rebuilt only when the lines do.
final class PreparedLyrics {
    let identity: [ObjectIdentifier]
    let rows: [LyricRow]
    let timeline: LyricTimeline
    let synced: Bool
    /// Some line is sung from the other side, so both voices keep a lane.
    let duet: Bool
    /// Every lyric row has timings (no "partially synced" credit).
    let fullyTimed: Bool

    init(lines: [LyricLineDto]) {
        identity = lines.map(ObjectIdentifier.init)
        let synced = LyricFocus.shared.isSynced(lines: lines)
        self.synced = synced
        timeline = LyricTimeline(lines: lines, synced: synced)
        var rows: [LyricRow] = []
        rows.reserveCapacity(lines.count)
        let starts = LyricTimeline.startTimes(lines)
        for (index, line) in lines.enumerated() {
            rows.append(Self.row(line, at: index, synced: synced,
                                 until: index + 1 < lines.count ? starts[index + 1] : line.endMs))
        }
        self.rows = rows
        duet = lines.contains { $0.alignment == .end }
        let lyricRows = rows.filter { !$0.isGap }
        fullyTimed = lyricRows.allSatisfy(\.timed)
    }

    private static func row(_ line: LyricLineDto, at index: Int, synced: Bool, until: Int64) -> LyricRow {
        let leadText: String
        let backingText: String?
        let leadWords: [LyricWord]
        let backingWords: [LyricWord]
        if let background = line.background, !background.text.isEmpty {
            leadText = line.text
            backingText = background.text.replacingOccurrences(of: "(", with: "").replacingOccurrences(of: ")", with: "")
            leadWords = line.words.map(word)
            backingWords = background.words.map(word)
        } else {
            let split = splitBackground(line.text)
            leadText = split.lead
            backingText = line.words.isEmpty ? split.backing : nil
            let backing = backingTokens(line.words.map(\.text))
            leadWords = zip(line.words, backing).filter { !$1 }.map { word($0.0) }
            backingWords = zip(line.words, backing).filter { $1 }.map { word($0.0) }
        }
        let timed = line.timeMs > 0 || line.sungUntilMs != nil ||
            line.words.contains(where: { $0.startMs > 0 || $0.endMs > 0 }) ||
            (line.background?.timeMs ?? 0) > 0 ||
            line.background?.words.contains(where: { $0.startMs > 0 || $0.endMs > 0 }) == true ||
            // A timed document's first line may really start at zero.
            (index == 0 && synced)
        let shown = leadWords.isEmpty ? leadText : LyricLetters.text(leadWords.map(\.text))
        let backingShown = backingWords.isEmpty ? backingText : LyricLetters.text(backingWords.map(\.text))
        return LyricRow(
            id: index,
            isGap: line.isGap,
            timed: timed,
            secondVoice: line.alignment == .end,
            rightToLeft: lyricTextIsRightToLeft(line.text),
            leadText: shown.isEmpty ? "♪" : shown,
            backingText: backingShown.flatMap { $0.isEmpty ? nil : $0 },
            leadSwept: swept(leadWords),
            backingSwept: swept(backingWords),
            leadWords: leadWords,
            backingWords: backingWords,
            timeMs: line.timeMs,
            untilMs: until
        )
    }

    private static func word(_ dto: LyricWordDto) -> LyricWord {
        LyricWord(
            text: dto.text.replacingOccurrences(of: "(", with: "").replacingOccurrences(of: ")", with: ""),
            startMs: dto.startMs,
            endMs: dto.endMs
        )
    }

    /// The words as one `Text`, each carrying its timing for the renderer, with
    /// a new row at each of `places` (see ``LyricBreaks``).
    static func swept(_ words: [LyricWord], at places: [Int] = []) -> Text? {
        guard !words.isEmpty else { return nil }
        // In one go: every row is drawn from this, and words put together two
        // at a time are taken apart again as many levels deep.
        var line = LocalizedStringKey.StringInterpolation(literalCapacity: words.count, interpolationCount: words.count)
        for piece in LyricBreaks.pieces(words.map(\.text), at: places) {
            switch piece {
            case .between(let gap):
                line.appendLiteral(gap)
            case .word(let text, let index):
                line.appendInterpolation(Text(verbatim: text)
                    .customAttribute(LyricWordTiming(startMs: words[index].startMs, endMs: words[index].endMs)))
            }
        }
        return Text(LocalizedStringKey(stringInterpolation: line))
    }

    /// Which words stand inside brackets, those between the first and the last
    /// too. None do when the brackets hold the whole line: it is what is sung
    /// there, not an answer to something.
    static func backingTokens(_ words: [String]) -> [Bool] {
        let none = words.map { _ in false }
        var depth = 0
        var inside: [Bool] = []
        for word in words {
            let opens = word.trimmingCharacters(in: .whitespaces).hasPrefix("(")
            inside.append(depth > 0 || opens)
            for character in word {
                if character == "(" { depth += 1 }
                if character == ")" { depth -= 1 }
                if depth < 0 { return none }
            }
        }
        return depth != 0 || inside.allSatisfy(\.self) ? none : inside
    }

    /// The same split for a line without words.
    static func splitBackground(_ text: String) -> (lead: String, backing: String?) {
        var depth = 0
        var lead = "", backing = ""
        for character in text {
            switch character {
            case "(":
                depth += 1
                if depth == 1, !backing.isEmpty { backing += " " }
            case ")":
                depth -= 1
                if depth < 0 { return (text, nil) }
            default:
                if depth > 0 { backing.append(character) } else { lead.append(character) }
            }
        }
        func tidy(_ part: String) -> String {
            part.split(separator: " ").joined(separator: " ")
        }
        lead = tidy(lead)
        backing = tidy(backing)
        guard depth == 0, !backing.isEmpty else { return (text, nil) }
        return lead.isEmpty ? (backing, nil) : (lead, backing)
    }
}

/// Holds the prepared document between renders. Not observable: it is a memo,
/// and replacing its contents is never itself a reason to redraw.
final class LyricsDocumentCache {
    private var current: PreparedLyrics?

    func document(for lines: [LyricLineDto]) -> PreparedLyrics {
        if let current, current.identity.count == lines.count,
           zip(current.identity, lines).allSatisfy({ $0 == ObjectIdentifier($1) }) {
            return current
        }
        let prepared = PreparedLyrics(lines: lines)
        current = prepared
        return prepared
    }

    private var broken: (document: ObjectIdentifier, setting: LyricSetting, rows: [LyricRow])?

    /// The document's rows with their lines broken for the page, made once for
    /// each lyric and width. As they came while the page has no width yet.
    func rows(of document: PreparedLyrics, for setting: LyricSetting?) -> [LyricRow] {
        guard let setting else { return document.rows }
        let id = ObjectIdentifier(document)
        if let broken, broken.document == id, broken.setting == setting { return broken.rows }
        let rows = document.rows.map { $0.set(for: setting) }
        broken = (id, setting, rows)
        return rows
    }
}

// MARK: - Look

/// The lyric list's look and motion, which follow Apple Music: one bright line,
/// the rest sinking into the backdrop the further off they are, and on each
/// change the page springs on with the lines below coming after one by one.
enum LyricStyle {
    /// One spring for the dim, the blur, the scale and the scroll.
    static let settle = Animation.spring(response: 0.68, dampingFraction: 0.84)
    /// A break opening among the lines: all ease, no bounce, so the lines under
    /// it slide rather than jump.
    static let gap = Animation.smooth(duration: 0.8)
    /// The same change without the travel, for Reduce Motion.
    static let settleStill = Animation.easeInOut(duration: 0.25)
    /// How much later each line below the sung one sets off, and how far it
    /// hangs back to have that way to go.
    static let cascadeDelay = 0.045
    static let cascadeDrop: CGFloat = 10
    /// Lines further down move together; they are out of sight on a phone.
    static let cascadeReach = 6
    /// The next line is about as bright as the unsung words of the one being
    /// sung, so a line lights up from where it stood instead of dipping first.
    static let falloffAlpha: [Double] = [1, 0.46, 0.38, 0.31, 0.25, 0.2]
    static let falloffAlphaPhone: [Double] = [1, 0.42, 0.33, 0.26, 0.2, 0.15, 0.11]
    static let falloffBlur: [CGFloat] = [0, 1.2, 2, 2.8, 3.6, 4.3, 5]
    static let inactiveScale: CGFloat = 0.95
    static let browsingAlpha = 0.72
    static let unsungAlpha = 0.45
    static let backingAlpha = 0.72
    static let backingScale: CGFloat = 23.0 / 34.0
    static let subScale: CGFloat = 0.55
    static let subAlpha = 0.72
    static let wipeFeather: CGFloat = 30
    static let wordRise: CGFloat = 3
    /// How much a held note grows for each second it is held, and at most.
    static let heldSwell = 0.03
    static let heldSwellMax = 0.06
    static let glowAlpha = 0.62
    static let glowRadius: CGFloat = 6
    /// How far past the words a glow is still seen.
    static let glowReach: CGFloat = 20
    /// A note held at least this long glows; quick syllables never do.
    static let heldNoteMs: Int64 = 900
    /// The visible page of lyrics, for telling where a tap landed on it.
    static let page = "lyricsPage"
    static let duetLane: CGFloat = 44
    static let rowInset: CGFloat = 10
}

struct LyricRowLook: Equatable {
    var alpha: Double
    var blur: CGFloat
    var scale: CGFloat
    /// How many lines below the sung one this is, up to [LyricStyle.cascadeReach].
    var step = 0

    /// Only an offset, so the list's layout and what it scrolls to never move.
    var drop: CGFloat { CGFloat(step) * LyricStyle.cascadeDrop }

    func settle(reduceMotion: Bool) -> Animation {
        reduceMotion ? LyricStyle.settleStill : LyricStyle.settle.delay(Double(step) * LyricStyle.cascadeDelay)
    }
}

// MARK: - Views

/// Reports the focus when it changes. Sleeps until a line is due, waking four
/// times a second in between so a seek is followed too; draws nothing.
struct LyricsFocusTicker: View {
    let document: PreparedLyrics
    let clock: LyricsClock
    let offsetMs: Int32
    let onChange: (LyricFocusState) -> Void

    var body: some View {
        Color.clear
            .frame(width: 0, height: 0)
            .allowsHitTesting(false)
            .accessibilityHidden(true)
            .task(id: Key(document: ObjectIdentifier(document), playing: clock.playing, offsetMs: offsetMs)) {
                await follow()
            }
    }

    private struct Key: Equatable {
        var document: ObjectIdentifier
        var playing: Bool
        var offsetMs: Int32
    }

    @MainActor
    private func follow() async {
        var last: LyricFocusState?
        while !Task.isCancelled {
            let ms = clock.lyricMs(at: Date(), offsetMs: offsetMs)
            let focus = document.timeline.focus(at: ms, document: ObjectIdentifier(document))
            if focus != last {
                last = focus
                onChange(focus)
            }
            var wait: Int64 = 250
            if clock.playing, let next = document.timeline.nextChange(after: ms) {
                // Closing in by halves keeps the line on time at any speed.
                let left = next - ms
                wait = min(wait, max(12, left > 60 ? left / 2 : left))
            }
            do { try await Task.sleep(for: .milliseconds(wait)) } catch { return }
        }
    }
}

/// What a tap on a row does. Part of the row's equality, so a row that is not
/// redrawn never keeps an out-of-date tap.
enum LyricTapMode: Equatable {
    case pick, seek
}

struct LyricRowView: View, Equatable {
    let row: LyricRow
    let document: ObjectIdentifier
    /// What the row's lines were broken for. Nil while they break by themselves.
    let setting: LyricSetting?
    /// The translation or romanization, small under the words it stands for.
    let sub: String?
    let active: Bool
    let look: LyricRowLook
    let fontSize: CGFloat
    let duet: Bool
    let picked: Bool
    let picking: Bool
    /// The line is on repeat.
    let looped: Bool
    let tapMode: LyricTapMode
    let offsetMs: Int32
    let clock: LyricsClock
    /// Where on the page the tap landed.
    let onTap: (CGPoint) -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    static func == (lhs: LyricRowView, rhs: LyricRowView) -> Bool {
        lhs.row.id == rhs.row.id && lhs.document == rhs.document && lhs.setting == rhs.setting && lhs.sub == rhs.sub && lhs.active == rhs.active &&
            lhs.look == rhs.look && lhs.fontSize == rhs.fontSize && lhs.duet == rhs.duet &&
            lhs.picked == rhs.picked && lhs.picking == rhs.picking && lhs.looped == rhs.looped && lhs.tapMode == rhs.tapMode &&
            lhs.offsetMs == rhs.offsetMs && (!lhs.active || (lhs.clock.playing == rhs.clock.playing && lhs.clock.rate == rhs.clock.rate))
    }

    private var trailingSide: Bool { row.secondVoice != row.rightToLeft }

    var body: some View {
        VStack(alignment: row.secondVoice ? .trailing : .leading, spacing: 2) {
            line(row.leadText, swept: row.leadSwept, size: fontSize, unsung: LyricStyle.unsungAlpha, glow: true)
            if let backing = row.backingText {
                line(backing, swept: row.backingSwept, size: fontSize * LyricStyle.backingScale,
                     // As bright as the lead while it waits, under its own dimming.
                     unsung: LyricStyle.unsungAlpha / LyricStyle.backingAlpha, glow: false)
                    .opacity(LyricStyle.backingAlpha)
            }
            if let sub {
                Text(verbatim: sub)
                    .scaledFont(size: fontSize * LyricStyle.subScale, weight: .semibold, design: .default)
                    .foregroundStyle(.white.opacity(LyricStyle.subAlpha))
                    .multilineTextAlignment(row.secondVoice ? .trailing : .leading)
                    .fixedSize(horizontal: false, vertical: true)
                    .environment(\.layoutDirection, lyricTextIsRightToLeft(sub) ? .rightToLeft : .leftToRight)
                    .padding(.top, 2)
                    .opacity(look.alpha)
                    .transition(.opacity)
            }
        }
        .frame(maxWidth: .infinity, alignment: row.secondVoice ? .trailing : .leading)
        .padding(.leading, duet && row.secondVoice ? LyricStyle.duetLane : 0)
        .padding(.trailing, duet && !row.secondVoice ? LyricStyle.duetLane : 0)
        .padding(.vertical, LyricStyle.rowInset * 0.8)
        .padding(.horizontal, LyricStyle.rowInset)
        .background(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .fill(.white.opacity(picked ? 0.16 : looped ? 0.1 : picking ? 0.05 : 0))
        )
        .contentShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
        .onTapGesture(coordinateSpace: .named(LyricStyle.page), perform: onTap)
        .environment(\.layoutDirection, row.rightToLeft ? .rightToLeft : .leftToRight)
        .scaleEffect(look.scale, anchor: trailingSide ? .trailing : .leading)
        .blur(radius: look.blur)
        .offset(y: look.drop)
        .animation(look.settle(reduceMotion: reduceMotion), value: look)
    }

    /// A line that is about to be swept is as dim as its unsung words will be,
    /// so it changes from one to the other at once: any fade in between was two
    /// brightnesses on top of each other.
    @ViewBuilder
    private func line(_ plain: String, swept: Text?, size: CGFloat, unsung: Double, glow: Bool) -> some View {
        Group {
            if let swept {
                SweptLine(text: swept, clock: clock, offsetMs: offsetMs, look: LyricSweepLook(
                    // Under Reduce Motion only the sweep stays: it is what
                    // says which word is being sung.
                    unsungAlpha: unsung, rise: reduceMotion ? 0 : LyricStyle.wordRise,
                    glowAlpha: glow && !reduceMotion ? LyricStyle.glowAlpha : 0, glowRadius: LyricStyle.glowRadius,
                    feather: LyricStyle.wipeFeather, heldNoteMs: LyricStyle.heldNoteMs,
                    swells: glow && !reduceMotion
                ), lit: active, broken: setting != nil)
            } else {
                Text(verbatim: plain)
                    .fixedSize(horizontal: setting != nil, vertical: true)
            }
        }
        .scaledFont(size: size, weight: .heavy, design: .default)
        .foregroundStyle(.white)
        .multilineTextAlignment(row.secondVoice ? .trailing : .leading)
        .lineSpacing(size * 0.06)
        .fixedSize(horizontal: false, vertical: true)
        .opacity(look.alpha)
        .animation(active && swept != nil ? nil : look.settle(reduceMotion: reduceMotion), value: look)
    }
}

/// An instrumental break, counted out by three dots that light in turn. They
/// wait among the coming lines, dim as those are, and leave with the break, so
/// the verses already sung carry no hole.
struct LyricGapRow: View {
    let row: LyricRow
    /// The break is still to come, or playing.
    let open: Bool
    let playing: Bool
    let look: LyricRowLook
    let offsetMs: Int32
    let clock: LyricsClock
    /// Where on the page the tap landed.
    let onTap: (CGPoint) -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private let dot: CGFloat = 13
    private let spacing: CGFloat = 5

    var body: some View {
        ZStack(alignment: row.secondVoice ? .trailing : .leading) {
            if open, !playing {
                HStack(spacing: spacing) {
                    ForEach(0..<3, id: \.self) { _ in Circle().frame(width: dot, height: dot) }
                }
                .foregroundStyle(.white.opacity(0.7))
                .transition(.opacity)
            }
            if playing {
                SweptDots(fromMs: row.timeMs, untilMs: row.untilMs, size: dot, spacing: spacing, breathes: !reduceMotion, appears: false, clock: clock, offsetMs: offsetMs)
                .transition(.asymmetric(insertion: .opacity, removal: .opacity.combined(with: .scale(scale: 0.76, anchor: .leading))))
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .frame(height: open ? dot + LyricStyle.rowInset * 2 + 16 : 0)
        .padding(.horizontal, LyricStyle.rowInset)
        .clipped()
        .contentShape(Rectangle())
        .onTapGesture(coordinateSpace: .named(LyricStyle.page), perform: onTap)
        .opacity(look.alpha)
        .blur(radius: look.blur)
        .offset(y: look.drop)
        .animation(look.settle(reduceMotion: reduceMotion), value: look)
        // It closes on the page's own spring: the page is scrolling by then.
        .animation(reduceMotion ? LyricStyle.settleStill : open ? LyricStyle.gap : LyricStyle.settle, value: open)
        .animation(reduceMotion ? LyricStyle.settleStill : LyricStyle.settle, value: playing)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Instrumental break")
        .accessibilityHint("Double-tap to seek to this break")
        .accessibilityAction(named: Text("Seek to instrumental break")) { onTap(.zero) }
    }
}
