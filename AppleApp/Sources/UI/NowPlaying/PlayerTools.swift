import SwiftUI
#if os(iOS)
import AVKit
import UIKit
#endif

/// One thing the player can do, ready to be drawn: as a button on the player or
/// as a row of the three-dot menu.
struct PlayerTool: Identifiable {
    enum Icon {
        case symbol(String)
        case automix
        /// iOS's own button, which alone may open the AirPlay list.
        case airPlay
    }

    let id: String
    var icon: Icon
    var label: String
    /// Whether it is on, for what can be on. Nil for what is simply done.
    var on: Bool?
    var busy = false
    var enabled = true
    /// Choices to offer in place of one action.
    var choices: AnyView?
    /// More choices, for a finger that stays.
    var extra: AnyView?
    var act: () -> Void = {}

    init(_ feature: PlayerFeature, symbol: String? = nil, label: String? = nil, on: Bool? = nil, busy: Bool = false,
         enabled: Bool = true, choices: AnyView? = nil, extra: AnyView? = nil, act: @escaping () -> Void = {}) {
        self.init(id: feature.rawValue, icon: .symbol(symbol ?? feature.symbol), label: label ?? feature.title, on: on,
                  busy: busy, enabled: enabled, choices: choices, extra: extra, act: act)
    }

    init(id: String, icon: Icon, label: String, on: Bool? = nil, busy: Bool = false, enabled: Bool = true,
         choices: AnyView? = nil, extra: AnyView? = nil, act: @escaping () -> Void = {}) {
        (self.id, self.icon, self.label, self.on, self.busy) = (id, icon, label, on, busy)
        (self.enabled, self.choices, self.extra, self.act) = (enabled, choices, extra, act)
    }
}

/// The buttons the listener put on the player, between Lyrics and Up Next, in
/// the style of their choosing. More than fit scroll.
struct PlayerToolBar: View {
    let tools: [PlayerTool]
    let style: PlayerButtonStyle
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    static let height: CGFloat = 44

    /// How wide the bar is with everything in it.
    static func width(of count: Int, style: PlayerButtonStyle) -> CGFloat {
        let count = CGFloat(count)
        return count == 0 ? 0 : count * slot(style) + max(0, count - 1) * spacing(style) + 2 * inset(style)
    }

    private static func slot(_ style: PlayerButtonStyle) -> CGFloat {
        switch style {
        case .glass: 44
        case .bubbles: 40
        case .minimal: 44
        case .original: 52
        }
    }

    private static func spacing(_ style: PlayerButtonStyle) -> CGFloat {
        switch style {
        case .glass, .minimal: 0
        case .bubbles: 8
        case .original: 1
        }
    }

    private static func inset(_ style: PlayerButtonStyle) -> CGFloat { style == .glass ? 4 : 0 }

    var body: some View {
        ViewThatFits(in: .horizontal) {
            row
            ScrollView(.horizontal) { row }
                .scrollIndicators(.hidden)
                .scrollBounceBehavior(.basedOnSize, axes: .horizontal)
        }
        .frame(maxWidth: Self.width(of: tools.count, style: style))
        .frame(height: Self.height)
        .modifier(BarShell(style: style))
        .animation(reduceMotion ? .easeOut(duration: 0.15) : .spring(response: 0.42, dampingFraction: 0.82), value: tools.map(\.id))
        .accessibilityElement(children: .contain)
    }

    private var row: some View {
        HStack(spacing: Self.spacing(style)) {
            ForEach(Array(tools.enumerated()), id: \.element.id) { index, tool in
                if style == .original, index > 0 {
                    Rectangle().fill(.white.opacity(0.2)).frame(width: 1, height: Self.height)
                }
                PlayerToolButton(tool: tool, style: style)
                    .frame(width: Self.slot(style), height: Self.height)
                    .transition(reduceMotion ? AnyTransition.opacity : .scale(scale: 0.6).combined(with: .opacity))
            }
        }
        .padding(.horizontal, Self.inset(style))
    }

    private struct BarShell: ViewModifier {
        let style: PlayerButtonStyle

        func body(content: Content) -> some View {
            switch style {
            case .glass: content.clipShape(Capsule()).artworkGlass(in: Capsule())
            case .bubbles: ChromeGlassGroup { content }
            case .minimal: content
            case .original: content.background(.white.opacity(0.12)).clipShape(Capsule())
            }
        }
    }
}

struct PlayerToolButton: View {
    let tool: PlayerTool
    let style: PlayerButtonStyle
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var on: Bool { tool.on == true }

    var body: some View {
        Group {
            if case .airPlay = tool.icon {
                #if os(iOS)
                shell { AirPlayRouteButton().frame(width: 26, height: 26) }
                #endif
            } else if let choices = tool.choices {
                Menu { choices } label: { face }
                    .menuOrder(.fixed)
            } else {
                Button {
                    Haptics.play(tool.on == nil ? .tap : on ? .toggleOff : .toggleOn)
                    tool.act()
                } label: { face }
                .buttonStyle(PlayerPressStyle(disc: nil, pressedScale: 0.88))
                .modifier(Extra(choices: tool.extra))
            }
        }
        .disabled(!tool.enabled)
        .opacity(tool.enabled ? 1 : 0.4)
        .animation(.easeOut(duration: 0.2), value: tool.enabled)
        .accessibilityIdentifier("player.tool.\(tool.id)")
        .accessibilityLabel(tool.label)
        .accessibilityAddTraits(on ? .isSelected : [])
        .help(tool.label)
    }

    private struct Extra: ViewModifier {
        let choices: AnyView?

        func body(content: Content) -> some View {
            if let choices { content.contextMenu { choices } } else { content }
        }
    }

    private var face: some View {
        shell {
            ZStack {
                glyph
                    .foregroundStyle(ink)
                    .symbolEffect(.bounce, options: .speed(1.4), value: reduceMotion ? false : on)
                    .opacity(tool.busy ? 0.35 : 1)
                if tool.busy { BusyRing(still: reduceMotion, tint: ink) }
            }
        }
    }

    private var ink: Color {
        switch style {
        case .glass, .bubbles: on ? .black.opacity(0.85) : .white.opacity(0.9)
        case .minimal: .white.opacity(on ? 1 : 0.68)
        case .original: on ? Theme.accent : .white.opacity(0.75)
        }
    }

    /// What stands behind the glyph, and lights up when the tool is on.
    private func shell<Glyph: View>(@ViewBuilder _ glyph: () -> Glyph) -> some View {
        let glyph = glyph()
        return ZStack {
            switch style {
            case .glass:
                Circle()
                    .fill(.white.opacity(0.9))
                    .frame(width: 36, height: 36)
                    .scaleEffect(on || reduceMotion ? 1 : 0.55)
                    .opacity(on ? 1 : 0)
                glyph
            case .bubbles:
                glyph
                    .frame(width: 40, height: 40)
                    .background(.white.opacity(on ? 0.88 : 0), in: Circle())
                    .artworkGlass(in: Circle(), interactive: true)
            case .minimal:
                glyph
                Circle()
                    .fill(.white)
                    .frame(width: 4, height: 4)
                    .offset(y: 17)
                    .scaleEffect(on ? 1 : 0.1)
                    .opacity(on ? 1 : 0)
            case .original:
                Rectangle().fill(.white.opacity(on ? 0.14 : 0))
                glyph
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .contentShape(Rectangle())
        .animation(reduceMotion ? .easeOut(duration: 0.12) : .spring(response: 0.34, dampingFraction: 0.72), value: on)
    }

    @ViewBuilder private var glyph: some View {
        switch tool.icon {
        case .symbol(let name):
            Image(systemName: name)
                .scaledFont(size: style == .original ? 21 : style == .minimal ? 19 : 16, weight: style == .original ? .regular : .semibold)
                .contentTransition(.symbolEffect(.replace))
        case .automix: AutomixGlyph(size: style == .original ? 20 : 19)
        case .airPlay: EmptyView()
        }
    }
}

/// A ring going round a glyph while what it asked for is on its way.
private struct BusyRing: View {
    let still: Bool
    let tint: Color
    @State private var turned = false

    var body: some View {
        Circle()
            .trim(from: 0, to: 0.7)
            .stroke(tint, style: StrokeStyle(lineWidth: 1.6, lineCap: .round))
            .frame(width: 28, height: 28)
            .rotationEffect(.degrees(turned ? 360 : 0))
            .onAppear {
                guard !still else { return }
                withAnimation(.linear(duration: 0.9).repeatForever(autoreverses: false)) { turned = true }
            }
    }
}

/// A tool as a row of the three-dot menu: a check for what can be on.
struct PlayerToolRow: View {
    let tool: PlayerTool

    var body: some View {
        Group {
            if let choices = tool.choices {
                Menu { choices } label: { label }
            } else if let on = tool.on {
                // Whatever it opens comes up once the menu is gone.
                Toggle(isOn: Binding(get: { on }, set: { _ in DispatchQueue.main.async { tool.act() } })) { label }
            } else {
                Button { DispatchQueue.main.async { tool.act() } } label: { label }
            }
        }
        .disabled(!tool.enabled)
    }

    private var label: some View {
        Label(tool.label, systemImage: symbol)
    }

    private var symbol: String {
        if case .symbol(let name) = tool.icon { return name }
        return PlayerFeature.automix.symbol
    }
}

#if os(iOS)
/// The system's AirPlay button.
struct AirPlayRouteButton: UIViewRepresentable {
    func makeUIView(context: Context) -> AVRoutePickerView {
        let view = AVRoutePickerView()
        view.prioritizesVideoDevices = false
        view.tintColor = .white
        view.activeTintColor = .white
        return view
    }

    func updateUIView(_ view: AVRoutePickerView, context: Context) {}
}
#endif

/// What is playing, in one small mark: Lossless, Dolby Atmos or the codec.
struct QualityMark: View {
    let badge: PlaybackQualityBadge
    let style: PlayerButtonStyle
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var active = false

    var body: some View {
        content
            .opacity(badge.searching && active ? 0.5 : 1)
            .animation(reduceMotion ? nil : .smooth(duration: 0.3), value: badge)
            .task(id: [badge.searching, badge.premium, reduceMotion]) {
                active = false
                guard !reduceMotion, badge.searching || (badge.premium && style == .original) else { return }
                withAnimation(.easeInOut(duration: badge.searching ? 0.9 : 2.8).repeatForever(autoreverses: badge.searching)) {
                    active = true
                }
            }
    }

    @ViewBuilder private var content: some View {
        switch style {
        case .glass, .bubbles:
            label(size: 10.5)
                .foregroundStyle(.white.opacity(badge.premium ? 0.95 : 0.72))
                .padding(.horizontal, 8)
                .frame(height: 20)
                .background(.white.opacity(badge.premium ? 0.2 : 0.12), in: Capsule())
        case .minimal:
            label(size: 11.5).foregroundStyle(.white.opacity(badge.premium ? 0.8 : 0.55))
        case .original:
            label(size: 12.5)
                .foregroundStyle(.white.opacity(badge.premium ? 0.7 : 0.45))
                .overlay {
                    if badge.premium, !reduceMotion {
                        GeometryReader { area in
                            LinearGradient(colors: [.clear, .white.opacity(0.7), .clear], startPoint: .leading, endPoint: .trailing)
                                .offset(x: area.size.width * (active ? 1 : -1))
                        }
                        .mask { label(size: 12.5) }
                    }
                }
        }
    }

    private func label(size: CGFloat) -> some View {
        HStack(spacing: 4) {
            Image(systemName: badge.upgraded ? "checkmark.circle.fill" : badge.searching ? "arrow.up.circle" : badge.symbol)
                .contentTransition(.symbolEffect(.replace))
            Text(badge.title).lineLimit(1).minimumScaleFactor(0.8)
        }
        .font(.system(size: size, weight: .semibold))
    }
}

/// Where the music comes from, over the cover.
struct PlayingFromCaption: View {
    let text: String
    let style: PlayerButtonStyle

    var body: some View {
        switch style {
        case .glass, .bubbles:
            words(.footnote)
                .padding(.horizontal, 12)
                .frame(height: 26)
                .artworkGlass(in: Capsule())
        case .minimal, .original:
            words(style == .minimal ? .footnote : .subheadline)
                .foregroundStyle(.white.opacity(0.92))
                .shadow(color: .black.opacity(0.55), radius: 5, y: 1)
        }
    }

    private func words(_ font: Font) -> some View {
        Text(text).font(font.weight(.semibold)).foregroundStyle(.white.opacity(0.92)).lineLimit(1)
    }
}
