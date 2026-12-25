import Foundation

/// A lyric line sung over and over until the listener has had enough of it.
struct LyricLoop: Equatable {
    /// The song it belongs to, and the line's row on the lyrics page.
    let songID: String
    let line: Int
    /// On the song's own clock, in seconds.
    let start: Double
    let end: Double

    /// A line starts a breath early, or its first syllable is lost to the seek,
    /// and ends just before the next one would light up.
    static let breath = 0.12
    static let margin = 0.08
    static let shortest = 0.8

    /// `endMs` is where the next line starts, or the end of the last one.
    init?(songID: String, line: Int, startMs: Int64, endMs: Int64, offsetMs: Int64, duration: Double) {
        let start = max(0, Double(startMs + offsetMs) / 1000 - Self.breath)
        var end = Double(endMs + offsetMs) / 1000 - Self.margin
        // The last line of a lyric often carries no end of its own.
        if endMs <= startMs { end = start + 6 }
        if duration > 0 { end = min(end, duration - 0.5) }
        guard !songID.isEmpty, end - start >= Self.shortest else { return nil }
        self.songID = songID
        self.line = line
        self.start = start
        self.end = end
    }

    /// Whether the listener is still in the line after going to `seconds`.
    func holds(_ seconds: Double) -> Bool {
        seconds >= start - 0.05 && seconds < end
    }

    /// How long to wait before looking again, in seconds, at `rate`.
    func wait(from position: Double, rate: Double) -> Double {
        let left = (end - position) / max(rate, 0.1)
        return min(0.25, max(0.015, left > 0.06 ? left / 2 : left))
    }
}

extension PlaybackController {
    /// Repeats a line, or stops with nil. Seeking anywhere else, or another
    /// song, ends it too.
    func setLyricLoop(_ loop: LyricLoop?) {
        lyricLoopTask?.cancel()
        lyricLoopTask = nil
        let was = lyricLoop
        lyricLoop = nil
        guard let loop, loop.songID == current?.id else {
            // The seeks of the loop left the next song's preparation alone.
            if was != nil, repeatMode == .one { syncEngineQueueNext() }
            return
        }
        lyricLoop = loop
        if !loop.holds(livePosition(at: Date())) { seek(to: loop.start) }
        lyricLoopTask = Task { [weak self] in
            // A seek takes a moment to be heard; until then the clock still
            // reads the end of the line.
            var settling = Date().addingTimeInterval(0.3)
            while !Task.isCancelled {
                guard let self, self.lyricLoop == loop else { return }
                guard self.current?.id == loop.songID, self.state != .stopped else {
                    self.setLyricLoop(nil)
                    return
                }
                var pause = 0.25
                if self.isPlaying, Date() >= settling {
                    let position = self.livePosition(at: Date())
                    if position >= loop.end {
                        self.seek(to: loop.start)
                        settling = Date().addingTimeInterval(0.3)
                    } else {
                        pause = loop.wait(from: position, rate: self.playbackRate)
                    }
                }
                try? await Task.sleep(for: .seconds(pause))
            }
        }
    }
}
