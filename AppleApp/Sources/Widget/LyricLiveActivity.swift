#if os(iOS)
import ActivityKit
import AppIntents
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
                // Beside the camera, where it takes no height of its own.
                DynamicIslandExpandedRegion(.leading) {
                    LyricActivityPin(on: context.state.stays)
                        .padding(.leading, 4)
                }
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
    let pages: [LyricPage]
    @ViewBuilder let page: (LyricPage) -> Page

    var body: some View {
        ZStack {
            if let first = pages.first { sheet(first) }
            if LyricGate.works {
                ForEach(pages) { item in
                    sheet(item).mask { LyricGate(from: item.from) }
                }
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(verbatim: pages.first?.text ?? ""))
    }

    private func sheet(_ item: LyricPage) -> some View {
        page(item)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Color.black)
    }
}

/// Nothing before `from`, and solid from then on, without anyone being woken.
///
/// iOS runs timers in an activity by itself. This one began an hour before
/// `from`, so that is when it first shows an hour, seven signs from its end. Its
/// font draws every digit as a full square, and only that place is looked at.
/// The idea of a timer as a mask is from Fishtank by Winston Du
/// (github.com/winstondu/Fishtank).
private struct LyricGate: View {
    let from: Date

    private static let font = "LyricGate-Regular"
    static let works = UIFont(name: font, size: 10) != nil
    private static let side: CGFloat = 16

    var body: some View {
        GeometryReader { room in
            Text(from.addingTimeInterval(-3600), style: .timer)
                .font(.custom(Self.font, fixedSize: Self.side))
                .foregroundStyle(.white)
                .multilineTextAlignment(.trailing)
                .frame(width: Self.side * 9, height: Self.side, alignment: .trailing)
                .offset(x: -Self.side * 2)
                .frame(width: Self.side, height: Self.side, alignment: .leading)
                .clipped()
                // A little over, to keep the square's soft edges outside.
                .scaleEffect(
                    x: room.size.width / Self.side * 1.3, y: room.size.height / Self.side * 1.3
                )
                .position(x: room.size.width / 2, y: room.size.height / 2)
        }
        .environment(\.locale, Locale(identifier: "en_US_POSIX"))
        .environment(\.layoutDirection, .leftToRight)
        .accessibilityHidden(true)
    }
}

/// The sung line bright, the coming one dim under it, as on the lyrics page.
private struct LyricLines: View {
    let pages: [LyricPage]
    let size: CGFloat

    var body: some View {
        LyricDeck(pages: pages) { page in
            VStack(alignment: .leading, spacing: 3) {
                Text(verbatim: page.text ?? "♪")
                    .font(.system(size: size, weight: .bold))
                    .foregroundStyle(.white)
                    .lineLimit(2)
                    .minimumScaleFactor(0.7)
                    .layoutPriority(1)
                if let next = page.next {
                    Text(verbatim: next)
                        .font(.system(size: size * 0.74, weight: .semibold))
                        .foregroundStyle(.white.opacity(0.42))
                        .lineLimit(1)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

/// Two or three words beside the camera: the ones being sung, or, on its other
/// side, the ones after them.
private struct LyricPiece: View {
    let pages: [LyricPage]
    let coming: Bool

    var body: some View {
        LyricDeck(pages: pages) { page in
            Text(verbatim: coming ? page.next ?? "" : page.text ?? "♪")
                .font(.system(size: page.text == nil && !coming ? 15 : 10.5, weight: .bold))
                .foregroundStyle(.white.opacity(coming ? 0.45 : 1))
                .lineLimit(2)
                .minimumScaleFactor(0.7)
                .multilineTextAlignment(.center)
        }
    }
}

/// Holds the island open over other apps, or lets it fold away.
private struct LyricActivityPin: View {
    let on: Bool

    var body: some View {
        Button(intent: WidgetTransportIntent(command: TransportCommand.pinLyrics.rawValue)) {
            Image(systemName: on ? "pin.fill" : "pin")
                .font(.system(size: 12, weight: .bold))
                .foregroundStyle(.white.opacity(on ? 0.9 : 0.5))
                .frame(width: 28, height: 28)
                .background(.white.opacity(0.14), in: .circle)
                .contentShape(.circle)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(on ? "Stop Keeping Open" : "Keep Open")
    }
}
#endif
