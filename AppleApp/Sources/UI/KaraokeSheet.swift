import SwiftUI
import BitChordShared

/// Karaoke as a small mixing desk: the song taken apart into voice, drums, bass
/// and the rest, a fader each, with the mixes people want a tap away. Where the
/// device cannot take a song apart, Sing turns the voice down instead.
///
/// When the current output route bypasses BitChord's DSP entirely (bit-perfect
/// exclusive output or Apple's Dolby renderer), neither changes what is heard,
/// and the sheet says so.
struct KaraokeSheet: View {
    @Environment(PlaybackController.self) private var controller
    @Environment(\.dismiss) private var dismiss
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var store: AutomixModelStore { .shared }
    private var bypassReason: String? { controller.settingsAudioReadout.processingBypass }
    private var on: Bool { controller.karaokeEnabled }

    /// The model's download and state; once Karaoke has it there is nothing to
    /// do about it, and before there is anything there is only the switch.
    private var showsModel: Bool {
        switch store.status(of: .stems) {
        case .installed: !on
        case .notInstalled: on
        default: true
        }
    }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Toggle(isOn: Binding(get: { on }, set: { controller.setKaraokeEnabled($0) })) {
                        SettingsLabel("Karaoke", detail: LocalizedStringKey(status))
                    }
                    .disabled(!KaraokeDevice.shared.mayRun || bypassReason != nil)
                } footer: {
                    if let note = bypassReason ?? controller.karaokeExplanation {
                        Text(note)
                    } else {
                        Text("Automix waits while Karaoke is on.")
                    }
                }

                if on {
                    Section {
                        faders
                            .listRowInsets(EdgeInsets(top: 18, leading: 12, bottom: 14, trailing: 12))
                    }
                    Section { mixes.listRowInsets(EdgeInsets(top: 10, leading: 0, bottom: 10, trailing: 0)) }
                } else {
                    sing
                }

                if showsModel {
                    Section(store.spec(.stems).displayName) { ModelDownloadRows(download: ModelDownload(ids: [.stems])) }
                }
            }
            .formStyle(.grouped)
            .animation(reduceMotion ? .easeOut(duration: 0.15) : .smooth(duration: 0.35), value: on)
            .navigationTitle("Karaoke")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } }
            }
        }
        #if os(iOS)
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        #else
        .frame(minWidth: 420, minHeight: 460)
        #endif
    }

    private var status: String {
        guard on else { return String(localized: "Takes the song apart as it plays") }
        return switch controller.karaokeStatus {
        case .off: String(localized: "Off")
        case .preparing: String(localized: "Preparing…")
        case .singing: String(localized: "On")
        case .notOnThisOutput: String(localized: "Not on this output")
        case .failed: String(localized: "Failed on this track")
        }
    }

    // MARK: - The desk

    private var faders: some View {
        HStack(spacing: 0) {
            ForEach(KaraokeStem.allCases) { stem in
                StemFader(
                    title: stem.label, symbol: stem.symbol,
                    level: Binding(
                        get: { Double(controller.karaokeLevel(stem: stem)) },
                        set: { controller.updateKaraokeLevel(stem: stem, value: Float($0)) }
                    )
                )
                .frame(maxWidth: .infinity)
            }
        }
        .disabled(bypassReason != nil)
    }

    private var mixes: some View {
        ScrollView(.horizontal) {
            HStack(spacing: 8) {
                ForEach(KaraokeMix.allCases) { mix in
                    let chosen = mix.levels.allSatisfy { abs(controller.karaokeLevel(stem: $0.key) - $0.value) < 0.02 }
                    Button {
                        Haptics.play(.select)
                        withAnimation(reduceMotion ? .easeOut(duration: 0.15) : .spring(response: 0.4, dampingFraction: 0.8)) {
                            for (stem, level) in mix.levels { controller.updateKaraokeLevel(stem: stem, value: level) }
                        }
                    } label: {
                        Text(mix.title)
                            .font(.subheadline.weight(.semibold))
                            .padding(.horizontal, 14)
                            .frame(height: 34)
                            .foregroundStyle(chosen ? AnyShapeStyle(.white) : AnyShapeStyle(.primary))
                            .background(chosen ? AnyShapeStyle(Color.accentColor) : AnyShapeStyle(.quaternary), in: Capsule())
                            .contentShape(Capsule())
                    }
                    .buttonStyle(.card)
                    .accessibilityAddTraits(chosen ? .isSelected : [])
                }
            }
            .padding(.horizontal, 14)
        }
        .scrollIndicators(.hidden)
        .disabled(bypassReason != nil)
    }

    // MARK: - Sing

    private var sing: some View {
        Section {
            SettingsSlider(
                title: "Turn the Voice Down",
                valueText: controller.singLevel < 0.001 ? String(localized: "Off") : "\(Int((controller.singLevel * 100).rounded()))%",
                value: Binding(get: { Double(controller.singLevel) }, set: { level in
                    PlatformSettings.shared.putFloat(key: "sing_level", value: Float(level))
                    controller.updateSingLevel(Float(level))
                }),
                range: 0...1, step: 0.05
            )
            .disabled(bypassReason != nil)
        } header: {
            Text("Sing")
        } footer: {
            Text("Lighter on the phone: lowers what is in the middle of the mix, which is mostly the voice.")
        }
    }
}

/// Levels worth having without moving four faders.
private enum KaraokeMix: CaseIterable, Identifiable {
    case singAlong, instrumental, voice, drumless, everything

    var id: Self { self }
    var title: String {
        switch self {
        case .singAlong: String(localized: "Sing Along")
        case .instrumental: String(localized: "Instrumental")
        case .voice: String(localized: "Voice Only")
        case .drumless: String(localized: "No Drums")
        case .everything: String(localized: "Everything")
        }
    }

    var levels: [KaraokeStem: Float] {
        switch self {
        case .singAlong: [.vocals: 0.2, .drums: 1, .bass: 1, .other: 1]
        case .instrumental: [.vocals: 0, .drums: 1, .bass: 1, .other: 1]
        case .voice: [.vocals: 1, .drums: 0, .bass: 0, .other: 0]
        case .drumless: [.vocals: 1, .drums: 0, .bass: 1, .other: 1]
        case .everything: [.vocals: 1, .drums: 1, .bass: 1, .other: 1]
        }
    }
}

extension KaraokeStem {
    var symbol: String {
        switch self {
        case .vocals: "music.mic"
        case .drums: "metronome.fill"
        case .bass: "guitars.fill"
        case .other: "pianokeys"
        }
    }
}

/// An upright fader, like the volume in Control Center: it moves by as much as
/// the finger does, and a tap on its symbol mutes it and brings it back.
private struct StemFader: View {
    let title: String
    let symbol: String
    @Binding var level: Double
    /// The level when the finger landed, while there is a finger.
    @State private var start: Double?
    /// What a muted stem goes back to.
    @State private var before: Double?
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.isEnabled) private var enabled

    private let height: CGFloat = 150, width: CGFloat = 58

    var body: some View {
        VStack(spacing: 10) {
            ZStack(alignment: .bottom) {
                Rectangle().fill(.quaternary)
                Rectangle()
                    .fill(Color.accentColor.opacity(start == nil ? 0.85 : 1))
                    .frame(height: height * level)
                Image(systemName: level < 0.005 ? "speaker.slash.fill" : symbol)
                    .contentTransition(.symbolEffect(.replace))
                    .scaledFont(size: 19, weight: .semibold)
                    .foregroundStyle(level > 0.17 ? AnyShapeStyle(.white) : AnyShapeStyle(.secondary))
                    .frame(width: width, height: 46)
            }
            .frame(width: width, height: height)
            .clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
            .contentShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
            .scaleEffect(start != nil && !reduceMotion ? 1.04 : 1)
            .animation(PlayerMotion.grab, value: start != nil)
            .highPriorityGesture(
                DragGesture(minimumDistance: 0)
                    .onChanged { drag in
                        let from = start ?? level
                        start = from
                        guard abs(drag.translation.height) > 3 || level != from else { return }
                        level = min(max(from - drag.translation.height / height, 0), 1)
                    }
                    .onEnded { drag in
                        start = nil
                        guard abs(drag.translation.height) <= 3, drag.location.y > height - 46 else { return }
                        mute()
                    }
            )
            VStack(spacing: 1) {
                Text(title).font(.footnote.weight(.semibold)).lineLimit(1).minimumScaleFactor(0.7)
                Text("\(Int((level * 100).rounded()))%")
                    .font(.caption2.monospacedDigit())
                    .foregroundStyle(.secondary)
            }
        }
        .opacity(enabled ? 1 : 0.4)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(title)
        .accessibilityValue("\(Int((level * 100).rounded())) percent")
        .accessibilityAdjustableAction { direction in
            level = min(max(level + (direction == .increment ? 0.1 : -0.1), 0), 1)
        }
        .accessibilityAction(named: Text("Mute")) { mute() }
    }

    private func mute() {
        Haptics.play(.tap)
        withAnimation(reduceMotion ? nil : .spring(response: 0.36, dampingFraction: 0.8)) {
            if level > 0.005 {
                before = level
                level = 0
            } else {
                level = before ?? 1
            }
        }
    }
}
