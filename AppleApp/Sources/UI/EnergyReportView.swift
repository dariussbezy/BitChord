import SwiftUI

/// What BitChord has been spending the battery on over the last hour.
struct EnergyReportView: View {
    @Environment(PlaybackController.self) private var controller
    @AppStorage("lyrics_blur") private var lyricsBlur = true
    @AppStorage("lyric_word_timing") private var wordTiming = false
    private var meter: EnergyMeter { .shared }

    var body: some View {
        Form {
            Section {
                LabeledContent("Temperature", value: EnergyMeter.name(ProcessInfo.processInfo.thermalState))
                LabeledContent("Processor", value: percent(meter.load()))
                if let gpu = meter.gpuLoad { LabeledContent("Graphics", value: percent(gpu)) }
                if let watts = meter.watts {
                    LabeledContent("Processor Power", value: "\(watts.formatted(.number.precision(.fractionLength(2)))) W")
                }
                #if os(iOS)
                LabeledContent("Battery Drain", value: drain)
                #endif
            } header: {
                Text("Last Hour")
            } footer: {
                Text("Processor is a share of one core, so it can pass 100%. iOS does not tell apps their own share of the battery: the drain shown is the whole phone's, screen included.")
            }

            Section {
                ForEach(EnergyMeter.Worker.allCases.sorted { meter.load(of: $0) > meter.load(of: $1) }) { worker in
                    bar(worker.title, meter.load(of: worker))
                }
            } header: {
                Text("What Is Working")
            } footer: {
                Text("Song analysis and image loading mostly show as background work. Speech recognition, used to time lyrics word by word, runs in the system and is not counted.")
            }

            Section("Where It Goes") {
                ForEach(EnergyMeter.Place.allCases) { place in
                    LabeledContent(place.title, value: percent(meter.load { $0.place == place }))
                }
                LabeledContent("While Analyzing Songs", value: percent(meter.load { $0.analyzing }))
                LabeledContent("Not Analyzing", value: percent(meter.load { !$0.analyzing }))
            }

            Section {
                Toggle("Automix", isOn: Binding(
                    get: { controller.automixEnabled },
                    set: { if $0 != controller.automixEnabled { controller.toggleAutomix() } }
                ))
                #if !arch(x86_64)
                NavigationLink {
                    WordTimingView(isOn: $wordTiming, changed: controller.lyricsTimingChanged)
                } label: {
                    LabeledContent("Word Timing", value: WordTimingView.summary(isOn: wordTiming))
                }
                #endif
                Toggle("Blur Other Lines", isOn: $lyricsBlur)
            } header: {
                Text("Usual Suspects")
            } footer: {
                Text("Automix listens to every song ahead of time to find its beat. Turn one off, clear the figures, and compare after a few minutes of listening.")
            }

            Section {
                ShareLink("Share Report", item: meter.report)
                Button("Clear Figures") { withAnimation { meter.clear() } }
            }
        }
        .formStyle(.grouped)
        .navigationTitle("Energy Use")
    }

    private var drain: String {
        guard let drain = meter.drainPerHour else {
            return meter.battery.isEmpty ? String(localized: "Charging") : String(localized: "Measuring…")
        }
        return String(localized: "\(Int(drain.rounded()))% an hour")
    }

    private func percent(_ value: Double?) -> String {
        value.map { $0.formatted(.percent.precision(.fractionLength(0))) } ?? "–"
    }

    private func bar(_ title: String, _ value: Double) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            LabeledContent(title, value: percent(value))
            ProgressView(value: min(max(value, 0), 1))
                .tint(value > 0.5 ? .red : value > 0.2 ? .orange : Color.accentColor)
                .animation(.smooth, value: value)
                .accessibilityHidden(true)
        }
    }
}
