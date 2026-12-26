import SwiftUI

/// The player's movements in one place, so that what moves together keeps
/// the same time.
enum PlayerMotion {
    /// The cover travelling to a pane's header and back, with everything that
    /// makes room for it. No overshoot: the cover lands on a thumbnail.
    static let pane = Animation.smooth(duration: 0.44)
    /// The backdrop coming back, once the cover has all but landed.
    static let backdropReturn = Animation.easeInOut(duration: 0.28).delay(0.26)
    /// The deck sliding away under the lyrics and back.
    static let deck = Animation.smooth(duration: 0.42)
    /// A bar thickening under a finger, and settling when it lifts.
    static let grab = Animation.spring(response: 0.34, dampingFraction: 0.72)

    static func press(_ pressed: Bool) -> Animation {
        pressed ? .easeOut(duration: 0.1) : .spring(response: 0.42, dampingFraction: 0.58)
    }
}

/// A transport key under a finger: it gives a little and a soft disc shows
/// behind it, both springing back on release.
struct PlayerPressStyle: ButtonStyle {
    var disc: CGFloat? = 76
    var pressedScale: CGFloat = 0.86
    /// The disc's colour, which over the artwork is always white.
    var tint = Color.white
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func makeBody(configuration: Configuration) -> some View {
        let pressed = configuration.isPressed
        configuration.label
            .scaleEffect(pressed && !reduceMotion ? pressedScale : 1)
            .background {
                if let disc {
                    Circle()
                        .fill(tint.opacity(pressed ? 0.16 : 0))
                        .frame(width: disc, height: disc)
                        .scaleEffect(pressed || reduceMotion ? 1 : 0.7)
                }
            }
            .animation(PlayerMotion.press(pressed), value: pressed)
    }
}

extension ButtonStyle where Self == PlayerPressStyle {
    /// A card or tile under a finger: it sinks a little and springs back.
    static var card: PlayerPressStyle { PlayerPressStyle(disc: nil, pressedScale: 0.95) }
}

/// The two arrowheads of a skip key. A skip runs them along by one: a new one
/// grows at the back, the front one shrinks away, and the row ends up looking
/// as it began, ready for the next.
struct SkipGlyph: View {
    var forward: Bool
    /// Height of one arrowhead.
    var size: CGFloat
    /// Counts the skips made with this key.
    var trigger: Int
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        SkipRow(run: Double(trigger), size: size)
            .animation(reduceMotion ? nil : .spring(response: 0.42, dampingFraction: 0.8), value: trigger)
            .scaleEffect(x: forward ? 1 : -1)
            .accessibilityHidden(true)
    }
}

/// The arrowheads part of the way through a run. Whole numbers all look the
/// same, so skips in quick succession run straight on into each other.
private struct SkipRow: View, Animatable {
    var run: Double
    let size: CGFloat

    var animatableData: Double {
        get { run }
        set { run = newValue }
    }

    var body: some View {
        let travel = CGFloat(run - run.rounded(.down))
        let step = size * 0.86
        ZStack {
            head(scale: travel, x: -step / 2, anchor: .leading)
            head(scale: 1, x: -step / 2 + step * travel, anchor: .center)
            head(scale: 1 - travel, x: step / 2, anchor: .trailing)
        }
        .frame(width: step * 2, height: size)
    }

    private func head(scale: CGFloat, x: CGFloat, anchor: UnitPoint) -> some View {
        Image(systemName: "play.fill")
            .resizable()
            .scaledToFit()
            .frame(width: size, height: size)
            .scaleEffect(max(scale, 0.001), anchor: anchor)
            .opacity(Double(scale))
            .offset(x: x)
    }
}

/// Play turning into pause and back, with the spinner coming in only for a
/// wait long enough to notice.
struct PlayPauseGlyph: View {
    var playing: Bool
    var buffering: Bool
    var size: CGFloat
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        ZStack {
            Image(systemName: playing ? "pause.fill" : "play.fill")
                .font(.system(size: size, weight: .semibold))
                .contentTransition(reduceMotion ? .opacity : .symbolEffect(.replace.downUp))
                .animation(.snappy(duration: 0.26), value: playing)
                .scaleEffect(buffering && !reduceMotion ? 0.6 : 1)
                .opacity(buffering ? 0 : 1)
            if buffering {
                ProgressView()
                    .controlSize(size > 30 ? .regular : .small)
                    .transition(.opacity)
            }
        }
        .animation(.easeInOut(duration: 0.22).delay(buffering ? 0.3 : 0), value: buffering)
    }
}

/// The scrubber and its times. While a finger is on it the bar thickens, the
/// row widens a touch and the times brighten and follow the finger.
struct PlayerScrubber: View {
    @Binding var scrubbing: Bool
    @Binding var mixViewOpen: Bool
    var showTotalDuration: Bool
    /// What is playing, between the two times, when the listener wants it there.
    var quality: PlaybackQualityBadge?
    var onQuality: () -> Void = {}
    var onRelease: () -> Void

    @Environment(PlaybackController.self) private var controller
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// Where the finger is, while there is one.
    @State private var held: Double?

    var body: some View {
        // One beat clock for the bar and the "Mixing" label, so they breathe
        // on the same beat.
        MixPulseScope { pulse in content(pulse: pulse) }
    }

    private var live: Bool {
        controller.dolbyRenderer != nil && controller.nerd?.codec == "Live HLS"
    }

    private func content(pulse: MixPulse) -> some View {
        VStack(spacing: 4) {
            if live {
                Capsule().fill(.white.opacity(0.26)).frame(height: 2)
                    .accessibilityHidden(true)
            } else {
                ThinSlider(
                    // Whole seconds are about a point of the bar.
                    value: controller.positionSecond,
                    maximum: controller.duration,
                    // A scrub always shows the finger: no blend look, and the
                    // transition window hidden while scrubbing.
                    mixing: controller.smartMixInProgress && !scrubbing,
                    transitionWindow: scrubbing ? nil : controller.smartTransitionWindow.flatMap { w in
                        w.end > w.start ? w.start...w.end : nil
                    },
                    bestPartFraction: controller.bestPartMs.flatMap { ms in
                        guard controller.duration > 0 else { return nil }
                        let fraction = (Double(ms) / 1000.0) / controller.duration
                        return fraction > 0 && fraction < 1 ? fraction : nil
                    },
                    onEditingChanged: { controller.seek(to: $0) },
                    onDraggingChanged: { dragging in
                        scrubbing = dragging
                        if !dragging { onRelease() }
                    },
                    mixPulse: pulse,
                    onHeld: { held = $0 }
                )
                .tint(.white)
            }

            // Times stay at the ends; the centre slot is pinned to the row's
            // true centre whatever the widths of the times.
            ZStack {
                HStack(spacing: 8) {
                    Text(NowPlayingView.timestamp(shown))
                        .frame(minWidth: 48, alignment: .leading)
                    Spacer(minLength: 0)
                    if live {
                        HStack(spacing: 4) {
                            Circle().fill(.red).frame(width: 6, height: 6)
                            Text("LIVE").bold()
                        }
                        .frame(minWidth: 48, alignment: .trailing)
                    } else {
                        Text(trailing)
                            .frame(minWidth: 48, alignment: .trailing)
                    }
                }
                if let quality {
                    Button(action: onQuality) { QualityMark(badge: quality, style: PlayerLook.shared.style) }
                        .buttonStyle(PlayerPressStyle(disc: nil, pressedScale: 0.94))
                        .opacity(pulse.labelShown ? 0 : 1)
                        .animation(.easeInOut(duration: 0.4), value: pulse.labelShown)
                        .accessibilityHidden(pulse.labelShown)
                        .accessibilityLabel([quality.title, quality.activity].compactMap { $0 }.joined(separator: ", "))
                        .accessibilityHint("Shows the audio pipeline")
                }
                // "Mixing", breathing on the same beat; tapping it opens the
                // mix view.
                if pulse.labelShown {
                    MixingLabel(pulse: pulse) { mixViewOpen = true }
                }
            }
            .font(.caption.monospacedDigit().weight(.semibold))
            .foregroundStyle(.white.opacity(grabbed ? 1 : 0.55))
            .offset(y: grabbed && !reduceMotion ? 3 : 0)
            .shadow(color: .black.opacity(0.4), radius: 3, y: 1)
        }
        .scaleEffect(grabbed && !reduceMotion ? 1.035 : 1)
        .animation(reduceMotion ? .easeOut(duration: 0.12) : PlayerMotion.grab, value: grabbed)
    }

    private var grabbed: Bool { held != nil }
    private var shown: Double { held ?? controller.positionSecond }

    /// Remaining time by default, or the song's length with
    /// `show_total_duration` on.
    private var trailing: String {
        guard controller.duration > 0 else { return "—" }
        if showTotalDuration { return NowPlayingView.timestamp(controller.duration) }
        return "-\(NowPlayingView.timestamp(max(0, controller.duration - shown)))"
    }
}

/// The volume bar. It moves by as much as the finger does, from wherever the
/// finger lands, so touching it never makes the music jump.
struct PlayerVolumeRow: View {
    /// Pins the speakers to the row's outer edges, so its ends are the
    /// speakers' own rather than their frames'.
    var hugsGlyphs = false

    @Environment(PlaybackController.self) private var controller
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// The level when the finger landed, while there is a finger.
    @State private var start: Double?

    var body: some View {
        let level = min(max(controller.sliderVolume, 0), 1)
        let held = start != nil
        HStack(spacing: 12) {
            speaker("speaker.fill", held: held, alignment: .leading)
            GeometryReader { geo in
                let width = max(geo.size.width, 1)
                let height: CGFloat = held ? 12 : 7
                Capsule()
                    .fill(.white.opacity(0.26))
                    .overlay(alignment: .leading) {
                        Rectangle()
                            .fill(.white.opacity(held ? 1 : 0.72))
                            .frame(width: width * level)
                    }
                    .clipShape(Capsule())
                    .frame(height: height)
                    .frame(maxHeight: .infinity)
                    .contentShape(Rectangle())
                    .gesture(
                        DragGesture(minimumDistance: 0)
                            .onChanged { drag in
                                #if os(macOS)
                                // A pointer clicks where it wants the level.
                                start = level
                                controller.sliderVolume = min(max(0, drag.location.x / width), 1)
                                #else
                                let from = start ?? level
                                start = from
                                controller.sliderVolume = min(max(0, from + drag.translation.width / width), 1)
                                #endif
                            }
                            .onEnded { _ in start = nil }
                    )
            }
            .frame(height: 30)
            .disabled(controller.volumeSliderDisabled)
            speaker("speaker.wave.3.fill", held: held, alignment: .trailing)
        }
        .scaleEffect(held && !reduceMotion ? 1.035 : 1)
        .animation(reduceMotion ? .easeOut(duration: 0.12) : PlayerMotion.grab, value: held)
        .leftToRightAlways()
        .followsSystemVolume()
        .accessibilityElement()
        .accessibilityLabel("Volume")
        .accessibilityValue("\(Int(controller.sliderVolume * 100)) percent")
        .accessibilityHint(controller.volumeSliderDisabledReason.map { Text($0) } ?? Text(""))
        .accessibilityAdjustableAction { direction in
            switch direction {
            case .increment: controller.stepSliderVolume(direction: 1)
            case .decrement: controller.stepSliderVolume(direction: -1)
            default: break
            }
        }
    }

    private func speaker(_ name: String, held: Bool, alignment: Alignment) -> some View {
        Image(systemName: name)
            .scaledFont(size: 12, weight: .semibold)
            .foregroundStyle(.white.opacity(held ? 1 : 0.6))
            .frame(width: 20, height: 16, alignment: hugsGlyphs ? alignment : .center)
            .playerGlyph()
    }
}

/// Lyrics and Up Next at the foot of the player: a plain glyph, which an open
/// pane turns into a light disc with the glyph cut out of it.
struct PaneGlyph: View {
    var image: ImageResource
    var selected: Bool
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        ZStack {
            glyph
                .foregroundStyle(.white.opacity(0.72))
                .opacity(selected ? 0 : 1)
            ZStack {
                Circle().fill(.white.opacity(0.88))
                glyph.blendMode(.destinationOut)
            }
            .compositingGroup()
            .frame(width: 38, height: 38)
            .scaleEffect(selected || reduceMotion ? 1 : 0.6)
            .opacity(selected ? 1 : 0)
        }
        .frame(width: 44, height: 44)
        .contentShape(Circle())
        .animation(.spring(response: 0.36, dampingFraction: 0.74), value: selected)
    }

    private var glyph: some View {
        Image(image)
            .resizable()
            .scaledToFit()
            .frame(width: 24, height: 24)
    }
}
