import SwiftUI
import BitChordShared

// How the app, the player and the lyrics look.
extension SettingsView {
    func buildAppearanceRows(_ rows: inout SettingsRows) {
        rows.group("App Icon")
        rows.row("App Icon", "alternate icon", "home screen", "dock", "monochrome", "glass") {
            AppIconPicker()
        }

        rows.group()
        rows.row("Appearance", "theme", "dark mode", "light mode", "system") {
            SettingsPicker("Appearance", selection: $theme) {
                Text("System").tag("system")
                Text("Light").tag("light")
                Text("Dark").tag("dark")
            }
        }
        rows.row("Language", "app language", "locale", "english", "spanish", "french", "german", "portuguese",
                 "hindi", "japanese", "korean", "chinese") {
            SettingsPicker("Language", selection: $language) {
                Text("System").tag("")
                Divider()
                ForEach(["en", "es", "fr", "de", "pt", "hi", "ja", "ko", "zh-Hans"], id: \.self) { code in
                    Text(verbatim: Self.languageName(code)).tag(code)
                }
            }
        }
        #if os(macOS)
        rows.row("Show Player in Menu Bar", "status bar", "menu bar extra") {
            Toggle("Show Player in Menu Bar", isOn: $menuBarPlayer)
        }
        #endif

        rows.group("Effects")
        rows.row("Reduce Motion", "reduce animation", "gradient", "drift", "still") {
            SettingsToggle("Reduce Motion", detail: "Keeps the player background still", isOn: $reduceAnimation)
        }
        rows.row("Reduce Transparency", "reduce dynamic blur", "glass", "frosted", "contrast") {
            SettingsToggle("Reduce Transparency", detail: "Uses solid colors in place of glass", isOn: $reduceBlur)
        }
    }

    /// Each language in its own words, so it can be found by someone who
    /// cannot read the one the app is in.
    private static func languageName(_ code: String) -> String {
        let locale = Locale(identifier: code)
        return locale.localizedString(forIdentifier: code)?.capitalized(with: locale) ?? code
    }

    func buildNowPlayingRows(_ rows: inout SettingsRows) {
        rows.group("Artwork")
        rows.row("Full-Screen Cover Art", "full bleed", "sleeve", "edge") {
            Toggle("Full-Screen Cover Art", isOn: $fullBleed)
        }
        rows.row("Animated Cover Art", "canvas", "motion", "video", "loop") {
            Toggle("Animated Cover Art", isOn: $canvas.animation())
        }
        rows.row("Animate over Cellular", "canvas", "hotspot", "mobile data", when: canvas) {
            Toggle(MeteredNetwork.covers, isOn: $canvasCellular)
        }
        rows.row("Spotify Canvas", "sp_dc", "cookie", "motion art", when: canvas) {
            SettingsLink(
                "Spotify Canvas",
                value: spotifyCookie.isEmpty ? String(localized: "Not Set Up") : String(localized: "On")
            ) { SpotifyCanvasAuthView(cookie: $spotifyCookie) }
        }
        rows.row("Single-Color Background", "legacy mesh gradient", "backdrop", "wash") {
            SettingsToggle("Single-Color Background", detail: "Uses one color from the artwork", isOn: $legacyMesh)
        }

        rows.group("Show in Player")
        rows.row("Volume Slider", "hide volume bar") {
            Toggle("Volume Slider", isOn: inverted($hideVolume))
        }
        #if os(iOS)
        rows.row("Status Bar", "hide status bar", "immersive", "clock", "battery") {
            Toggle("Status Bar", isOn: inverted($hidePlayerStatusBar))
        }
        #endif

        rows.group()
        rows.row("Track Time", "total duration", "remaining", "elapsed", "timestamp") {
            SettingsPicker("Track Time", selection: $showTotalDuration) {
                Text("Time Remaining").tag(false)
                Text("Total Length").tag(true)
            }
        }
        rows.row("Keep Screen Awake", "idle", "timeout", "sleep", "display") {
            Toggle("Keep Screen Awake", isOn: $keepScreenOn)
        }

        rows.group("Artist Pages")
        rows.row("Artist Signatures", "autograph", "wikimedia", "logo") {
            Toggle("Artist Signatures", isOn: Binding(
                get: { artistSignatures },
                set: { value in
                    withAnimation { artistSignatures = value }
                    AppSettings.shared.setArtistSignaturesEnabled(value: value)
                }
            ))
        }
        rows.row("Signature Source", "wikimedia", "commons", "url", when: artistSignatures) {
            SettingsField("Source", text: Binding(
                get: { artistSignaturesWikimediaUrl },
                set: { value in
                    artistSignaturesWikimediaUrl = value
                    AppSettings.shared.setArtistSignaturesWikimediaUrl(value: value)
                }
            ), prompt: "commons.wikimedia.org", kind: .url)
        }
    }

    func buildLyricsRows(_ rows: inout SettingsRows) {
        rows.group()
        rows.row("Synced Lyrics", "karaoke", "time-synced") {
            SettingsToggle("Synced Lyrics", detail: "Lyrics follow the song as it plays", isOn: $syncedLyrics.animation())
        }
        rows.row("Prefer Word-by-Word", "word-synced", "syllable", "timing", when: syncedLyrics) {
            Toggle("Prefer Word-by-Word", isOn: $syllableSync)
        }
        rows.row("Blur Other Lines", "unfocused", "focus", when: syncedLyrics) {
            Toggle("Blur Other Lines", isOn: $lyricsBlur)
        }
        rows.row("Show Current Line in Player", "lyrics on player", "preview", "hide lyrics preview", when: syncedLyrics) {
            // Stored as two switches that must agree for the line to show.
            Toggle("Show Current Line in Player", isOn: Binding(
                get: { playerLyricLine && !hideLyricsPreview },
                set: { shown in
                    playerLyricLine = shown
                    if shown { hideLyricsPreview = false }
                }
            ))
        }
        #if os(iOS)
        rows.group("Dynamic Island", footer: "Lyrics show there and on the Lock Screen when you leave BitChord.")
        rows.row("Dynamic Island Lyrics", "live activity", "lyrics on lock screen", when: syncedLyrics) {
            SettingsPicker("Dynamic Island Lyrics", selection: Binding(
                get: { lyricsLiveActivity ? .animated : lyricsIslandProgress ? .progress : .off },
                set: { (style: IslandLyricsPicker.Style) in IslandLyricsPicker.use(style, controller: controller) }
            )) {
                ForEach(IslandLyricsPicker.Style.offered) { Text($0.title).tag($0) }
            }
        }
        rows.row("Hide the Music Player There", "dynamic island", "activity", "collapse", "minimize",
                 when: syncedLyrics && (lyricsLiveActivity || lyricsIslandProgress)) {
            SettingsToggle(
                "Hide the Music Player There",
                detail: "Leaves the island to the lyrics while you use other apps. Control Center and the headphone buttons have no player meanwhile, and other apps play over the song.",
                isOn: Binding(get: { lyricsIslandAlone }, set: { lyricsIslandAlone = $0; controller.audioPolicyChanged() })
            )
        }
        #endif

        rows.group()
        #if !arch(x86_64)
        rows.row("Word Timing", "word-by-word", "karaoke", "align", "download", "storage", when: syncedLyrics) {
            SettingsLink("Word Timing", value: WordTimingView.summary(isOn: lyricWordTiming)) {
                WordTimingView(isOn: $lyricWordTiming, changed: controller.lyricsTimingChanged)
            }
        }
        #endif
        rows.row("Lyrics Sources", "provider", "paxsenix", "api key", "lrc", "genius", "musixmatch") {
            SettingsLink("Lyrics Sources", value: LyricsSourceOption.summary(lyricsSources)) {
                LyricsSourcesView(selection: $lyricsSources, order: $lyricsSourceOrder, syllableSync: $syllableSync)
            }
        }
    }

    /// A "hide" preference shown as the thing it hides, so on means shown.
    private func inverted(_ hidden: Binding<Bool>) -> Binding<Bool> {
        Binding(get: { !hidden.wrappedValue }, set: { hidden.wrappedValue = !$0 })
    }
}

/// The cookie that lets Spotify's looping artwork be looked up.
struct SpotifyCanvasAuthView: View {
    @Binding var cookie: String

    var body: some View {
        Form {
            Section {
                SettingsField("sp_dc Cookie", text: $cookie, prompt: String(localized: "Paste"), kind: .secret)
                if !cookie.isEmpty {
                    Button("Remove Cookie", role: .destructive) { cookie = "" }
                }
            } footer: {
                Text("Sign in at open.spotify.com, then copy the cookie named sp_dc from your browser. BitChord uses it only to find looping artwork.")
            }
        }
        .formStyle(.grouped)
        .navigationTitle("Spotify Canvas")
    }
}
