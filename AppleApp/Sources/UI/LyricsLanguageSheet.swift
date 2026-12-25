import SwiftUI
import BitChordShared

/// Upstream `LyricsSourcesDialog`: which lyric databases the player may ask.
///
/// Presented from the Now Playing more menu, so the choice lives where lyrics
/// are used rather than only in Settings. Backed by the same
/// `lyrics_sources` / `lyrics_source_order` / `prioritize_syllable_sync` keys
/// the Settings screen writes through `AppSettings` — one store, two doors —
/// and deliberately minimal here (toggles in priority order + the word-synced
/// preference + reset), because reordering UI already has a home in Settings.
///
/// The order shown is the order they are tried. The last enabled source cannot
/// be switched off: an empty set is indistinguishable from lyrics being off,
/// and there is already a switch for that.
struct LyricsSourcesSheet: View {
    @Environment(\.dismiss) private var dismiss
    @State private var selection = LyricsSourceNames.normalizeList(
        PlatformSettings.shared.getString(key: "lyrics_sources", default: LyricsSourceNames.defaultEnabled)
    )
    @State private var order = LyricsSourceNames.normalizeList(
        PlatformSettings.shared.getString(key: "lyrics_source_order", default: LyricsSourceNames.defaultEnabled)
    )
    @State private var syllableSync = PlatformSettings.shared.getBoolean(key: "prioritize_syllable_sync", default: true)
    @State private var paxSenixKey = PlatformSettings.shared.getSecret(key: "paxsenix_api_key") ?? ""
    @State private var spicyLyricsKey = PlatformSettings.shared.getSecret(key: "spicylyrics_api_key") ?? ""

    /// Re-run the lookup for the track that is playing.
    ///
    /// Everything on this screen used to apply to the *next* track only: the
    /// settings were written, the current lyric was left exactly as it was, and
    /// there was no way from the player to ask again — so a wrong or missing
    /// lyric was unfixable without disabling sources globally and replaying the
    /// track. Upstream has a per-track provider picker; this is the part of it
    /// that makes the screen's own controls mean something where the listener is
    /// standing.
    var onSearchAgain: (() -> Void)? = nil

    var body: some View {
        NavigationStack {
            List {
                Section {
                    ForEach(orderedIds, id: \.self) { id in
                        if let source = LyricsSourceOption.all.first(where: { $0.name == id }) {
                            Toggle(isOn: enabledBinding(source.name)) {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(source.label)
                                    Text(source.detail)
                                        .font(.subheadline)
                                        .foregroundStyle(.secondary)
                                }
                            }
                        }
                    }
                } footer: {
                    Text("Tried top to bottom. Reorder in Settings → Lyrics → Lyrics Sources.")
                }
                if usesAuthenticatedRoutes {
                    Section {
                        SettingsField("API Key", text: $paxSenixKey, prompt: String(localized: "Required"), kind: .secret)
                    } header: {
                        Text("PaxSeniX Key")
                    } footer: {
                        Text("Get a key at paxsenix.org.")
                    }
                }
                if usesSpicyLyrics {
                    Section {
                        SettingsField("API Key", text: $spicyLyricsKey, prompt: String(localized: "Required"), kind: .secret)
                        if !spicyLyricsKey.isEmpty {
                            Button("Remove Key", role: .destructive) {
                                spicyLyricsKey = ""
                                AppSettings.shared.setSpicyLyricsApiKey(value: "")
                            }
                        }
                    } header: {
                        Text("SpicyLyrics Key")
                    } footer: {
                        Text("Get a server key at developers.spicylyrics.org.")
                    }
                }
                Section {
                    Toggle("Prefer Word-by-Word", isOn: $syllableSync)
                    Button("Reset to Default") {
                        AppSettings.shared.resetLyricsSourceSettings()
                        order = LyricsSourceNames.defaultEnabled
                        selection = LyricsSourceNames.defaultEnabled
                        syllableSync = false
                    }
                } footer: {
                    Text("When on, a merely line-synced answer waits for a word-synced one further down the list.")
                }
            }
            .navigationTitle("Lyrics Sources")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                if let onSearchAgain {
                    ToolbarItem(placement: .cancellationAction) {
                        Button("Search Again", systemImage: "arrow.clockwise") {
                            dismiss()
                            onSearchAgain()
                        }
                        .labelStyle(.iconOnly)
                        .help("Search again for this track")
                    }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                }
            }
            .onChange(of: selection) { _, value in AppSettings.shared.setLyricsSources(value: value) }
            .onChange(of: order) { _, value in AppSettings.shared.setLyricsSourceOrder(value: value) }
            .onChange(of: syllableSync) { _, value in AppSettings.shared.setPrioritizeSyllableSync(value: value) }
            .onChange(of: paxSenixKey) { _, value in AppSettings.shared.setPaxSenixApiKey(value: value) }
            .onChange(of: spicyLyricsKey) { _, value in AppSettings.shared.setSpicyLyricsApiKey(value: value) }
        }
        #if os(macOS)
        .frame(minWidth: 440, minHeight: 480)
        #endif
    }

    private var orderedIds: [String] {
        let saved = order.split(separator: ",").map(String.init)
        let known = LyricsSourceOption.all.map(\.name)
        let fromSaved = saved.filter { known.contains($0) }
        return fromSaved + known.filter { !fromSaved.contains($0) }
    }

    private var usesAuthenticatedRoutes: Bool {
        let enabled = Set(selection.split(separator: ",").map(String.init))
        return enabled.contains("PAXSENIX_SPOTIFY") || enabled.contains("PAXSENIX_MUSIXMATCH")
    }

    private var usesSpicyLyrics: Bool {
        let enabled = Set(selection.split(separator: ",").map(String.init))
        return enabled.contains("SPICY_LYRICS")
    }

    private func enabledBinding(_ id: String) -> Binding<Bool> {
        Binding(
            get: { Set(selection.split(separator: ",").map(String.init)).contains(id) },
            set: { on in
                let ids = orderedIds
                var enabled = Set(selection.split(separator: ",").map(String.init))
                if on {
                    enabled.insert(id)
                } else if enabled.count > 1 {
                    enabled.remove(id)
                }
                selection = ids.filter { enabled.contains($0) }.joined(separator: ",")
            }
        )
    }
}
