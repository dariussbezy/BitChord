#if os(iOS)
import ActivityKit
import SwiftUI
import UIKit
import WidgetKit

/// The line being sung, on the Lock Screen and in the Dynamic Island: the words
/// and nothing else, as the player shows the song beside it. The app sends them
/// (`LyricActivityController`); this draws them, each at its own moment.
struct LyricLiveActivity: Widget {
    private static let page = URL(string: "bitchord://open-player?screen=lyrics")

    var body: some WidgetConfiguration {
        ActivityConfiguration(for: LyricActivityAttributes.self) { context in
            LyricLines(pages: context.shown.pages, size: 21)
                .frame(height: 78)
                .padding(.horizontal, 18)
                .padding(.vertical, 12)
                .activityBackgroundTint(Color.black)
                .activitySystemActionForegroundColor(Color.white)
                .widgetURL(Self.page)
        } dynamicIsland: { context in
            DynamicIsland {
                DynamicIslandExpandedRegion(.bottom) {
                    LyricLines(pages: context.shown.pages, size: 19)
                        .frame(height: 64)
                        .padding(.horizontal, 6)
                }
            } compactLeading: {
                LyricPiece(pages: context.shown.pieces(), coming: false)
                    .frame(width: 50, height: 28)
            } compactTrailing: {
                LyricPiece(pages: context.shown.pieces(), coming: true)
                    .frame(width: 50, height: 28)
            } minimal: {
                LyricPiece(pages: context.shown.pieces(), coming: false)
                    .frame(width: 45, height: 28)
            }
            .widgetURL(Self.page)
        }
    }
}

private extension ActivityViewContext<LyricActivityAttributes> {
    /// Words that stopped being sent belong to a moment long gone.
    var shown: LyricActivityAttributes.ContentState {
        var words = state
        if isStale {
            words.now.text = nil
            words.ahead = []
            words.next = nil
        }
        return words
    }
}

/// Pages on top of each other, each on black, and each there from its own
/// moment on. The one that was current when the app sent them lies under all of
/// them, for as long as nothing is seen of the others.
private struct LyricDeck<Page: View>: View {
    let sheets: [LyricSheet]
    @ViewBuilder let page: (LyricSheet) -> Page

    var body: some View {
        ZStack {
            if let first = sheets.first { sheet(first) }
            if LyricGate.works {
                ForEach(sheets) { item in
                    sheet(item)
                        .mask { LyricGate(from: item.from, quick: item.before != nil) }
                        .transition(.identity)
                }
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(verbatim: sheets.first?.page.text ?? ""))
    }

    private func sheet(_ item: LyricSheet) -> some View {
        page(item)
            // Changed at once: a fade between two updates would let the line
            // underneath through.
            .contentTransition(.identity)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Color.black)
            .clipped()
    }
}

/// Nothing before `from`, and solid from then on, without anyone being woken.
///
/// iOS runs timers in an activity by itself. This one began an hour before
/// `from`, so that is when it first shows an hour, seven signs from its end. Its
/// font draws every digit as a full square, and only that place is looked at.
/// The idea of a timer as a mask is from Fishtank by Winston Du
/// (github.com/winstondu/Fishtank).
///
/// iOS slides the digit in from its right, over a third of a second. The timer
/// lies on its side here, so that what it uncovers comes up from below.
private struct LyricGate: View {
    let from: Date
    /// Only the middle of the square is looked at, which it crosses almost at
    /// once: for the pictures of a movement, which follow each other closely.
    var quick = false

    private static let font = "LyricGate-Regular"
    static let works = UIFont(name: font, size: 10) != nil
    private static let side: CGFloat = 16
    /// How long after its moment the middle of the square is reached.
    private static let late = 0.11

    var body: some View {
        GeometryReader { room in
            Text(from.addingTimeInterval(-3600 - (quick ? Self.late : 0)), style: .timer)
                .font(.custom(Self.font, fixedSize: Self.side))
                .foregroundStyle(.white)
                .multilineTextAlignment(.trailing)
                .frame(width: Self.side * 9, height: Self.side, alignment: .trailing)
                .offset(x: -Self.side * 2)
                .frame(width: Self.side, height: Self.side, alignment: .leading)
                .clipped()
                .rotationEffect(.degrees(90))
                // A little over, to keep the square's soft edges outside.
                .scaleEffect(
                    x: room.size.width / Self.side * 1.3,
                    y: room.size.height / Self.side * (quick ? 6 : 1.3)
                )
                .position(x: room.size.width / 2, y: room.size.height / 2)
        }
        .environment(\.locale, Locale(identifier: "en_US_POSIX"))
        .environment(\.layoutDirection, .leftToRight)
        .accessibilityHidden(true)
    }
}

/// The sung line bright, the coming one dim under it, as on the lyrics page. On
/// a change the line below moves up, grows and lights, and takes the place of
/// the one above it.
private struct LyricLines: View {
    let pages: [LyricPage]
    let size: CGFloat

    private static let small: CGFloat = 0.74
    private static let dim = 0.42

    var body: some View {
        LyricDeck(sheets: LyricSheet.moving(pages)) { sheet in
            let done = CGFloat(sheet.progress), way = size * 1.45
            ZStack {
                if let before = sheet.before {
                    lines(before, lit: 1, next: 0)
                        .offset(y: -way * done)
                        .opacity(pow(1 - sheet.progress, 1.5))
                }
                lines(sheet.page, lit: sheet.progress, next: Self.dim * sheet.progress)
                    .offset(y: way * (1 - done))
            }
        }
    }

    private func lines(_ page: LyricPage, lit: Double, next: Double) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(verbatim: page.text ?? "♪")
                .font(.system(size: size, weight: .bold))
                .foregroundStyle(.white.opacity(Self.dim + (1 - Self.dim) * lit))
                .lineLimit(2)
                .minimumScaleFactor(0.7)
                .scaleEffect(Self.small + (1 - Self.small) * CGFloat(lit), anchor: .topLeading)
                .layoutPriority(1)
            if let coming = page.next {
                Text(verbatim: coming)
                    .font(.system(size: size * Self.small, weight: .semibold))
                    .foregroundStyle(.white.opacity(next))
                    .lineLimit(1)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// Two or three words beside the camera: the ones being sung, or, on its other
/// side, the ones after them.
private struct LyricPiece: View {
    let pages: [LyricPage]
    let coming: Bool

    var body: some View {
        LyricDeck(sheets: pages.map(LyricSheet.init)) { sheet in
            let page = sheet.page
            Text(verbatim: coming ? page.next ?? "" : page.text ?? "♪")
                .font(.system(size: page.text == nil && !coming ? 15 : 10.5, weight: .bold))
                .foregroundStyle(.white.opacity(coming ? 0.45 : 1))
                .lineLimit(2)
                .minimumScaleFactor(0.7)
                .multilineTextAlignment(.center)
        }
    }
}
#endif
