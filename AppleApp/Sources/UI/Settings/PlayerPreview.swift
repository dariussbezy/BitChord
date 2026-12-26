import SwiftUI

/// The player as the Customize page has it: what stands on it, and beside it
/// what waits in the three-dot menu and what is off.
struct PlayerPreview: View {
    @Namespace private var places

    private var look: PlayerLook { .shared }

    var body: some View {
        HStack(alignment: .top, spacing: 16) {
            phone
            VStack(alignment: .leading, spacing: 14) {
                tray(.menu, "In the ⋯ Menu")
                tray(.off, "Off")
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.vertical, 8)
        .animation(.smooth(duration: 0.45), value: PlayerFeature.allCases.map(look.place))
        .animation(.smooth(duration: 0.3), value: look.style)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Preview")
        .accessibilityValue("\(features(.player).count) on the player, \(features(.menu).count) in the menu, \(features(.off).count) off")
    }

    private func features(_ place: FeaturePlace) -> [PlayerFeature] {
        PlayerFeature.allCases.filter { look.place($0) == place }
    }

    // MARK: - Beside it

    private func tray(_ place: FeaturePlace, _ title: LocalizedStringKey) -> some View {
        let features = features(place)
        return VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 5) {
                Text(title)
                Text(verbatim: "\(features.count)").monospacedDigit().contentTransition(.numericText())
            }
            .font(.caption.weight(.semibold))
            .foregroundStyle(.secondary)
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 22, maximum: 26), spacing: 4)], alignment: .leading, spacing: 4) {
                ForEach(features) { feature in
                    Image(systemName: feature.symbol)
                        .font(.system(size: 10.5, weight: .medium))
                        .foregroundStyle(place == .off ? AnyShapeStyle(.tertiary) : AnyShapeStyle(Color.accentColor))
                        .frame(width: 22, height: 22)
                        .background(.primary.opacity(place == .off ? 0.04 : 0.08), in: .rect(cornerRadius: 6, style: .continuous))
                        .matchedGeometryEffect(id: feature, in: places)
                }
            }
        }
    }

    // MARK: - The player

    /// Drawn at the size of a phone and then made small, so that its buttons are
    /// the player's own.
    private static let screen = CGSize(width: 330, height: 610), scale: CGFloat = 0.42

    private var phone: some View {
        VStack(spacing: 18) {
            cover
            VStack(alignment: .leading, spacing: 7) {
                HStack {
                    VStack(alignment: .leading, spacing: 7) {
                        Capsule().fill(.white.opacity(0.9)).frame(width: 130, height: 11)
                        Capsule().fill(.white.opacity(0.45)).frame(width: 90, height: 10)
                    }
                    Spacer()
                    ForEach(["star", "ellipsis"], id: \.self) { name in
                        Image(systemName: name)
                            .font(.system(size: 15, weight: .semibold))
                            .frame(width: 34, height: 34)
                            .background(.white.opacity(0.16), in: Circle())
                    }
                }
            }
            .padding(.horizontal, 22)
            VStack(spacing: 7) {
                bar(0.38)
                ZStack {
                    HStack {
                        Text(verbatim: "1:12")
                        Spacer()
                        Text(verbatim: "-2:04")
                    }
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(.white.opacity(0.55))
                    if look.place(.quality) == .player {
                        QualityMark(badge: PlaybackQualityBadge(title: String(localized: "Lossless"), symbol: "waveform", premium: true), style: look.style)
                            .transition(.opacity)
                    }
                }
            }
            .padding(.horizontal, 28)
            HStack(spacing: 52) {
                Image(systemName: "backward.fill").font(.system(size: 26))
                Image(systemName: "pause.fill").font(.system(size: 40))
                Image(systemName: "forward.fill").font(.system(size: 26))
            }
            bar(0.6).padding(.horizontal, 44)
            HStack(spacing: 8) {
                Image(systemName: "quote.bubble").font(.system(size: 20)).frame(width: 40)
                Spacer(minLength: 0)
                if !tools.isEmpty {
                    PlayerToolBar(tools: tools, style: look.style)
                        .layoutPriority(1)
                        .id(look.style)
                        .transition(.opacity)
                    Spacer(minLength: 0)
                }
                Image(systemName: "list.bullet").font(.system(size: 20)).frame(width: 40)
            }
            .padding(.horizontal, tools.isEmpty ? 52 : 14)
        }
        .foregroundStyle(.white)
        .frame(width: Self.screen.width, height: Self.screen.height, alignment: .top)
        .background {
            LinearGradient(
                colors: [Color(red: 0.42, green: 0.2, blue: 0.5), Color(red: 0.12, green: 0.16, blue: 0.34)],
                startPoint: .top, endPoint: .bottom
            )
        }
        .clipShape(.rect(cornerRadius: 46, style: .continuous))
        .environment(\.colorScheme, .dark)
        .allowsHitTesting(false)
        .scaleEffect(Self.scale, anchor: .topLeading)
        .frame(width: Self.screen.width * Self.scale, height: Self.screen.height * Self.scale, alignment: .topLeading)
    }

    private var cover: some View {
        LinearGradient(
            colors: [Color(red: 0.98, green: 0.55, blue: 0.4), Color(red: 0.75, green: 0.25, blue: 0.55), Color(red: 0.42, green: 0.2, blue: 0.5)],
            startPoint: .topLeading, endPoint: .bottom
        )
        .overlay {
            Image(systemName: "music.note").font(.system(size: 76, weight: .semibold)).foregroundStyle(.white.opacity(0.28))
        }
        .overlay(alignment: .top) {
            if look.place(.playingFrom) == .player {
                PlayingFromCaption(text: String(localized: "Playing from \("YouTube")"), style: look.style)
                    .padding(.top, 34)
                    .transition(.opacity)
            }
        }
        .overlay(alignment: .bottom) {
            if look.place(.bestPart) == .player {
                Text("Best Part")
                    .font(.system(size: 13, weight: .semibold))
                    .padding(.horizontal, 14)
                    .padding(.vertical, 7)
                    .background(.white.opacity(0.22), in: Capsule())
                    .padding(.bottom, 12)
                    .transition(.opacity)
            }
        }
        .frame(height: 300)
    }

    private func bar(_ filled: CGFloat) -> some View {
        Capsule()
            .fill(.white.opacity(0.26))
            .frame(height: 7)
            .overlay(alignment: .leading) {
                GeometryReader { geo in
                    Capsule().fill(.white.opacity(0.8)).frame(width: geo.size.width * filled)
                }
            }
    }

    /// The buttons that stand between Lyrics and Up Next, as on the player.
    private var tools: [PlayerTool] {
        features(.player).filter { feature in
            switch feature {
            case .quality, .playingFrom, .bestPart, .lyricsSource, .lyricsOffset, .shareLyrics: false
            default: true
            }
        }.map { feature in
            feature == .automix
                ? PlayerTool(id: feature.rawValue, icon: .automix, label: feature.title)
                : PlayerTool(feature)
        }
    }
}
