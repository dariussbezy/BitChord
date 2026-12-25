import SwiftUI

/// The mix being tried out: which two songs, how far in, and where they overlap.
struct MixPreviewBar: View {
    var previewer: MixPreviewer

    var body: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 6) {
                Text(verbatim: "\(previewer.outgoing) → \(previewer.incoming)")
                    .font(.callout.weight(.semibold))
                    .foregroundStyle(.white)
                    .lineLimit(1)
                if previewer.stage == .playing {
                    track
                } else {
                    Text(caption)
                        .font(.caption)
                        .foregroundStyle(.white.opacity(0.65))
                        .lineLimit(1)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if previewer.stage == .loading || previewer.stage == .mixing {
                ProgressView().controlSize(.small).tint(.white)
            }
            BarCloseButton(label: String(localized: "Stop Preview")) { previewer.stop() }
        }
        .padding(.leading, 16)
        .padding(.trailing, 8)
        .padding(.vertical, 10)
        .artworkGlass(in: RoundedRectangle(cornerRadius: 22, style: .continuous))
        .animation(.smooth(duration: 0.3), value: previewer.stage)
        .transition(.move(edge: .bottom).combined(with: .opacity))
    }

    private var caption: LocalizedStringKey {
        switch previewer.stage {
        case .mixing: "Making the mix…"
        case .failed: "Couldn't preview this mix"
        default: "Loading both songs…"
        }
    }

    private var track: some View {
        GeometryReader { box in
            let width = box.size.width
            ZStack(alignment: .leading) {
                Capsule().fill(.white.opacity(0.18))
                // Where both songs are heard.
                Capsule()
                    .fill(Color.accentColor.opacity(0.55))
                    .frame(width: max(4, width * (previewer.blendEnd - previewer.blendStart)))
                    .offset(x: width * previewer.blendStart)
                Capsule()
                    .fill(.white)
                    .frame(width: 3, height: 11)
                    .offset(x: max(0, width - 3) * previewer.progress)
                    .animation(.linear(duration: 0.1), value: previewer.progress)
            }
        }
        .frame(height: 5)
        .accessibilityElement()
        .accessibilityLabel("Mix preview")
        .accessibilityValue(previewer.progress.formatted(.percent.precision(.fractionLength(0))))
    }
}

/// How far the measuring of a list has come.
struct TempoSortBar: View {
    var progress: TempoSorter.Progress

    var body: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 6) {
                Text("Listening for tempo and key…")
                    .font(.callout.weight(.semibold))
                    .lineLimit(1)
                ProgressView(value: Double(progress.done), total: Double(max(progress.total, 1)))
                    .tint(Color.accentColor)
            }
            Text(verbatim: "\(progress.done)/\(progress.total)")
                .font(.caption.weight(.medium).monospacedDigit())
                .opacity(0.65)
            BarCloseButton(label: String(localized: "Cancel")) { TempoSorter.shared.cancel() }
        }
        .foregroundStyle(.white)
        .padding(.leading, 16)
        .padding(.trailing, 8)
        .padding(.vertical, 10)
        .artworkGlass(in: RoundedRectangle(cornerRadius: 22, style: .continuous))
        .animation(.smooth(duration: 0.3), value: progress)
        .transition(.move(edge: .bottom).combined(with: .opacity))
    }
}

/// Says which line is on repeat, and lets it go.
struct LyricLoopPill: View {
    let stop: () -> Void

    var body: some View {
        Button(action: stop) {
            HStack(spacing: 8) {
                Image(systemName: "repeat.1")
                Text("Repeating Line")
                Image(systemName: "xmark")
                    .font(.caption.weight(.bold))
                    .foregroundStyle(.white.opacity(0.6))
            }
            .font(.subheadline.weight(.semibold))
            .foregroundStyle(.white)
            .padding(.horizontal, 16)
            .frame(minHeight: 38)
            .artworkGlass(in: Capsule(), interactive: true)
            .contentShape(.capsule)
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Stop Repeating")
        .transition(.move(edge: .bottom).combined(with: .opacity))
    }
}

private struct BarCloseButton: View {
    let label: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: "xmark")
                .font(.footnote.weight(.bold))
                .foregroundStyle(.white.opacity(0.75))
                .frame(width: 34, height: 34)
                .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }
}
