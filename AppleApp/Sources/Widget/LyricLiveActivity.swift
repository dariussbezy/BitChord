#if os(iOS)
import ActivityKit
import AppIntents
import SwiftUI
import WidgetKit

/// The line being sung, on the Lock Screen and in the Dynamic Island. The app
/// sends the words (`LyricActivityController`); this only draws them.
struct LyricLiveActivity: Widget {
    private static let page = URL(string: "bitchord://open-player?screen=lyrics")

    var body: some WidgetConfiguration {
        ActivityConfiguration(for: LyricActivityAttributes.self) { context in
            LyricActivityCard(state: context.state, stale: context.isStale)
                .activityBackgroundTint(Color.black.opacity(0.45))
                .activitySystemActionForegroundColor(Color.white)
                .widgetURL(Self.page)
        } dynamicIsland: { context in
            DynamicIsland {
                DynamicIslandExpandedRegion(.leading) {
                    LyricActivityCover(title: context.state.title, side: 44, radius: 10)
                        .padding(.leading, 4)
                }
                DynamicIslandExpandedRegion(.trailing) {
                    LyricActivityToggle(playing: context.state.playing)
                        .padding(.trailing, 4)
                }
                DynamicIslandExpandedRegion(.center) {
                    LyricActivityNames(state: context.state)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                DynamicIslandExpandedRegion(.bottom) {
                    LyricActivityLines(state: context.state, stale: context.isStale, size: 19)
                        .padding(.horizontal, 4)
                        .padding(.top, 6)
                }
            } compactLeading: {
                LyricActivityCover(title: context.state.title, side: 24, radius: 6)
            } compactTrailing: {
                // About sixty points beside the camera: two small lines of text
                // say more there than one that is cut after two words.
                Text(verbatim: context.isStale ? context.state.title : context.state.line ?? "♪")
                    .font(.system(size: 10, weight: .semibold))
                    .lineLimit(2)
                    .minimumScaleFactor(0.8)
                    .multilineTextAlignment(.leading)
                    .contentTransition(.opacity)
                    .frame(maxWidth: 64)
            } minimal: {
                // What is left when the island is shared with the player: the
                // line itself, as small as it can be read. A symbol only said
                // that there were lyrics somewhere.
                Text(verbatim: context.isStale ? "♪" : context.state.line ?? "♪")
                    .font(.system(size: context.state.line == nil || context.isStale ? 15 : 9, weight: .bold))
                    .lineLimit(3)
                    .minimumScaleFactor(0.75)
                    .multilineTextAlignment(.center)
                    .foregroundStyle(.white)
                    .contentTransition(.opacity)
                    .frame(maxWidth: 45)
            }
            .widgetURL(Self.page)
        }
    }
}

/// The Lock Screen's card.
private struct LyricActivityCard: View {
    let state: LyricActivityAttributes.ContentState
    let stale: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                LyricActivityCover(title: state.title, side: 36, radius: 8)
                LyricActivityNames(state: state)
                Spacer(minLength: 0)
                LyricActivityToggle(playing: state.playing)
            }
            LyricActivityLines(state: state, stale: stale, size: 21)
        }
        .padding(14)
        .foregroundStyle(.white)
    }
}

private struct LyricActivityNames: View {
    let state: LyricActivityAttributes.ContentState

    var body: some View {
        VStack(alignment: .leading, spacing: 1) {
            Text(verbatim: state.title)
                .font(.system(size: 14, weight: .semibold))
            Text(verbatim: state.artist)
                .font(.system(size: 12))
                .foregroundStyle(.white.opacity(0.65))
        }
        .lineLimit(1)
    }
}

/// The sung line bright, the coming one dim under it, as on the lyrics page.
private struct LyricActivityLines: View {
    let state: LyricActivityAttributes.ContentState
    let stale: Bool
    let size: CGFloat

    var body: some View {
        // Words that stopped being sent belong to a moment long gone.
        if !stale, state.line != nil || state.next != nil {
            VStack(alignment: .leading, spacing: 4) {
                Text(verbatim: state.line ?? "♪")
                    .font(.system(size: size, weight: .bold))
                    .foregroundStyle(.white)
                    .lineLimit(2)
                    .minimumScaleFactor(0.75)
                    .contentTransition(.opacity)
                if let next = state.next {
                    Text(verbatim: next)
                        .font(.system(size: size * 0.74, weight: .semibold))
                        .foregroundStyle(.white.opacity(0.42))
                        .lineLimit(1)
                        .contentTransition(.opacity)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityElement(children: .combine)
        }
    }
}

private struct LyricActivityToggle: View {
    let playing: Bool

    var body: some View {
        Button(intent: WidgetTransportIntent(command: "toggle")) {
            Image(systemName: playing ? "pause.fill" : "play.fill")
                .font(.system(size: 17, weight: .bold))
                .foregroundStyle(.white)
                .frame(width: 38, height: 38)
                .background(.white.opacity(0.18), in: .circle)
                .contentShape(.circle)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(playing ? "Pause" : "Play")
    }
}

/// The widget's cover, when it is this song's.
private struct LyricActivityCover: View {
    let title: String
    let side: CGFloat
    let radius: CGFloat

    var body: some View {
        ZStack {
            Color.white.opacity(0.14)
            if let snapshot = WidgetSnapshot.read(), snapshot.title == title,
               let data = snapshot.artwork, let image = platformImage(data) {
                Image(platform: image)
                    .resizable()
                    .scaledToFill()
            } else {
                Image(systemName: "music.note")
                    .font(.system(size: side * 0.45, weight: .medium))
                    .foregroundStyle(.white.opacity(0.7))
            }
        }
        .frame(width: side, height: side)
        .clipShape(.rect(cornerRadius: radius, style: .continuous))
        .accessibilityHidden(true)
    }
}
#endif
