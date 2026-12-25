import SwiftUI

/// Whether the device is hot enough that decoration should stop adding to it.
///
/// Playback, artwork and the words are never touched. What goes, until the
/// device has cooled, is what is only there to look good and costs the GPU for
/// every frame: the looping artwork video and the blur on the lines not sung.
@MainActor
@Observable
final class ThermalRelief {
    static let shared = ThermalRelief()

    private(set) var hot: Bool

    private init() {
        hot = Self.isHot
        // Lives as long as the app, so the observer is never removed.
        _ = NotificationCenter.default.addObserver(
            forName: ProcessInfo.thermalStateDidChangeNotification, object: nil, queue: .main
        ) { _ in
            Task { @MainActor in ThermalRelief.shared.update() }
        }
    }

    private func update() {
        let now = Self.isHot
        if now != hot { hot = now }
    }

    private static var isHot: Bool {
        ProcessInfo.processInfo.thermalState.rawValue >= ProcessInfo.ThermalState.serious.rawValue
    }
}
