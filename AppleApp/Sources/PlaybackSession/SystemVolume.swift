#if os(iOS)
import AVFAudio
import MediaPlayer
import SwiftUI
import UIKit

/// The phone's own volume, read and written.
///
/// BitChord used to keep a volume of its own under the phone's, so its slider
/// and the side buttons never agreed. Now there is one: the slider shows and
/// moves the volume the buttons do, as Apple Music's does, and the engine plays
/// at full.
///
/// iOS gives apps the level to read ([AVAudioSession.outputVolume]) and only
/// `MPVolumeView` to change it, so a change goes through that view's slider.
@MainActor
final class SystemVolume {
    static let shared = SystemVolume()

    /// Told whenever the level moves for a reason other than [set].
    var onChange: ((Double) -> Void)?

    private var observation: NSKeyValueObservation?
    private var foreground: NSObjectProtocol?
    /// The volume views on screen, the latest last.
    private var views: [Weak] = []
    /// For changes made while no volume row is on screen.
    private var spare: MPVolumeView?
    private var lastSet = Date.distantPast
    private var settling: Task<Void, Never>?

    /// How long the system goes on reporting levels a drag has already passed.
    private static let echo = 0.4

    private struct Weak { weak var view: MPVolumeView? }

    private init() {}

    func start(onChange: @escaping (Double) -> Void) {
        self.onChange = onChange
        guard observation == nil else { return refresh() }
        observation = AVAudioSession.sharedInstance().observe(\.outputVolume, options: [.new]) { [weak self] _, _ in
            // Mid-drag these are levels the finger has left behind: [refresh]
            // lets them pass, and [set] reads the final one itself.
            Task { @MainActor in self?.refresh() }
        }
        // The level is only reported while the session is active, so one changed
        // from another app is read on the way back.
        foreground = NotificationCenter.default.addObserver(
            forName: UIApplication.didBecomeActiveNotification, object: nil, queue: .main
        ) { [weak self] _ in
            Task { @MainActor in self?.refresh() }
        }
        refresh()
    }

    /// Reads the level the phone is at now.
    func refresh() {
        guard Date().timeIntervalSince(lastSet) >= Self.echo else { return }
        onChange?(Double(AVAudioSession.sharedInstance().outputVolume))
    }

    func set(_ level: Double) {
        lastSet = Date()
        let ready = apply(level)
        // Whatever the phone settled on is what the slider ends up showing.
        settling?.cancel()
        settling = Task { [weak self] in
            if !ready {
                // A volume view has no slider to move until it has been laid out.
                try? await Task.sleep(for: .milliseconds(80))
                guard !Task.isCancelled else { return }
                _ = self?.apply(level)
            }
            try? await Task.sleep(for: .seconds(Self.echo + 0.1))
            guard !Task.isCancelled else { return }
            self?.refresh()
        }
    }

    /// False while there is no slider to move yet.
    private func apply(_ level: Double) -> Bool {
        let fresh = spare?.window == nil && !views.contains { $0.view?.window != nil }
        guard let slider = slider() else { return false }
        slider.setValue(Float(min(max(level, 0), 1)), animated: false)
        slider.sendActions(for: .valueChanged)
        return !fresh
    }

    private func slider() -> UISlider? {
        views.removeAll { $0.view == nil }
        let shown = views.last { $0.view?.window != nil }?.view
        return (shown ?? spareView())?.subviews.lazy.compactMap { $0 as? UISlider }.first
    }

    /// A volume view only works inside a window.
    private func spareView() -> MPVolumeView? {
        if let spare, spare.window != nil { return spare }
        let window = UIApplication.shared.connectedScenes
            .compactMap { ($0 as? UIWindowScene)?.keyWindow }.first
        guard let window else { return nil }
        let view = Self.makeView()
        // Hidden, so the system still draws its own volume bar.
        view.isHidden = true
        window.addSubview(view)
        spare = view
        return view
    }

    fileprivate static func makeView() -> MPVolumeView {
        let view = MPVolumeView(frame: CGRect(x: -2000, y: -2000, width: 100, height: 40))
        view.isUserInteractionEnabled = false
        view.accessibilityElementsHidden = true
        return view
    }

    fileprivate func shown(_ view: MPVolumeView) {
        views.append(Weak(view: view))
        refresh()
    }
}

/// Goes behind a volume slider: while it is on screen the side buttons move
/// that slider and the system leaves its own volume bar out.
struct SystemVolumeHost: UIViewRepresentable {
    func makeUIView(context: Context) -> UIView {
        let holder = UIView()
        holder.isUserInteractionEnabled = false
        let view = SystemVolume.makeView()
        holder.addSubview(view)
        SystemVolume.shared.shown(view)
        return holder
    }

    func updateUIView(_ view: UIView, context: Context) {}
}
#endif

import SwiftUI

extension View {
    /// Ties a volume slider to the phone's own volume. Nothing on the Mac,
    /// where BitChord keeps its own level under the system's.
    @ViewBuilder
    func followsSystemVolume() -> some View {
        #if os(iOS)
        background { SystemVolumeHost().frame(width: 1, height: 1).accessibilityHidden(true) }
        #else
        self
        #endif
    }
}
