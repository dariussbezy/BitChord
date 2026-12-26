import SwiftUI
#if os(iOS)
import UIKit
import UIKit.UIGestureRecognizerSubclass
#endif

/// How long the controls beside the lyrics have been left alone.
///
/// Nothing is drawn from it, so noting a touch costs nothing.
@MainActor
final class ControlsRest {
    /// How long they stay after the last touch.
    static let stay = 5.0

    private var last = Date()
    /// A finger is on the screen.
    var touching = false

    func touch() { last = Date() }

    var left: Double { Self.stay - Date().timeIntervalSince(last) }

    /// Used right now: a finger is down, or a menu that came from them is open.
    var held: Bool {
        #if os(iOS)
        touching || OpenMenu.isOpen
        #else
        false
        #endif
    }
}

#if os(iOS)
/// Notes every touch on the page, whatever it is for: a key, the bar of buttons
/// being scrolled, a menu.
struct TouchWatch: UIViewRepresentable {
    let rest: ControlsRest

    func makeUIView(context: Context) -> Probe {
        let view = Probe()
        view.isUserInteractionEnabled = false
        view.watcher.rest = rest
        return view
    }

    func updateUIView(_ view: Probe, context: Context) { view.watcher.rest = rest }

    static func dismantleUIView(_ view: Probe, coordinator: ()) { view.leave() }

    final class Probe: UIView {
        fileprivate let watcher = Watcher()
        private weak var watched: UIWindow?

        override func didMoveToWindow() {
            super.didMoveToWindow()
            leave()
            window?.addGestureRecognizer(watcher)
            watched = window
        }

        func leave() {
            watched?.removeGestureRecognizer(watcher)
            watched = nil
            watcher.rest?.touching = false
        }
    }

    /// Sees touches and takes none of them.
    fileprivate final class Watcher: UIGestureRecognizer, UIGestureRecognizerDelegate {
        weak var rest: ControlsRest?

        init() {
            super.init(target: nil, action: nil)
            cancelsTouchesInView = false
            delaysTouchesBegan = false
            delaysTouchesEnded = false
            delegate = self
        }

        private func note(down: Bool) {
            rest?.touching = down
            rest?.touch()
        }

        override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent) { note(down: true) }
        override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent) { rest?.touch() }
        override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent) { finish(event) }
        override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent) { finish(event) }

        /// Once the last finger is up.
        private func finish(_ event: UIEvent) {
            let left = event.allTouches?.contains { $0.phase != .ended && $0.phase != .cancelled } ?? false
            note(down: left)
            if !left { state = .failed }
        }

        override func canPrevent(_ other: UIGestureRecognizer) -> Bool { false }
        override func canBePrevented(by other: UIGestureRecognizer) -> Bool { false }

        func gestureRecognizer(_ recognizer: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer) -> Bool { true }
    }
}
#endif
