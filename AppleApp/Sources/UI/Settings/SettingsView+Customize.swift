import SwiftUI
import BitChordShared

// Everything this version does differently from the original BitChord, each with
// a switch, and everything the player can do, each with a place.
extension SettingsView {
    func buildCustomizeRows(_ rows: inout SettingsRows) {
        let look = PlayerLook.shared

        rows.group()
        rows.row("Preview", "customize", "enhanced", "player", "menu") {
            PlayerPreview()
        }

        rows.group("Start From", footer: "Sets everything on this page at once.")
        for preset in PlayerLook.Preset.allCases {
            rows.row(preset.title, "preset", "reset", "default", "stock", "original", "declutter") {
                SettingsChoice(
                    title: LocalizedStringKey(preset.title), detail: LocalizedStringKey(preset.detail),
                    selected: look.preset == preset
                ) {
                    Haptics.play(.select)
                    withAnimation { look.apply(preset) }
                }
            }
        }

        rows.group("Button Style")
        rows.row("Button Style", "design", "glass", "look", "theme") {
            ButtonStyleChooser()
        }

        for group in [PlayerFeature.Group.lyrics, .sound, .more, .song] {
            rows.group(LocalizedStringKey(group.title), footer: group == .song ? nil : Self.placesKey)
            for feature in PlayerFeature.inGroup(group) {
                rows.row(feature.title, "button", "menu", "three dots", "hide", "show", feature.rawValue) {
                    PlaceRow(feature: feature)
                }
            }
        }

        rows.group("Behavior")
        rows.row("Slider Moves the Phone’s Volume", "volume", "buttons", "loud") {
            look.toggle(.phoneVolume, "Slider Moves the Phone’s Volume", detail: "Off, BitChord keeps a volume of its own")
        }
        rows.row("Drag Anywhere on the Song Bar", "seek", "scrub", "progress") {
            look.toggle(.dragAnywhere, "Drag Anywhere on the Song Bar", detail: "Off, the song jumps to where you touch")
        }
        rows.row("Come Back to the Player", "open", "return", "background") {
            look.toggle(.returnsToPlayer, "Come Back to the Player", detail: "When a song plays and you return to BitChord")
        }
        rows.row("Songs above Suggestions", "search", "typing", "completions") {
            look.toggle(.songsFirst, "Songs above Suggestions", detail: "While you type a search")
        }
        rows.row("Lines Follow One by One", "lyrics", "animation", "cascade") {
            look.toggle(.cascade, "Lines Follow One by One", detail: "How the lyrics move to the next line")
        }
        rows.row("Show Breaks Ahead", "three dots", "instrumental", "lyrics") {
            look.toggle(.dotsAhead, "Show Breaks Ahead", detail: "Three dots among the coming lines")
        }
        rows.row("Mix Wherever It Fits Best", "automix", "transition", "skip", "intro") {
            look.toggle(.freeJoins, "Mix Wherever It Fits Best", detail: "Off, always the end of one song into the start of the next")
        }

        rows.group("From the Original")
        rows.row("Speed Songs Up to Match", "automix", "tempo", "faster", "beat") {
            look.toggle(.speedsUp, "Speed Songs Up to Match", detail: "Automix may play the next song slightly faster")
        }
        rows.row("Shuffle and Repeat below the Queue", "autoplay", "automix", "pill", "modes") {
            look.toggle(.queueModes, "Shuffle and Repeat below the Queue")
        }
        rows.row("All Marks on Up Next", "autoplay", "automix", "badge") {
            look.toggle(.queueMarks, "All Marks on Up Next", detail: "Also for AutoPlay and Automix")
        }
        rows.row("Name of the Speaker", "output", "headphones", "caption") {
            look.toggle(.outputName, "Name of the Speaker", detail: "Under the player’s buttons")
        }
        rows.row("Lyrics Credit and Timing", "synced locally", "source", "notice") {
            look.toggle(.lyricsCredit, "Lyrics Credit and Timing", detail: "Whose lyrics they are and how they were timed")
        }
        rows.row("Progress on the Mini Player", "line", "bar") {
            look.toggle(.miniProgress, "Progress on the Mini Player")
        }
        rows.row("Original Playback Keys", "play", "pause", "skip", "icons") {
            look.toggle(.originalKeys, "Original Playback Keys")
        }

        rows.group()
        rows.row("Listen Together", "party", "server", "friends", "code", when: look.place(.listenTogether) != .off) {
            SettingsLink("Listen Together") { ListenTogetherView() }
        }
    }

    private static let placesKey: LocalizedStringKey =
        "\(Image(systemName: FeaturePlace.player.symbol)) on the player   \(Image(systemName: FeaturePlace.menu.symbol)) in the three-dot menu   \(Image(systemName: FeaturePlace.off.symbol)) off"
}

extension FeaturePlace {
    var symbol: String {
        switch self {
        case .player: "iphone"
        case .menu: "ellipsis"
        case .off: "eye.slash"
        }
    }
}

extension PlayerLook.Preset {
    var detail: String {
        switch self {
        case .clean: String(localized: "Nothing on the player but what you need")
        case .everythingInMenu: String(localized: "The player stays clean and nothing is missing")
        case .original: String(localized: "Buttons and behavior as they were")
        }
    }
}

private extension PlayerLook {
    func toggle(_ item: PlayerSwitch, _ title: LocalizedStringKey, detail: LocalizedStringKey? = nil) -> SettingsToggle {
        SettingsToggle(title, detail: detail, isOn: Binding(get: { self.on(item) }, set: { self.set(item, $0) }))
    }
}

/// A feature and its place: on the player, in the menu, or nowhere.
private struct PlaceRow: View {
    let feature: PlayerFeature

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: feature.symbol)
                .scaledFont(size: 16, weight: .medium)
                .foregroundStyle(place == .off ? AnyShapeStyle(.tertiary) : AnyShapeStyle(Color.accentColor))
                .frame(width: 26)
                .accessibilityHidden(true)
            SettingsLabel(LocalizedStringKey(feature.title), detail: feature.detail.map { LocalizedStringKey($0) })
            Spacer(minLength: 8)
            Picker(LocalizedStringKey(feature.title), selection: Binding(
                get: { place },
                set: { PlayerLook.shared.put(feature, $0) }
            )) {
                ForEach(feature.places) { place in
                    Image(systemName: place.symbol)
                        .accessibilityLabel(place.title)
                        .tag(place)
                }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .frame(width: CGFloat(feature.places.count) * 44)
        }
        .animation(.easeOut(duration: 0.2), value: place)
    }

    private var place: FeaturePlace { PlayerLook.shared.place(feature) }
}

/// The styles drawn as they look on the player, over colors like a cover's.
private struct ButtonStyleChooser: View {
    var body: some View {
        VStack(spacing: 12) {
            ZStack {
                LinearGradient(
                    colors: [Color(red: 0.42, green: 0.2, blue: 0.5), Color(red: 0.14, green: 0.2, blue: 0.42)],
                    startPoint: .topLeading, endPoint: .bottomTrailing
                )
                VStack(spacing: 14) {
                    QualityMark(badge: PlaybackQualityBadge(title: String(localized: "Lossless"), symbol: "waveform", premium: true), style: style)
                    PlayerToolBar(tools: samples, style: style)
                        .allowsHitTesting(false)
                }
                .id(style)
                .transition(.opacity.combined(with: .scale(scale: 0.96)))
            }
            .frame(height: 124)
            .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
            .environment(\.colorScheme, .dark)
            .accessibilityHidden(true)

            Picker("Button Style", selection: Binding(
                get: { style },
                set: { new in withAnimation(.smooth(duration: 0.3)) { PlayerLook.shared.use(new) } }
            )) {
                ForEach(PlayerButtonStyle.allCases) { Text($0.title).tag($0) }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
        }
        .padding(.vertical, 6)
    }

    private var style: PlayerButtonStyle { PlayerLook.shared.style }

    private var samples: [PlayerTool] {
        [PlayerTool(.karaoke, on: true), PlayerTool(.translate, on: false), PlayerTool(.musicVideo, on: false),
         PlayerTool(.audioOutput)]
    }
}
