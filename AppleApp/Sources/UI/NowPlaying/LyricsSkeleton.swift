import SwiftUI

/// The page the lyrics are about to fill, while they are looked up: bars where
/// the words will land and one band of light crossing them all together.
struct LyricsSkeleton: View {
    let fontSize: CGFloat
    /// Nothing sits under the page, so the bars run off the foot of the screen.
    var reachesBottom = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    /// A line of the song per entry, a wrapped row per fraction of the width.
    private static let verses: [[CGFloat]] = [
        [0.86, 0.48], [0.94], [0.78, 0.9, 0.36], [0.62], [0.9, 0.55], [0.82, 0.44], [0.7],
    ]
    private static let period = 1.6

    var body: some View {
        // Enough bars for any height, cut where the page ends.
        GeometryReader { page in
            let bars = bars(filling: page.size.height)
            Color.clear
                .overlay(alignment: .top) {
                    bars.foregroundStyle(.white.opacity(0.12))
                        .overlay {
                            if !reduceMotion { sweep.mask(alignment: .top) { bars } }
                        }
                        .padding(.top, 20)
                        .padding(.horizontal, 2 + LyricStyle.rowInset)
                }
                .mask { LyricsEdgeFade(foot: reachesBottom ? 0 : 44) }
        }
        .ignoresSafeArea(.container, edges: reachesBottom ? .bottom : [])
        .accessibilityElement()
        .accessibilityLabel("Looking for lyrics")
    }

    private func bars(filling height: CGFloat) -> some View {
        let rows = CGFloat(Self.verses.joined().count), verses = CGFloat(Self.verses.count)
        let song = fontSize * (rows * 0.8 + (rows - verses) * 0.36 + verses * 0.75)
        let count = Self.verses.count * max(1, Int((height / max(song, 1)).rounded(.up)))
        return VStack(alignment: .leading, spacing: fontSize * 0.75) {
            ForEach(0..<count, id: \.self) { index in
                let verse = Self.verses[index % Self.verses.count]
                VStack(alignment: .leading, spacing: fontSize * 0.36) {
                    ForEach(verse.indices, id: \.self) { row in
                        GeometryReader { geometry in
                            RoundedRectangle(cornerRadius: 6, style: .continuous)
                                .frame(width: geometry.size.width * verse[row])
                        }
                        .frame(height: fontSize * 0.8)
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var sweep: some View {
        GeometryReader { geometry in
            TimelineView(.animation(minimumInterval: 1.0 / 60.0)) { timeline in
                let time = timeline.date.timeIntervalSinceReferenceDate
                let phase = time.truncatingRemainder(dividingBy: Self.period) / Self.period
                let band = geometry.size.width * 0.5
                LinearGradient(colors: [.clear, .white.opacity(0.2), .clear], startPoint: .leading, endPoint: .trailing)
                    .frame(width: band)
                    .offset(x: -band + (geometry.size.width + band) * phase)
            }
        }
    }
}

/// Lets the words fade out at the top and foot of the page, where a hard edge
/// used to cut through a line.
struct LyricsEdgeFade: View {
    var top: CGFloat = 20
    var foot: CGFloat = 44

    /// Eased at both ends, so there is no line where the fade sets in.
    private static let ramp: [Gradient.Stop] = [
        .init(color: .clear, location: 0),
        .init(color: .black.opacity(0.16), location: 0.25),
        .init(color: .black.opacity(0.5), location: 0.5),
        .init(color: .black.opacity(0.84), location: 0.75),
        .init(color: .black, location: 1),
    ]

    var body: some View {
        VStack(spacing: 0) {
            LinearGradient(stops: Self.ramp, startPoint: .top, endPoint: .bottom).frame(height: top)
            Color.black
            LinearGradient(stops: Self.ramp, startPoint: .bottom, endPoint: .top).frame(height: foot)
        }
    }
}
