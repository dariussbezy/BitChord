import SwiftUI
import BitChordShared

/// What can be opened over the player.
enum PlayerSheet: String, Identifiable {
    case karaoke, language, party, output, playOn, pipeline

    var id: String { rawValue }
}

// What each feature of the player looks like and does, said once for the
// player's own buttons and for the three-dot menu.
extension NowPlayingView {
    private var look: PlayerLook { .shared }

    /// The buttons between Lyrics and Up Next on the pane that is open.
    var paneTools: [PlayerTool] {
        if pane == .queue { return look.on(.queueModes) ? queueModeTools : [] }
        return PlayerFeature.allCases.filter { feature in
            guard look.place(feature) == .player else { return false }
            switch feature {
            // These have places of their own on the player.
            case .quality, .playingFrom, .bestPart: return false
            // About the words, so only beside them.
            case .lyricsSource, .lyricsOffset, .shareLyrics: return pane == .lyrics
            // About the song, and one row has room for only so many.
            case .musicVideo, .mixWithOthers, .audioPipeline, .speedPitch, .addToPlaylist, .radio, .songInfo: return pane != .lyrics
            default: return true
            }
        }.compactMap(tool)
    }

    func tool(_ feature: PlayerFeature) -> PlayerTool? {
        guard let entry = controller.current else { return nil }
        let hasLyrics = !controller.lyrics.isEmpty
        switch feature {
        case .karaoke:
            return PlayerTool(.karaoke, on: controller.karaokeEnabled || controller.singLevel > 0.001,
                              busy: controller.karaokeEnabled && controller.karaokeStatus == .preparing,
                              act: { sheet = .karaoke })
        case .translate: return versionTool(.translate, hasLyrics: hasLyrics)
        case .romanize: return versionTool(.romanize, hasLyrics: hasLyrics)
        case .musicVideo:
            return PlayerTool(.musicVideo, symbol: videoRequested ? "play.rectangle.fill" : "play.rectangle", on: videoRequested,
                              busy: videoRequested && VideoPlayback.shared.isLoading, act: toggleVideo)
        case .listenTogether:
            return PlayerTool(.listenTogether, symbol: party.inParty ? "person.2.fill" : "person.2", on: party.inParty,
                              act: { sheet = .party })
        case .audioOutput:
            return PlayerTool(.audioOutput, symbol: AudioRouteState.shared.routeSymbol, label: outputName ?? feature.title,
                              extra: earbudChoices, act: { sheet = .output })
        case .playOn:
            return PlayerTool(.playOn, on: CastManager.shared.isCasting, act: { sheet = .playOn })
        case .airPlay:
            return PlayerTool(id: feature.rawValue, icon: .airPlay, label: feature.title)
        case .mixWithOthers:
            #if os(iOS)
            return PlayerTool(.mixWithOthers, on: controller.mixWithOtherAudio) {
                let on = !controller.mixWithOtherAudio
                controller.setMixWithOtherAudio(on)
                if on { toast.show(String(localized: "Other apps stay audible. The Lock Screen shows no player meanwhile.")) }
            }
            #else
            return nil
            #endif
        case .quality:
            guard let badge = controller.qualityBadge else { return nil }
            return PlayerTool(.quality, symbol: badge.symbol, label: badge.title, act: { sheet = .pipeline })
        case .playingFrom:
            return controller.originCaption.map { PlayerTool(.playingFrom, label: $0, enabled: false) }
        case .audioPipeline: return PlayerTool(.audioPipeline, act: { sheet = .pipeline })
        case .automix:
            return PlayerTool(id: feature.rawValue, icon: .automix, label: feature.title, on: controller.automixEnabled) {
                controller.toggleAutomix()
            }
        case .automixOverview:
            return controller.automixEnabled ? PlayerTool(.automixOverview, act: { mixViewOpen = true }) : nil
        case .speedPitch: return PlayerTool(.speedPitch, act: { showSpeedPitch = true })
        case .lyricsSource:
            let source = controller.lyricsSourceLabel.flatMap { $0.isEmpty ? nil : $0 }
            return PlayerTool(.lyricsSource, label: source.map { String(localized: "Lyrics by \($0)") } ?? feature.title,
                              act: { showLyricsSources = true })
        case .lyricsOffset:
            return PlayerTool(.lyricsOffset, enabled: hasLyrics, act: { showLyricsOffset = true })
        case .floatingLyrics: return floatingTool(hasLyrics: hasLyrics)
        case .islandLyrics: return islandTool(hasLyrics: hasLyrics)
        case .shareLyrics:
            return PlayerTool(.shareLyrics, enabled: hasLyrics) {
                pane = .lyrics
                sharePicking = true
            }
        case .sleepTimer:
            let left = controller.sleepTimerStatus
            return PlayerTool(.sleepTimer, label: left.map { String(localized: "Sleep timer · \($0)") } ?? feature.title,
                              on: left == nil ? nil : true, choices: AnyView(SleepTimerChoices().environment(controller)))
        case .bestPart:
            return controller.bestPartMs == nil ? nil : PlayerTool(.bestPart, act: { controller.skipToBestPart() })
        case .radio: return PlayerTool(.radio, act: { controller.playRadio(entry) })
        case .addToPlaylist:
            guard auth.signedIn, let id = entry.videoId else { return nil }
            return PlayerTool(.addToPlaylist) { appModel.playlistPicker = PlaylistPickerRequest(videoId: id, title: entry.title) }
        case .songInfo:
            return SongInfoLoader.supports(entry) ? PlayerTool(.songInfo, act: { SongInfoPresenter.shared.show(entry) }) : nil
        case .trackLog: return PlayerTool(.trackLog, act: { toast.showTrackLog(entry) })
        case .rating, .changeQuality, .playNext, .addToQueue, .download, .removeFromCache, .openAlbum, .openArtist:
            // Rows of the menu alone, which knows their many answers.
            return nil
        }
    }

    /// Shuffle, repeat, AutoPlay and Automix, for the open queue.
    private var queueModeTools: [PlayerTool] {
        [
            PlayerTool(id: "shuffle", icon: .symbol("shuffle"), label: String(localized: "Shuffle"), on: controller.shuffleEnabled) {
                controller.toggleShuffle()
            },
            PlayerTool(id: "repeat", icon: .symbol(controller.repeatMode == .one ? "repeat.1" : "repeat"), label: repeatLabel,
                       on: controller.repeatMode != .off) { controller.cycleRepeat() },
            PlayerTool(id: "autoplay", icon: .symbol("infinity"), label: String(localized: "AutoPlay"), on: controller.autoplayEnabled) {
                controller.toggleAutoplay()
            },
            PlayerTool(id: "automix", icon: .automix, label: String(localized: "Automix"), on: controller.automixEnabled) {
                controller.toggleAutomix()
            },
        ]
    }

    private var repeatLabel: String {
        switch controller.repeatMode {
        case .one: String(localized: "Repeat one")
        case .all: String(localized: "Repeat all")
        case .off: String(localized: "Repeat off")
        }
    }

    // MARK: - The ones with more to them

    private func versionTool(_ mode: LyricsTranslator.Mode, hasLyrics: Bool) -> PlayerTool {
        let translator = controller.lyricsTranslator
        var working = false, spent = false
        switch translator.version(mode) {
        case .working: working = true
        case .same: spent = true
        case .idle, .ready, .failed: break
        }
        let feature: PlayerFeature = mode == .translate ? .translate : .romanize
        return PlayerTool(
            feature, on: translator.shown == mode, busy: working, enabled: hasLyrics && !spent,
            extra: mode == .translate
                ? AnyView(Button("Choose Language…", systemImage: "character.bubble") { sheet = .language }) : nil
        ) {
            // The words are on the lyrics page, so that is where it leads.
            if translator.shown != mode, pane != .lyrics { pane = .lyrics }
            translator.toggle(mode, trackId: controller.current?.id ?? "", lines: controller.lyrics)
        }
    }

    private func toggleVideo() {
        let on = !videoRequested
        if !on, !showMusicVideos {
            VideoPlayback.shared.requestAutoVideo(for: nil)
        } else {
            showMusicVideos = on
        }
        if on { pane = .main }
    }

    private func floatingTool(hasLyrics: Bool) -> PlayerTool? {
        #if os(iOS)
        guard LyricsWindow.supported else { return nil }
        let window = LyricsWindow.shared
        return PlayerTool(.floatingLyrics, on: window.on, enabled: window.on || hasLyrics) {
            window.toggle(controller)
            if window.on { toast.show(String(localized: "The lyrics float over other apps when you leave BitChord")) }
        }
        #else
        return nil
        #endif
    }

    private func islandTool(hasLyrics: Bool) -> PlayerTool? {
        #if os(iOS)
        let on = LyricActivityController.shared.on || LyricProgressTask.shared.on
        return PlayerTool(.islandLyrics, on: on ? true : nil, enabled: on || hasLyrics, choices: AnyView(
            IslandLyricsPicker().environment(controller).environment(toast)
        ))
        #else
        return nil
        #endif
    }

    private var earbudChoices: AnyView? {
        guard AudioRouteState.shared.earbuds != nil else { return nil }
        @Bindable var route = AudioRouteState.shared
        return AnyView(
            Picker("Earbud Icon", selection: $route.earbudSide) {
                Text("Automatic").tag(EarbudIcon.Side.automatic)
                Text("Left only").tag(EarbudIcon.Side.left)
                Text("Right only").tag(EarbudIcon.Side.right)
                Text("Both").tag(EarbudIcon.Side.both)
            }
            .pickerStyle(.inline)
        )
    }

    /// What the music plays on, once it plays.
    var outputName: String? {
        let name = AudioRouteState.shared.displayName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard controller.outputDevice.started, !name.isEmpty, !name.lowercased().contains("default output") else { return nil }
        return name
    }
}

/// The sheets the player's features open.
struct PlayerSheetContent: View {
    let sheet: PlayerSheet
    @Environment(PlaybackController.self) private var controller
    @Environment(\.dismiss) private var dismiss
    #if os(iOS)
    /// So that a page pushed inside the output sheet can make it taller.
    @State private var detent = PresentationDetent.medium
    #endif

    var body: some View {
        switch sheet {
        case .karaoke: KaraokeSheet()
        case .language:
            LyricsLanguageSheet(translator: controller.lyricsTranslator) {
                controller.lyricsTranslator.languageChanged(trackId: controller.current?.id ?? "", lines: controller.lyrics)
            }
        case .party: NavigationStack { ListenTogetherView() }
        case .output:
            #if os(iOS)
            OutputDeviceSheet(selectedDetent: $detent)
                .presentationDetents([.medium, .large], selection: $detent)
                .presentationDragIndicator(.visible)
            #else
            OutputDeviceSheet()
            #endif
        case .playOn: OutputPickerSheet()
        case .pipeline:
            NavigationStack {
                AudioPipelineSheet()
                    .toolbar {
                        ToolbarItem(placement: .cancellationAction) {
                            Button("Close", systemImage: "xmark") { dismiss() }
                        }
                    }
            }
        }
    }
}

extension PlaybackController {
    /// What is playing, measured, and how the search for a better copy goes.
    var qualityBadge: PlaybackQualityBadge? {
        guard let entry = current else { return nil }
        let stats = engineLoadedId == entry.id ? nerd : nil
        let codec = stats?.codec ?? ""
        return PlaybackQualityBadge.resolve(
            codec: codec, kbps: Int(stats?.kbps ?? 0), depth: Int(stats?.bitDepth ?? 0),
            rate: Int(stats?.sampleRate ?? 0), source: playbackSourceName,
            dsd: DsdTrackFormat.label(codec: codec, sourcePath: entry.source),
            lossless: QualityUpgrade.Format.isLosslessCodec(codec),
            searching: racingLossless && upgradeFor == entry.id,
            upgraded: justUpgradedId == entry.id
        )
    }

    /// Where the music comes from: the list it was started in, or the service.
    var originCaption: String? {
        guard let current else { return nil }
        if resolvedOrigin[current.id] == .substitute, let source = playbackSourceName {
            return String(localized: "Playing from \(source)")
        }
        if let context = playbackContext, !context.isEmpty { return String(localized: "Playing from \(context)") }
        if current.isLocal { return String(localized: "Playing from Local files") }
        if current.source.hasPrefix("yt:") { return String(localized: "Playing from \("YouTube")") }
        guard !current.source.isEmpty else { return nil }
        return String(localized: "Playing from \(current.source)")
    }
}
