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

// Position and transport controls, and the More menu.
extension NowPlayingView {
    /// The scrubber with its times.
    var positionControls: some View {
        PlayerScrubber(
            scrubbing: $lyricsScrubbing,
            mixViewOpen: $mixViewOpen,
            showTotalDuration: showTotalDuration,
            quality: pane == .main && PlayerLook.shared.place(.quality) == .player ? controller.qualityBadge : nil,
            onQuality: { sheet = .pipeline },
            onRelease: { lyricsControlActivity += 1 }
        )
        // While a blend runs the controls stay shown on the lyrics and queue
        // panes, as upstream keeps the deck through a mix: the lyrics
        // auto-hide timer is restarted before it can fire, and the queue deck
        // is held open.
        .task(id: controller.smartMixInProgress) {
            guard controller.smartMixInProgress else { return }
            queueControlsOpen = true
            while controller.smartMixInProgress && !Task.isCancelled {
                lyricsControlActivity += 1
                queueControlsOpen = true
                do {
                    try await Task.sleep(for: .seconds(2))
                } catch {
                    return
                }
            }
        }
    }

    /// Skip, play, skip, spread across the deck as in Music. Shuffle and
    /// repeat live at the head of Up Next.
    ///
    /// Every key carries an explicit `accessibilityLabel` as well as `.help()`,
    /// which only the Mac shows.
    var playerTransport: some View {
        HStack(spacing: 0) {
            let classic = PlayerLook.shared.on(.originalKeys)
            Button {
                Haptics.play(.skipPrevious)
                skipsBack += 1
                controller.previous()
            } label: {
                Group {
                    if classic { classicKey(.bchPrevious, size: 53).scaleEffect(y: 0.85) }
                    else { SkipGlyph(forward: false, size: 30, trigger: skipsBack) }
                }
                    .playerGlyph()
                    .frame(width: 76, height: 76)
                    .contentShape(Rectangle())
            }
            .buttonStyle(PlayerPressStyle())
            .disabled(!controller.canPlayPrevious)
            .opacity(controller.canPlayPrevious ? 1 : 0.35)
            .help("Previous")
            .accessibilityLabel("Previous track")
            .frame(maxWidth: 112)

            Button {
                Haptics.play(controller.isPlaying ? .pause : .resume)
                controller.togglePlayPause()
            } label: {
                Group {
                    if classic, !controller.isBuffering {
                        classicKey(controller.isPlaying ? .bchTransportPause : .bchTransportPlay, size: 74)
                    } else {
                        PlayPauseGlyph(playing: controller.isPlaying, buffering: controller.isBuffering, size: 46)
                    }
                }
                    .tint(.white)
                    .playerGlyph()
                    .frame(width: 80, height: 80)
                    .contentShape(Rectangle())
            }
            .buttonStyle(PlayerPressStyle(disc: 84))
            .disabled(controller.current == nil && !controller.isBuffering)
            .help(controller.isPlaying ? "Pause" : "Play")
            .accessibilityLabel(controller.isBuffering ? "Buffering" : (controller.isPlaying ? "Pause" : "Play"))
            .frame(maxWidth: 112)

            Button {
                Haptics.play(.skipNext)
                skipsForward += 1
                controller.next()
            } label: {
                Group {
                    if classic { classicKey(.bchNext, size: 53).scaleEffect(y: 0.85) }
                    else { SkipGlyph(forward: true, size: 30, trigger: skipsForward) }
                }
                    .playerGlyph()
                    .frame(width: 76, height: 76)
                    .contentShape(Rectangle())
            }
            .buttonStyle(PlayerPressStyle())
            .disabled(!controller.canPlayNext)
            .opacity(controller.canPlayNext ? 1 : 0.35)
            .help("Next")
            .accessibilityLabel("Next track")
            .frame(maxWidth: 112)
        }
        .leftToRightAlways()
        .foregroundStyle(.white)
        .animation(.easeOut(duration: 0.2), value: controller.canPlayNext)
        .animation(.easeOut(duration: 0.2), value: controller.canPlayPrevious)
    }

    /// A key as the original draws it.
    private func classicKey(_ image: ImageResource, size: CGFloat) -> some View {
        Image(image).resizable().scaledToFit().frame(width: size, height: size)
    }

    @ViewBuilder
    var moreMenu: some View {
        #if os(macOS)
        Button {
            showMorePopover.toggle()
        } label: {
            Image(systemName: "ellipsis")
                .scaledFont(size: 15, weight: .semibold)
                .foregroundStyle(.white)
                .frame(width: 34, height: 34)
                .artworkGlass(in: Circle(), interactive: true)
                .contentShape(Circle())
        }
        .buttonStyle(.plain)
        .popover(isPresented: $showMorePopover, arrowEdge: .bottom) {
            if let current = controller.current {
                NowPlayingMorePopover(
                    entry: current,
                    isPresented: $showMorePopover,
                    tool: tool
                )
            }
        }
        .help("More")
        .accessibilityLabel("More")
        #else
        Menu {
            if let current = controller.current {
                NowPlayingMoreMenuContent(
                    entry: current,
                    tool: tool,
                    chooseLanguage: { sheet = .language }
                )
            }
        } label: {
            Image(systemName: "ellipsis")
                .scaledFont(size: 15, weight: .semibold)
                .foregroundStyle(.white)
                .frame(width: 34, height: 34)
                .artworkGlass(in: Circle(), interactive: true)
                .contentShape(Circle())
        }
        // .fixed keeps the menu's top-to-bottom order even when it opens
        // upward from the lower half of the screen; the default .priority
        // flips the entire menu upside-down in that case.
        .menuOrder(.fixed)
        .help("More")
        #endif
    }

    static func timestamp(_ seconds: Double) -> String {
        guard seconds.isFinite, seconds >= 0 else { return "0:00" }
        let total = Int(seconds.rounded())
        let mins = total / 60
        let secs = total % 60
        let hours = mins / 60
        return hours > 0
            ? String(format: "%d:%02d:%02d", hours, mins % 60, secs)
            : String(format: "%d:%02d", mins, secs)
    }
}
