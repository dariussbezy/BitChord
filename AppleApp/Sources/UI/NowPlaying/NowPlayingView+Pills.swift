import SwiftUI
import BitChordShared
import UniformTypeIdentifiers
import AVKit
import CoreImage
import CoreImage.CIFilterBuiltins
#if os(iOS)
import UIKit
import AVFAudio
#else
import AppKit
#endif

// Credits and the row of pane buttons at the foot.
extension NowPlayingView {
    /// Title and artist, with the like and the overflow menu beside them.
    var creditsRow: some View {
        // Upstream's portrait credits: title and artist at the same 20pt, the
        // title bold and white, the artist medium at 55% white, each crawling
        // when it overflows (the artist a beat behind a crawling title), and
        // the star and the menu beside them as two 34pt glyph discs.
        let current = controller.current
        let artistColor = Color.white.opacity(0.55)
        return HStack(alignment: .center, spacing: 0) {
            // Old and new words share the place while one gives way to the other.
            ZStack(alignment: .leading) {
                creditLines(current, artistColor: artistColor)
                    .id(current?.id)
                    .transition(motionReduced ? AnyTransition.opacity : AnyTransition(.blurReplace))
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .animation(.smooth(duration: 0.4), value: current?.id)
            Spacer(minLength: 10)
            ChromeGlassGroup {
                HStack(spacing: 0) {
                    if auth.signedIn, current?.videoId != nil {
                        GlassCircleButton(
                            system: controller.isLiked ? "star.fill" : "star",
                            selected: controller.isLiked,
                            label: controller.isLiked ? String(localized: "Remove from Liked") : String(localized: "Like")
                        ) {
                            Haptics.play(.tap)
                            controller.toggleLike()
                        }
                        .help(controller.isLiked ? "Remove from Liked Music" : "Like")
                        .padding(.trailing, 8)
                    }
                    moreMenu
                }
            }
        }
        .padding(.horizontal, 24)
    }

    private func creditLines(_ current: QueueEntry?, artistColor: Color) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(spacing: 6) {
                Marquee(onOverflowChange: { titleCrawls = $0 }) {
                    Text(current?.title ?? String(localized: "Nothing playing"))
                        .font(.system(size: 20, weight: .bold))
                        .tracking(-0.2)
                        .foregroundStyle(.white)
                        // Legibility shadow: white text over a bright sleeve.
                        .shadow(color: .black.opacity(0.35), radius: 4, y: 1)
                }
                // Only a track YouTube gave an album id for leads anywhere.
                .contentShape(Rectangle())
                .onTapGesture {
                    guard let albumId = current?.albumId else { return }
                    appModel.openPage(browseId: albumId, title: current?.albumName ?? String(localized: "Album"))
                }
                .accessibilityAddTraits(current?.albumId != nil ? .isButton : [])
                // Explicit badge trails the title, matching Apple Music and
                // Spotify. It stays outside the Marquee so a crawling title
                // does not drag the badge with it.
                if current?.isExplicit == true {
                    ExplicitMark(color: artistColor)
                        .layoutPriority(1)
                }
            }
            ArtistCreditText(
                credit: current?.artist ?? "",
                artistId: current?.artistId,
                font: .system(size: 20, weight: .medium),
                color: artistColor,
                marquee: (true, titleCrawls ? 0.6 : 0)
            )
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    /// Lyrics and Up Next, one towards each end, and between them whatever the
    /// listener put on the player: nothing, to begin with.
    var playerActionRow: some View {
        VStack(spacing: 10) {
            GeometryReader { geometry in
                let tools = paneTools
                HStack(spacing: 0) {
                    lyricsActionGlyph
                    Spacer(minLength: 8)
                    if !tools.isEmpty {
                        PlayerToolBar(tools: tools, style: PlayerLook.shared.style)
                            .layoutPriority(1)
                            .transition(.opacity.combined(with: .scale(scale: 0.94)))
                        Spacer(minLength: 8)
                    }
                    queueActionGlyph
                }
                .padding(.horizontal, actionRowEdgeInset(width: geometry.size.width, tools: tools.count))
                .animation(motionReduced ? .easeOut(duration: 0.15) : .smooth(duration: 0.34), value: tools.map(\.id))
            }
            .frame(height: 44)

            if PlayerLook.shared.on(.outputName), let outputName {
                Text(outputName)
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.white.opacity(0.62))
                    .lineLimit(1)
                    .transition(.opacity)
            }

            if let error = controller.lastError, !error.isEmpty {
                HStack(spacing: 10) {
                    Text(userFacingPlaybackError(error))
                        .font(.caption)
                        .lineLimit(2)
                        .foregroundStyle(.white.opacity(0.76))
                    if !controller.isBuffering {
                        Button("Retry") { controller.togglePlayPause() }
                            .font(.caption.weight(.semibold))
                            .buttonStyle(.borderedProminent)
                            .tint(.white.opacity(0.22))
                    }
                }
                .frame(maxWidth: .infinity)
                .padding(.top, 2)
                .accessibilityElement(children: .contain)
            }
        }
        .frame(maxWidth: .infinity)
    }

    private func userFacingPlaybackError(_ error: String) -> String {
        if error.localizedCaseInsensitiveContains("offline playback is on") { return error }
        if error.localizedCaseInsensitiveContains("waiting for the network")
            || error.localizedCaseInsensitiveContains("notconnected")
            || error.localizedCaseInsensitiveContains("network") { return String(localized: "Waiting for a connection.") }
        return String(localized: "Playback couldn't continue.")
    }

    /// Where the action row's two 44pt buttons start in from either edge: their
    /// centres stand a fifth of the way in, as in Music, or further out to make
    /// room for the buttons between them.
    func actionRowEdgeInset(width: CGFloat, tools: Int = 0) -> CGFloat {
        let inset = max(0, width * 0.2 - 22)
        guard tools > 0 else { return inset }
        let bar = PlayerToolBar.width(of: tools, style: PlayerLook.shared.style)
        return max(16, min(inset, (width - bar - 2 * (44 + 14)) / 2))
    }

    /// Where the two glyphs' ink starts in from either edge: the button inset,
    /// the 24pt image's place in its 44pt button, and the 2 of 24 units each
    /// drawing leaves clear at its outer side.
    func actionGlyphInkInset(width: CGFloat) -> CGFloat {
        actionRowEdgeInset(width: width, tools: paneTools.count) + (44 - 24) / 2 + 2
    }

    func actionGlyph(
        _ image: ImageResource,
        selected: Bool,
        label: String,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) { PaneGlyph(image: image, selected: selected) }
            .buttonStyle(PlayerPressStyle(disc: nil))
            .accessibilityLabel(label)
            .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
    }

    var lyricsActionGlyph: some View {
        actionGlyph(.bchLyrics, selected: pane == .lyrics, label: String(localized: "Lyrics")) {
            Haptics.play(.expand)
            pane = pane == .lyrics ? .main : .lyrics
        }
    }

    /// The Up Next glyph with a mark for the queue modes that are on.
    /// They go while the queue is open, where the switches themselves are.
    var queueActionGlyph: some View {
        let queueOpen = pane == .queue
        return actionGlyph(.bchQueue, selected: queueOpen, label: String(localized: "Up Next")) {
            Haptics.play(.expand)
            pane = queueOpen ? .main : .queue
        }
        .modifier(QueueStateMarks(outset: 0, shown: !queueOpen))
    }
}
