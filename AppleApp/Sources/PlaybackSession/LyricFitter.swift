import Foundation
import BitChordShared

/// Times a lyric's words against the song that is playing, whatever language
/// it is in.
///
/// The provider's words are kept as they are. What changes is when: every word
/// is placed where its letters are heard, and a lyric timed for another edition
/// of the song is moved to fit this one.
enum LyricFitter {
    struct Outcome: @unchecked Sendable {
        var lines: [LyricLineDto]
        /// Of the lines that had no word times.
        var coverage: LyricsAudioAligner.Coverage
        var note: String
    }

    /// Below this, on average over its letters, a line was not heard where it
    /// was put. A line kept near its own time by the lyric has little room to
    /// be wrong; one placed by ear alone has the whole song.
    private static let heardGuided: Float = -7
    private static let heardAlone: Float = -4.5
    /// For words shown before the whole song was heard: a line is rather lit at
    /// the song's pace than by letters that were guessed.
    private static let heardEarly: Float = -5
    /// How much better a lyric's words are heard than the same letters in no
    /// order. Over 54 songs the right lyric had at least 0.5, nearly always more
    /// than 1, and nine in ten of other songs' lyrics had less than this.
    private static let sungGain: Float = 0.35
    /// Providers' own word times are moved when they are off by more than this,
    /// and by one amount all through.
    private static let editionMs: Int64 = 90
    /// The model marks a letter a couple of frames after its sound begins.
    private static let leadMs: Int64 = 40
    /// A break shorter than this has no dots: they would hardly be seen.
    private static let shortestBreakMs: Int64 = 3_000

    /// Hears the song from `start`, where the listener is. With `soon`, for the
    /// song that is playing, it does not wait its turn, and the lines around
    /// `start` are handed to `early` before the rest is done.
    static func fit(
        _ lines: [LyricLineDto], song: String? = nil, durationSeconds: Double, from start: Double = 0, soon: Bool,
        decode: @escaping LyricsAudioAligner.Decode, playhead: LyricsAudioAligner.Playhead? = nil,
        early: @escaping @MainActor ([LyricLineDto]) -> Void = { _ in }
    ) async -> Outcome? {
        guard let alphabet = await LyricListener.shared.letters() else { return nil }
        let letters = LyricLetters(lines: slots(lines), alphabet: alphabet)
        guard letters.letters.count >= 12 else { return nil }
        let input = Box(lines)
        let began = Date()
        if let checked = await check(
            lines, letters: letters, song: song, durationSeconds: durationSeconds, from: start, soon: soon, decode: decode
        ) {
            var outcome = checked
            outcome.note += String(format: ", in %.1f s", Date().timeIntervalSince(began))
            return outcome
        }
        if Task.isCancelled { return nil }
        guard let hearing = await LyricListener.shared.hear(
            letters.columns, song: song, durationSeconds: durationSeconds, from: start,
            whole: soon && !letters.saysWhen, soon: soon, decode: decode,
            playhead: playhead, soFar: { hearing, seconds in
                guard soon, let (some, fit) = await trusted(letters, in: hearing, of: seconds), !Task.isCancelled else { return }
                let outcome = timed(input.value, letters: some, by: fit, within: seconds)
                PlaybackDebugLog.shared.record(String(
                    format: "lyrics: words for %d-%d s ready in %.1f s",
                    seconds.lowerBound, seconds.upperBound, Date().timeIntervalSince(began)
                ))
                await early(outcome.lines)
            }
        ), !Task.isCancelled else { return nil }
        return await place(letters, in: hearing, from: 0).map {
            var outcome = anotherSong(input.value, letters: letters, by: $0, durationSeconds: durationSeconds)
                ?? timed(input.value, letters: letters, by: $0)
            outcome.note += String(format: ", in %.1f s", Date().timeIntervalSince(began))
            return outcome
        }
    }

    /// The next song's share of the work, done while this one plays. Usually
    /// only its opening is heard: the rest is heard, faster than it is sung,
    /// once the song is on, and never for a song that is skipped. True when the
    /// whole of it is better done now, because its opening alone does not say
    /// where the words fall.
    static func prepare(
        _ lines: [LyricLineDto], song: String, durationSeconds: Double, decode: @escaping LyricsAudioAligner.Decode
    ) async -> Bool {
        // Its words can light at once with the times they came with.
        guard lines.contains(where: LyricsAudioAligner.needsWords) else { return false }
        guard let alphabet = await LyricListener.shared.letters() else { return false }
        let letters = LyricLetters(lines: slots(lines), alphabet: alphabet)
        guard letters.letters.count >= 12 else { return false }
        guard letters.saysWhen else { return true }
        guard let hearing = await LyricListener.shared.hear(
            letters.columns, song: song, window: 0, durationSeconds: durationSeconds, soon: true, gently: true, decode: decode
        ) else { return false }
        let opening = 0..<min(LyricListener.step, Int(durationSeconds.rounded(.up)))
        guard linesSung(letters, within: opening).count >= 3 else { return false }
        // Timed for another recording: only the whole song tells where its
        // lines go.
        return await trusted(letters, in: hearing, of: opening) == nil
    }

    /// Where the lines sung in a part of the song fall, when the part can be
    /// believed by itself: enough of its lines agree with the lyric's own times,
    /// or, for a lyric without any, enough of them are plainly heard.
    ///
    /// Which lines those are is for the song to say. By the lyric's times some
    /// are sung here that another edition sings later, and made to fit they were
    /// run through ahead of the song, which then stood still.
    private static func trusted(
        _ letters: LyricLetters, in hearing: LyricListener.Hearing, of seconds: Range<Int>
    ) async -> (letters: LyricLetters, fit: LyricFitRec)? {
        let timed = letters.saysWhen
        guard timed || seconds.lowerBound == 0, let some = timed ? near(letters, seconds) : letters,
              let fit = await place(some, in: hearing, from: seconds.lowerBound, open: (timed, true))
        else { return nil }
        let (words, sure) = heard(some, by: fit, asked: heardEarly)
        let here = some.lines.indices.filter { words[$0].contains { $0.startMs >= 0 } }
        let clear = here.filter { sure[$0] }.count
        if timed {
            guard fit.guided, fit.support >= earlySupport, here.count >= 3, clear * 2 >= here.count else { return nil }
        } else {
            guard here.count >= 3, clear * 10 >= here.count * 6, fit.gain.map({ $0 >= sungGain }) ?? true else { return nil }
        }
        return (some, fit)
    }

    /// For a lyric that came with a time for every word: two half minutes of the
    /// song, one near its start and one near its end, say whether those times
    /// belong to this recording. Nil when they do not settle it, and the whole
    /// song has to be heard.
    private static func check(
        _ lines: [LyricLineDto], letters: LyricLetters, song: String?, durationSeconds: Double,
        from start: Double, soon: Bool, decode: @escaping LyricsAudioAligner.Decode
    ) async -> Outcome? {
        guard !lines.contains(where: LyricsAudioAligner.needsWords) else { return nil }
        let seconds = Int(durationSeconds.rounded(.up))
        let windows = stride(from: 0, to: seconds, by: LyricListener.step).map { from -> (range: Range<Int>, words: Int) in
            let range = from..<min(seconds, from + LyricListener.step)
            return (range, wordsSung(letters, within: range))
        }
        // Enough words that half of them, clearly heard, still settle it.
        let full = windows.indices.filter { windows[$0].words >= 40 }
        let here = Int(start) / LyricListener.step
        guard let one = full.first(where: { $0 >= here }) ?? full.first,
              let two = full.last(where: { $0 >= one + 2 }) ?? full.first(where: { $0 + 2 <= one })
        else { return nil }
        var shifts: [Int64] = []
        for window in [one, two] {
            let range = windows[window].range
            guard let some = near(letters, range),
                  let hearing = await LyricListener.shared.hear(
                    some.columns, song: song, window: window, durationSeconds: durationSeconds, soon: soon,
                    gently: window != here, decode: decode
                  ),
                  let fit = await place(some, in: hearing, from: range.lowerBound, open: (true, true)), fit.guided,
                  let shift = agreed(lines, letters: some, by: fit) else { return nil }
            shifts.append(shift)
        }
        guard abs(shifts[0] - shifts[1]) <= editionMs else { return nil }
        let shift = (shifts[0] + shifts[1]) / 2
        let moved = abs(shift) >= editionMs
        return Outcome(
            lines: moved ? lines.map { line in copy(line, by: shift, background: line.background.map { copy($0, by: shift, background: nil) }) } : lines,
            coverage: .init(timed: 0, total: 0),
            note: "the provider's words checked" + (moved ? ", moved \(shift) ms" : "")
        )
    }

    /// How many of the lines heard so far must agree on where the lyric sits
    /// before their words are shown ahead of the rest.
    private static let earlySupport: Float = 0.6

    /// `start` is the second of the song the hearing begins at, and `open` says
    /// whether lines before or after those sung in it are among `letters`.
    private static func place(
        _ letters: LyricLetters, in hearing: LyricListener.Hearing, from start: Int, open: (start: Bool, end: Bool) = (false, false)
    ) async -> LyricFitRec? {
        let shift = Int64(start) * 1000
        return await Task.detached(priority: .userInitiated) {
            var fit = fitLyrics(
                emissions: hearing.values, columns: UInt32(hearing.columns), frameMs: LyricListener.frameMs,
                letters: letters.letters, letterWords: letters.letterWords, wordLines: letters.wordLines,
                lineStartsMs: letters.lines.map { $0.startMs < 0 ? -1 : max(0, $0.startMs - shift) },
                openStart: open.start, openEnd: open.end
            )
            if shift > 0, let rests = fit?.rests {
                // The first one opens where this part of the song does, not
                // where the line before it ended.
                fit?.rests = rests.filter { $0.startMs > 0 }
                    .map { LyricRestRec(startMs: $0.startMs + shift, endMs: $0.endMs + shift) }
            }
            if shift > 0, let words = fit?.words {
                fit?.words = words.map {
                    $0.startMs < 0 ? $0
                        : LyricWordFitRec(startMs: $0.startMs + shift, endMs: $0.endMs + shift, confidence: $0.confidence)
                }
            }
            return fit
        }.value
    }

    /// How far from its own times a lyric is looked for in part of a song.
    private static let reachMs: Int64 = 13_000

    /// The lines that may be sung within `seconds`, if they are sung as they are
    /// timed or some way off.
    private static func near(_ letters: LyricLetters, _ seconds: Range<Int>) -> LyricLetters? {
        let from = Int64(seconds.lowerBound) * 1000 - reachMs, until = Int64(seconds.upperBound) * 1000 + reachMs
        guard letters.saysWhen, let first = letters.lines.firstIndex(where: { $0.startMs >= from }),
              let last = letters.lines.lastIndex(where: { $0.startMs <= until }), last - first >= 2 else { return nil }
        return letters.only(first..<last + 1)
    }

    /// The lines sung from start to end within `seconds`, by their own times.
    private static func linesSung(_ letters: LyricLetters, within seconds: Range<Int>) -> Range<Int> {
        let from = seconds.lowerBound == 0 ? 0 : Int64(seconds.lowerBound + 1) * 1000
        let until = Int64(seconds.upperBound - 1) * 1000
        guard letters.saysWhen, let first = letters.lines.firstIndex(where: { $0.startMs >= from }) else { return 0..<0 }
        // A line is over once the next has begun.
        let last = (letters.lines.firstIndex { $0.startMs > until } ?? letters.lines.count) - 1
        return first..<max(first, last)
    }

    private static func wordsSung(_ letters: LyricLetters, within seconds: Range<Int>) -> Int {
        let inside = linesSung(letters, within: seconds)
        return inside.count >= 3 ? letters.lines[inside].reduce(0) { $0 + $1.words.count } : 0
    }

    private struct Box: @unchecked Sendable {
        let value: [LyricLineDto]
        init(_ value: [LyricLineDto]) { self.value = value }
    }

    /// Every sung line, and each second voice after the line it answers.
    private static func slots(_ lines: [LyricLineDto]) -> [LyricLetters.Line] {
        let timed = lines.contains { $0.timeMs > 0 }
        return lines.enumerated().flatMap { index, line -> [LyricLetters.Line] in
            guard !line.isGap else { return [] }
            func slot(_ part: LyricLineDto, background: Bool) -> LyricLetters.Line {
                let start = part.words.first?.startMs ?? (part.timeMs > 0 ? part.timeMs : line.timeMs)
                return LyricLetters.Line(
                    index: index, background: background, startMs: timed && (start > 0 || index == 0) ? start : -1,
                    words: part.words.isEmpty ? LyricLetters.words(in: part.text) : part.words.map(\.text)
                )
            }
            return [slot(line, background: false)] + (line.background.map { [slot($0, background: true)] } ?? [])
        }
    }

    /// Every slot's words where they were heard, and whether they were.
    private static func heard(
        _ letters: LyricLetters, by fit: LyricFitRec, asked: Float? = nil
    ) -> (words: [[LyricWordFitRec]], sure: [Bool]) {
        var words: [[LyricWordFitRec]] = Array(repeating: [], count: letters.lines.count)
        for (index, line) in letters.wordLines.enumerated() { words[Int(line)].append(fit.words[index]) }

        let sure = zip(letters.lines, words).map { slot, line -> Bool in
            // A Korean, Chinese or Japanese letter is a whole syllable, two or
            // three sounds that each cost something, and right ones score lower.
            let room: Float = slot.words.contains { $0.unicodeScalars.contains(where: LyricLetters.isSyllable) } ? 1.6 : 1
            let heard = line.map(\.confidence).filter { !$0.isNaN }
            guard !heard.isEmpty, line.allSatisfy({ $0.startMs >= 0 }) else { return false }
            let least = max(fit.guided ? heardGuided : heardAlone, asked ?? -.infinity)
            return heard.reduce(0, +) / Float(heard.count) >= least * room
        }
        return (words, sure)
    }

    /// The lyric as it came, when the song was heard and does not sing it. One
    /// with only part of the song's words cannot be told from another song's,
    /// so it is left alone.
    private static func anotherSong(
        _ lines: [LyricLineDto], letters: LyricLetters, by fit: LyricFitRec, durationSeconds: Double
    ) -> Outcome? {
        guard let gain = fit.gain, gain < sungGain, Double(fit.words.count) >= durationSeconds,
              let last = letters.lines.last,
              last.startMs < 0 || Double(last.startMs) >= durationSeconds * 600 else { return nil }
        return Outcome(
            lines: lines,
            coverage: .init(timed: 0, total: lines.filter(LyricsAudioAligner.needsWords).count, anotherSong: true),
            note: String(format: "another song's words, %.2f better than none", gain)
        )
    }

    /// `within` for a part of the song: only the lines sung in it get words, and
    /// where it cuts a line off, that line is lit by the song's pace.
    static func timed(
        _ lines: [LyricLineDto], letters: LyricLetters, by fit: LyricFitRec, within seconds: Range<Int>? = nil
    ) -> Outcome {
        var (words, sure) = heard(letters, by: fit, asked: seconds == nil ? nil : heardEarly)
        var here = 0..<letters.lines.count
        if let seconds {
            let sung = here.filter { slot in words[slot].contains { $0.startMs >= 0 } }
            here = (sung.first ?? 0)..<(sung.last.map { $0 + 1 } ?? 0)
            if let first = sung.first, seconds.lowerBound > 0,
               let start = words[first].first(where: { $0.startMs >= 0 })?.startMs,
               start < Int64(seconds.lowerBound) * 1000 + 600 { sure[first] = false }
            if let last = sung.last, let end = words[last].last?.endMs,
               end > Int64(seconds.upperBound) * 1000 - 500 {
                sure[last] = false
                // Not heard out, and no time of its own to be put by.
                if !fit.guided { words[last] = words[last].map { LyricWordFitRec(startMs: -1, endMs: -1, confidence: $0.confidence) } }
            }
        }
        let given = providerTimes(lines, letters: letters, words: words, sure: sure)

        var fresh: [Int: (lead: [LyricWordDto]?, background: [LyricWordDto]?)] = [:]
        for (slot, line) in letters.lines.enumerated() where sure[slot] {
            let last = line.words.count - 1
            let made = zip(line.words, words[slot]).enumerated().map { index, pair in
                let start = max(0, pair.1.startMs - leadMs)
                let end = index == last ? pair.1.endMs : pair.1.endMs - leadMs
                return LyricWordDto(startMs: start, endMs: max(start + 1, end), text: pair.0)
            }
            if line.background { fresh[line.index, default: (nil, nil)].background = made }
            else { fresh[line.index, default: (nil, nil)].lead = made }
        }

        // Line times follow the recording too, so a line left without word
        // times still changes with its neighbours. Where the lyric had none of
        // use, a doubtful line stands between two that were heard, so where it
        // was put is close; without enough of those the lyric stays as it was.
        var lineShift: [Int: Int64] = [:]
        if fit.guided {
            for (slot, line) in letters.lines.enumerated() where !line.background && slot < fit.lineOffsetsMs.count {
                lineShift[line.index] = fit.lineOffsetsMs[slot]
            }
        }
        let wholeShift = fit.guided ? fit.offsetMs : 0
        let paced = fit.guided ? paced(letters, words: words, sure: sure, offsets: fit.lineOffsetsMs, in: here) : [:]
        let placed = !fit.guided && here.filter { sure[$0] }.count * 2 >= here.count
        if !fit.guided, !placed { fresh = [:] }
        var coverage = LyricsAudioAligner.Coverage(timed: 0, total: 0)
        var heardAt: [Int: Int64] = [:]
        if placed {
            for (slot, line) in letters.lines.enumerated() where !line.background {
                heardAt[line.index] = words[slot].first { $0.startMs >= 0 }?.startMs
            }
        }
        let out = lines.enumerated().map { index, line -> LyricLineDto in
            func retimed(_ part: LyricLineDto, _ heard: [LyricWordDto]?, _ background: LyricLineDto?) -> LyricLineDto {
                if !part.words.isEmpty, given != .otherRecording {
                    guard case .shifted(let by) = given else { return copy(part, by: 0, background: background) }
                    return copy(part, by: by, background: background)
                }
                guard let heard, let first = heard.first, let last = heard.last else {
                    guard let at = heardAt[index] else {
                        let shift = lineShift[index] ?? wholeShift
                        // The words of the line itself, not of a voice under it.
                        guard part.words.isEmpty, part.text == line.text, let words = paced[index],
                              let first = words.first, let last = words.last
                        else { return copy(part, by: shift, background: background) }
                        return LyricLineDto(
                            timeMs: max(1, first.startMs), text: part.text, words: words,
                            sungUntilMs: KotlinLong(value: last.endMs), background: background, alignment: part.alignment
                        )
                    }
                    return LyricLineDto(
                        timeMs: max(1, at), text: part.text, words: [], sungUntilMs: nil,
                        background: background, alignment: part.alignment
                    )
                }
                return LyricLineDto(
                    timeMs: max(1, first.startMs), text: part.text, words: heard,
                    sungUntilMs: KotlinLong(value: last.endMs), background: background, alignment: part.alignment
                )
            }
            let background = line.background.map { retimed($0, fresh[index]?.background, nil) }
            if LyricsAudioAligner.needsWords(line) {
                coverage.total += 1
                if fresh[index]?.lead != nil { coverage.timed += 1 }
            }
            return retimed(line, fresh[index]?.lead, background)
        }
        let note = String(
            format: "%d of %d lines, offset %lld ms (%.0f%% agree), %@, fit %.1f%@",
            coverage.timed, coverage.total, fit.offsetMs, fit.support * 100,
            fit.guided ? "by line times" : "by ear", fit.score, given.note
        )
        return Outcome(lines: withBreaks(inOrder(out), rests: fit.guided || placed ? fit.rests : []), coverage: coverage, note: note)
    }

    /// Words for the lines that were not heard clearly, between lines that
    /// were: said from the line's own time at the pace the song is sung at. A
    /// line lighting up whole among lines lit word by word reads as stuck.
    private static func paced(
        _ letters: LyricLetters, words: [[LyricWordFitRec]], sure: [Bool], offsets: [Int64], in here: Range<Int>
    ) -> [Int: [LyricWordDto]] {
        guard here.filter({ sure[$0] }).count * 2 >= here.count, offsets.count == letters.lines.count else { return [:] }
        func weight(_ word: String) -> Int64 { Int64(max(1, word.filter(\.isLetter).count)) }
        let paces = letters.lines.indices.compactMap { slot -> Int64? in
            guard sure[slot], words[slot].count > 1, let first = words[slot].first, let last = words[slot].last else { return nil }
            return (last.startMs - first.startMs) / letters.lines[slot].words.dropLast().reduce(0) { $0 + weight($1) }
        }.sorted()
        guard !paces.isEmpty else { return [:] }
        let pace = min(max(paces[paces.count / 2], 40), 250)

        var out: [Int: [LyricWordDto]] = [:]
        for (slot, line) in letters.lines.enumerated() where here.contains(slot) && !sure[slot] && !line.background && line.startMs >= 0 {
            var start = max(0, line.startMs + offsets[slot])
            if let before = letters.lines.indices.last(where: { $0 < slot && !letters.lines[$0].background }), sure[before] {
                start = max(start, words[before].last?.startMs ?? 0)
            }
            let after = letters.lines.indices.first { $0 > slot && !letters.lines[$0].background }
            let until = after.map { sure[$0] ? words[$0].first?.startMs ?? 0 : letters.lines[$0].startMs + offsets[$0] }
            let total = line.words.reduce(0) { $0 + weight($1) }
            let length = min(total * pace, until.map { $0 - start } ?? .max)
            // No room for it at any pace a person sings: the line as a whole.
            guard total > 0, length >= total * 25 else { continue }
            var said: Int64 = 0
            out[line.index] = line.words.map { word in
                let from = start + length * said / total
                said += weight(word)
                return LyricWordDto(startMs: from, endMs: start + length * said / total, text: word)
            }
        }
        return out
    }

    /// The lyric with its breaks where the song has them: the dots from when
    /// the voice is gone until it comes back, whether or not the lyric marked
    /// the place, and none for a break too short to see.
    static func withBreaks(_ lines: [LyricLineDto], rests: [LyricRestRec]) -> [LyricLineDto] {
        func start(_ line: LyricLineDto) -> Int64 { line.words.first?.startMs ?? line.timeMs }
        func gap(at ms: Int64) -> LyricLineDto {
            LyricLineDto(timeMs: ms, text: "", words: [], sungUntilMs: nil, background: nil, alignment: .start)
        }
        var out: [LyricLineDto] = []
        var marked: Int64?
        var before: Int64 = 0
        for line in lines {
            if line.isGap {
                marked = marked ?? line.timeMs
                continue
            }
            let coming = start(line)
            // A line whose time is not known says nothing about a break.
            if coming > 0 {
                let heard = rests.last { $0.endMs <= coming + 1_000 && $0.endMs > coming - 1_500 && $0.startMs + 200 >= before }
                if let began = heard?.startMs ?? marked.map({ max($0, before) }), coming - began >= shortestBreakMs {
                    // The song's own opening is a line at zero, not an untimed one.
                    out.append(gap(at: out.isEmpty ? began : max(1, began)))
                }
                before = max(before, line.words.last?.endMs ?? coming)
                marked = nil
            } else if let at = marked {
                out.append(gap(at: at))
                marked = nil
            }
            out.append(line)
        }
        // The one that closes the lyric.
        if let marked { out.append(gap(at: max(marked, before))) }
        return out
    }

    // MARK: - Word times that came with the lyric

    private enum Given: Equatable {
        case fine, shifted(Int64), otherRecording

        var note: String {
            switch self {
            case .fine: ""
            case .shifted(let by): ", moved the provider's words \(by) ms"
            case .otherRecording: ", the provider's words are for another recording"
            }
        }
    }

    /// How far from the provider's times the words were heard, in order.
    private static func differences(
        _ lines: [LyricLineDto], letters: LyricLetters, words: [[LyricWordFitRec]], sure: [Bool]
    ) -> [Int64] {
        var differences: [Int64] = []
        for (slot, line) in letters.lines.enumerated() where sure[slot] {
            let part = line.background ? lines[line.index].background : lines[line.index]
            guard let part, part.words.count == words[slot].count else { continue }
            for (theirs, ours) in zip(part.words, words[slot]) where ours.confidence > -2 {
                differences.append(ours.startMs - theirs.startMs)
            }
        }
        return differences.sorted()
    }

    /// The one amount the provider's words are off by, when nearly all of those
    /// heard agree on it.
    private static func agreed(_ lines: [LyricLineDto], letters: LyricLetters, by fit: LyricFitRec) -> Int64? {
        let (words, sure) = heard(letters, by: fit)
        let differences = differences(lines, letters: letters, words: words, sure: sure)
        guard differences.count >= 20 else { return nil }
        let middle = differences[differences.count / 2]
        return differences.filter { abs($0 - middle) <= 250 }.count * 10 >= differences.count * 8 ? middle : nil
    }

    /// Whether the provider's word times fit this recording.
    private static func providerTimes(
        _ lines: [LyricLineDto], letters: LyricLetters, words: [[LyricWordFitRec]], sure: [Bool]
    ) -> Given {
        let differences = differences(lines, letters: letters, words: words, sure: sure)
        guard differences.count >= 20 else { return .fine }
        let middle = differences[differences.count / 2]
        let agreeing = differences.filter { abs($0 - middle) <= 250 }.count
        if agreeing * 10 >= differences.count * 6 {
            return abs(middle) >= editionMs ? .shifted(middle) : .fine
        }
        // These are the words heard best. When they hardly ever fall where the
        // provider has them, its times are not this recording's.
        return agreeing * 10 < differences.count * 3 ? .otherRecording : .fine
    }

    private static func copy(_ line: LyricLineDto, by shift: Int64, background: LyricLineDto?) -> LyricLineDto {
        LyricLineDto(
            timeMs: line.timeMs > 0 ? max(1, line.timeMs + shift) : line.timeMs, text: line.text,
            words: line.words.map {
                LyricWordDto(startMs: max(0, $0.startMs + shift), endMs: max(1, $0.endMs + shift), text: $0.text)
            },
            sungUntilMs: line.sungUntilMs.map { KotlinLong(value: max(1, $0.int64Value + shift)) },
            background: background, alignment: line.alignment
        )
    }

    /// A line that kept its given time must not start before one above it that
    /// was heard later: the highlight would run backwards.
    private static func inOrder(_ lines: [LyricLineDto]) -> [LyricLineDto] {
        var next = Int64.max
        return lines.reversed().map { line -> LyricLineDto in
            let start = line.words.first?.startMs ?? line.timeMs
            defer { if start > 0 { next = min(next, max(start, 1)) } }
            guard line.words.isEmpty, line.timeMs > next else { return line }
            return LyricLineDto(
                timeMs: next, text: line.text, words: [], sungUntilMs: line.sungUntilMs,
                background: line.background, alignment: line.alignment
            )
        }.reversed()
    }
}
