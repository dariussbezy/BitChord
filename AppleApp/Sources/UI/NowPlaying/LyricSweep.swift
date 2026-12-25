import SwiftUI
import QuartzCore
#if os(iOS)
import UIKit
#else
import AppKit
#endif

// The line being sung, and the dots that count out a break.
//
// Both used to be drawn again by the app for every frame, and every frame laid
// out the whole window: a quarter of a core for as long as a song had lyrics.
// Now each word is drawn once, as a picture, and Core Animation lights it on a
// timeline that runs with the song. Between lines the app does nothing.

/// A word's timing, carried on its glyph run.
struct LyricWordTiming: TextAttribute {
    let startMs: Int64
    let endMs: Int64
}

/// How a word is lit: held back until the singer reaches it, then swept by a
/// feathered wavefront rather than a hard cut, lifting a little as it is
/// reached, with a soft bloom only on notes that are actually held.
struct LyricSweepLook: Equatable {
    var unsungAlpha: Double
    var rise: CGFloat
    var glowAlpha: Double
    var glowRadius: CGFloat
    var feather: CGFloat
    /// A note held at least this long glows; quick syllables never do.
    var heldNoteMs: Int64
    /// Held notes also grow a little while they last.
    var swells = false
    /// Keeps white words legible over a bright cover.
    var shadow: Double = 0
}

/// A line whose words light as they are sung.
///
/// The words themselves always stand in place: seen while the line waits, and
/// unseen under the pictures while it is sung, for the layout and VoiceOver.
/// The two never show together. Faded into each other they were a second copy
/// of the line, a little off the first, on every change of line.
struct SweptLine: View {
    let text: Text
    let clock: LyricsClock
    let offsetMs: Int32
    let look: LyricSweepLook
    /// The line is being sung.
    var lit = true
    /// The text has its rows apart already (``LyricBreaks``) and makes no more.
    var broken = false
    /// The pictures are up. They outlast the singing by as long as the words
    /// take to come to rest where the plain ones stand.
    @State private var pictured = false

    static let rest = 0.45

    private var layered: Bool { lit || pictured }

    var body: some View {
        text
            .foregroundStyle(layered ? Color.clear : Color.white)
            .fixedSize(horizontal: broken, vertical: broken)
            .overlay {
                if layered {
                    SweepLayers(text: text, clock: clock, offsetMs: offsetMs, look: look, lit: lit, broken: broken)
                        .allowsHitTesting(false)
                        .accessibilityHidden(true)
                        .transition(.identity)
                }
            }
            .animation(nil, value: layered)
            .task(id: lit) {
                if lit {
                    pictured = true
                } else if pictured {
                    do { try await Task.sleep(for: .seconds(Self.rest * 2)) } catch { return }
                    pictured = false
                }
            }
    }
}

/// Three dots that light in turn over an instrumental break.
struct SweptDots: View {
    let fromMs: Int64
    let untilMs: Int64
    let size: CGFloat
    let spacing: CGFloat
    var shadow: Double = 0
    /// The dots swell and settle together while they wait, and gather and go
    /// just before the singing starts again.
    var breathes = false
    /// The dots come in one after the other. Not when they stood there before
    /// the break began.
    var appears = true
    let clock: LyricsClock
    let offsetMs: Int32

    var body: some View {
        DotLayers(fromMs: fromMs, untilMs: untilMs, size: size, spacing: spacing,
                  shadow: shadow, breathes: breathes, appears: appears, clock: clock, offsetMs: offsetMs)
            .frame(width: size * 3 + spacing * 2, height: size)
            .allowsHitTesting(false)
    }
}

// MARK: - Bridges

#if os(iOS)
private typealias LayerRepresentable = UIViewRepresentable
private typealias LayerHost = UIView
#else
private typealias LayerRepresentable = NSViewRepresentable
private typealias LayerHost = NSView
#endif

private struct SweepLayers: LayerRepresentable {
    let text: Text
    let clock: LyricsClock
    let offsetMs: Int32
    let look: LyricSweepLook
    let lit: Bool
    let broken: Bool
    @Environment(\.self) private var environment

    private func apply(_ view: WordsView) {
        view.follow(clock, offsetMs: offsetMs)
        view.show(text, look: look, lit: lit, broken: broken, environment: environment)
    }

    #if os(iOS)
    func makeUIView(context: Context) -> WordsView { WordsView() }
    func updateUIView(_ view: WordsView, context: Context) { apply(view) }
    #else
    func makeNSView(context: Context) -> WordsView { WordsView() }
    func updateNSView(_ view: WordsView, context: Context) { apply(view) }
    #endif
}

private struct DotLayers: LayerRepresentable {
    let fromMs: Int64
    let untilMs: Int64
    let size: CGFloat
    let spacing: CGFloat
    let shadow: Double
    let breathes: Bool
    let appears: Bool
    let clock: LyricsClock
    let offsetMs: Int32

    private func apply(_ view: DotsView) {
        view.follow(clock, offsetMs: offsetMs)
        view.show(fromMs: fromMs, untilMs: untilMs, size: size, spacing: spacing, shadow: shadow, breathes: breathes, appears: appears)
    }

    #if os(iOS)
    func makeUIView(context: Context) -> DotsView { DotsView() }
    func updateUIView(_ view: DotsView, context: Context) { apply(view) }
    #else
    func makeNSView(context: Context) -> DotsView { DotsView() }
    func updateNSView(_ view: DotsView, context: Context) { apply(view) }
    #endif
}

// MARK: - The timeline

/// A stage whose time is the song's.
///
/// Animations on it are placed in seconds of the lyric clock. The stage is told
/// where the song is when it appears, when playing starts or stops, and again
/// if a seek or a stall has moved it: Core Animation keeps the time in between.
private class LyricStageView: LayerHost {
    let stage = CALayer()
    /// The lyric time, in ms, that the stage's own time counts from.
    var baseMs: Int64 = 0
    private var clock: LyricsClock?
    private var offsetMs: Int32 = 0
    private var watch: Task<Void, Never>?
    private var builtSize = CGSize.zero
    private var stale = true
    /// The stage has left the song and runs on by itself.
    private(set) var free = false

    /// Where on the stage's own time the first word falls. Core Animation draws
    /// nothing of a layer whose time is below zero, and a second voice can be on
    /// screen long before its first word: with a second here it was gone until
    /// a second before it was sung. An hour is more than any line waits.
    private static let lead = 3600.0
    private static let tolerance = 0.03

    init() {
        super.init(frame: .zero)
        #if os(iOS)
        isUserInteractionEnabled = false
        layer.addSublayer(stage)
        #else
        wantsLayer = true
        layer!.addSublayer(stage)
        clipsToBounds = false
        #endif
    }

    @available(*, unavailable) required init?(coder: NSCoder) { fatalError() }

    /// Lays out and animates the layers for the current size.
    func build() {}

    func rebuild() {
        stale = true
        #if os(iOS)
        setNeedsLayout()
        #else
        needsLayout = true
        #endif
    }

    #if os(iOS)
    override func layoutSubviews() {
        super.layoutSubviews()
        place()
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        windowChanged()
    }
    #else
    override func layout() {
        super.layout()
        place()
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        windowChanged()
    }
    #endif

    private func place() {
        guard bounds.width > 0, bounds.height > 0, stale || bounds.size != builtSize else { return }
        stale = false
        builtSize = bounds.size
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        stage.frame = bounds
        build()
        CATransaction.commit()
        if !free { anchor() }
    }

    private func windowChanged() {
        watch?.cancel()
        watch = nil
        guard window != nil else { return }
        // A layer's animations do not survive leaving a window.
        rebuild()
        if !free { startWatching() }
    }

    func follow(_ clock: LyricsClock, offsetMs: Int32) {
        let changed = self.clock?.playing != clock.playing || self.clock?.rate != clock.rate || self.offsetMs != offsetMs
        self.clock = clock
        self.offsetMs = offsetMs
        guard changed, !free else { return }
        anchor()
        startWatching()
    }

    /// Runs on at its own pace from where the song has it now.
    func letGo() {
        guard !free else { return }
        let now = stageTime()
        free = true
        watch?.cancel()
        watch = nil
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        stage.speed = 1
        stage.timeOffset = now
        stage.beginTime = CACurrentMediaTime()
        CATransaction.commit()
    }

    /// Back on the song's time, drawn afresh.
    func takeUp() {
        free = false
        rebuild()
        startWatching()
    }

    private func startWatching() {
        watch?.cancel()
        guard window != nil else { return }
        watch = Task { [weak self] in
            while !Task.isCancelled {
                do { try await Task.sleep(for: .milliseconds(250), tolerance: .milliseconds(50)) } catch { return }
                guard let self else { return }
                if abs(self.songTime() - self.stageTime()) > Self.tolerance { self.anchor() }
            }
        }
    }

    private func songTime() -> Double {
        guard let clock else { return 0 }
        return clock.read(Date()) - Double(offsetMs) / 1000 - Double(baseMs) / 1000 + Self.lead
    }

    private func stageTime() -> Double {
        stage.speed == 0 ? stage.timeOffset
            : (CACurrentMediaTime() - stage.beginTime) * Double(stage.speed) + stage.timeOffset
    }

    private func anchor() {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        let playing = clock?.playing == true
        stage.speed = playing ? Float(clock?.rate ?? 1) : 0
        stage.timeOffset = songTime()
        stage.beginTime = playing ? CACurrentMediaTime() : 0
        CATransaction.commit()
    }

    /// Runs `animation` from one lyric time to another. Before it the layer
    /// shows its first value, after it the layer's own.
    /// `calm` for what moves too slowly to need more than thirty frames a
    /// second. On a hot phone that is everything.
    func animate(_ layer: CALayer, _ animation: CAAnimation, from startMs: Int64, for seconds: Double, calm: Bool = false) {
        #if os(iOS)
        if calm || ThermalRelief.shared.hot {
            animation.preferredFrameRateRange = CAFrameRateRange(minimum: 15, maximum: 30, preferred: 30)
        }
        #endif
        animation.beginTime = Double(startMs - baseMs) / 1000 + Self.lead
        animation.duration = max(0.001, seconds)
        animation.fillMode = .backwards
        animation.isRemovedOnCompletion = false
        layer.add(animation, forKey: nil)
    }

    /// `rect`, measured from the top, in this platform's layers.
    func placed(_ rect: CGRect, in height: CGFloat) -> CGRect {
        #if os(iOS)
        rect
        #else
        CGRect(x: rect.minX, y: height - rect.maxY, width: rect.width, height: rect.height)
        #endif
    }

    func up(_ distance: CGFloat) -> CGFloat {
        #if os(iOS)
        -distance
        #else
        distance
        #endif
    }
}

// MARK: - Words

private final class WordsView: LyricStageView {
    private static let shortestLift = 0.25
    private var text = Text(verbatim: "")
    private var look: LyricSweepLook?
    private var environment = EnvironmentValues()
    private var broken = false
    private var parts: [(holder: CALayer, dim: CALayer, halo: CALayer?)] = []

    func show(_ text: Text, look: LyricSweepLook, lit: Bool, broken: Bool, environment: EnvironmentValues) {
        let changed = self.look != look || self.text != text || self.broken != broken
            || self.environment.displayScale != environment.displayScale
            || self.environment.font != environment.font
            || self.environment.layoutDirection != environment.layoutDirection
        self.text = text
        self.look = look
        self.environment = environment
        self.broken = broken
        if lit, free {
            takeUp()
        } else if changed {
            rebuild()
        }
        if !lit, !free { settle() }
    }

    /// The line is over: the words come down to where the plain ones stand, all
    /// as bright as each other, while the row they are in dims.
    private func settle() {
        letGo()
        func ease(_ layer: CALayer, _ key: String, from value: Any) {
            let move = CABasicAnimation(keyPath: key)
            move.fromValue = value
            move.duration = SweptLine.rest
            move.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
            layer.add(move, forKey: nil)
        }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        for part in parts {
            let place = (part.holder.presentation() ?? part.holder).transform
            let dim = (part.dim.presentation() ?? part.dim).opacity
            let glow = part.halo.map { ($0.presentation() ?? $0).opacity } ?? 0
            part.holder.removeAllAnimations()
            part.holder.transform = CATransform3DIdentity
            if !CATransform3DIsIdentity(place) {
                ease(part.holder, "transform", from: NSValue(caTransform3D: place))
            }
            // A word that was reached has its lit copy; the rest light up whole.
            part.dim.removeAllAnimations()
            part.dim.opacity = dim > 0.01 ? 1 : 0
            if dim > 0.01 { ease(part.dim, "opacity", from: dim) }
            part.halo?.removeAllAnimations()
            part.halo?.opacity = 0
            if glow > 0.01, let halo = part.halo { ease(halo, "opacity", from: glow) }
        }
        CATransaction.commit()
    }

    override func build() {
        stage.sublayers?.forEach { $0.removeFromSuperlayer() }
        parts = []
        guard let look else { return }
        let sheet = WordSheet(text: text, size: bounds.size, look: look, broken: broken, environment: environment)
        baseMs = sheet.words.compactMap { $0.timing?.startMs }.min() ?? 0
        for word in sheet.words {
            guard let picture = word.picture else { continue }
            let frame = placed(word.crop, in: bounds.height)
            let local = CGRect(origin: .zero, size: frame.size)
            let holder = CALayer()
            holder.frame = frame
            stage.addSublayer(holder)

            let dim = CALayer()
            dim.frame = local
            dim.contents = picture
            dim.contentsScale = environment.displayScale
            dim.opacity = Float(look.unsungAlpha)
            holder.addSublayer(dim)
            guard let timing = word.timing else { continue }
            var glowing: CALayer?
            defer { parts.append((holder, dim, glowing)) }

            let seconds = Double(max(1, timing.endMs - timing.startMs)) / 1000
            // Once it is sung only the lit copy is left.
            dim.opacity = 0
            let held = CABasicAnimation(keyPath: "opacity")
            held.fromValue = look.unsungAlpha
            held.toValue = look.unsungAlpha
            animate(dim, held, from: timing.startMs, for: seconds)

            if look.rise > 0 {
                // Up in the first third of the word, and it stays up for the
                // rest of the line. A quick syllable takes longer than its
                // third: a rise of a frame or two is a jump.
                holder.setValue(up(look.rise), forKeyPath: "transform.translation.y")
                let lift = CABasicAnimation(keyPath: "transform.translation.y")
                lift.fromValue = 0
                lift.toValue = up(look.rise)
                lift.timingFunction = CAMediaTimingFunction(controlPoints: 0.215, 0.61, 0.355, 1)
                animate(holder, lift, from: timing.startMs, for: max(seconds / 3, Self.shortestLift))
            }

            if look.swells, timing.endMs - timing.startMs >= look.heldNoteMs {
                // The longer the note, the more it grows; back to size as it ends.
                let grown = min(LyricStyle.heldSwell * seconds, LyricStyle.heldSwellMax)
                let swell = CAKeyframeAnimation(keyPath: "transform.scale")
                swell.values = (0...12).map { 1 + grown * sin(Double.pi * Double($0) / 12) }
                animate(holder, swell, from: timing.startMs, for: seconds)
            }

            if let glow = word.glow {
                // Swells and blooms over the note, gone again as it ends.
                let halo = CALayer()
                halo.frame = local
                halo.contents = glow
                halo.contentsScale = environment.displayScale
                halo.opacity = 0
                let bloom = CAKeyframeAnimation(keyPath: "opacity")
                bloom.values = (0...12).map { look.glowAlpha * sin(Double.pi * Double($0) / 12) }
                animate(halo, bloom, from: timing.startMs, for: seconds)
                holder.addSublayer(halo)
                glowing = halo
            }

            let lit = CALayer()
            lit.frame = local
            lit.contents = picture
            lit.contentsScale = environment.displayScale
            lit.mask = wavefront(over: word, look: look, from: timing.startMs, for: seconds)
            holder.addSublayer(lit)
        }
    }

    /// The mask that uncovers a word: solid behind the edge, fading ahead of it.
    private func wavefront(over word: WordSheet.Word, look: LyricSweepLook, from startMs: Int64, for seconds: Double) -> CALayer {
        let feather = look.feather
        let left = word.rect.minX - word.crop.minX
        let right = word.rect.maxX - word.crop.minX
        let solid = word.crop.width + feather
        let mask = CAGradientLayer()
        mask.anchorPoint = .zero
        mask.bounds = CGRect(x: 0, y: 0, width: solid + feather, height: word.crop.height)
        mask.startPoint = CGPoint(x: 0, y: 0.5)
        mask.endPoint = CGPoint(x: 1, y: 0.5)
        let white = CGColor(gray: 1, alpha: 1), clear = CGColor(gray: 1, alpha: 0)
        let slide = CABasicAnimation(keyPath: "position.x")
        if word.rightToLeft {
            mask.colors = [clear, white, white]
            mask.locations = [0, NSNumber(value: Double(feather / (solid + feather))), 1]
            slide.fromValue = right
            slide.toValue = left - feather
            // All of it, glyph edges and shadow too, once the word is sung.
            mask.position = CGPoint(x: -feather, y: 0)
        } else {
            mask.colors = [white, white, clear]
            mask.locations = [0, NSNumber(value: Double(solid / (solid + feather))), 1]
            slide.fromValue = left - feather - solid
            slide.toValue = right - solid
            mask.position = CGPoint(x: word.crop.width - solid, y: 0)
        }
        animate(mask, slide, from: startMs, for: seconds)
        return mask
    }
}

/// A line's words, each cut out as a picture where the `Text` put it.
///
/// Neighbours are drawn on separate sheets, so a cut wide enough for a word's
/// shadow and glow never takes in a piece of the next word or line.
@MainActor
private struct WordSheet {
    struct Word {
        /// Where the word is, and the larger piece cut out around it.
        let rect: CGRect
        let crop: CGRect
        let timing: LyricWordTiming?
        let rightToLeft: Bool
        var picture: CGImage?
        var glow: CGImage?
    }

    private(set) var words: [Word] = []

    init(text: Text, size: CGSize, look: LyricSweepLook, broken: Bool, environment: EnvironmentValues) {
        // A blur spreads three times its radius. With less room a word at the
        // end of a line glowed up to a hard edge.
        let room = ceil(max(look.glowAlpha > 0 ? look.glowRadius * 3 : 4, look.shadow > 0 ? 9 : 4))
        let scale = environment.displayScale
        let found = Found()

        func sheet(_ words: some View, shadow: Double) -> CGImage? {
            let picture = ImageRenderer(content: words
                .foregroundStyle(.white)
                .shadow(color: .black.opacity(shadow), radius: look.shadow > 0 ? 4 : 0, y: 1)
                // A view's size is rounded to whole pixels. Held to a height a
                // hair too small, a wrapped line would lose its last row, and
                // without the slack one that just fits would wrap only here.
                // Text with its rows apart is not asked to fit at all.
                .fixedSize(horizontal: broken, vertical: true)
                .frame(width: size.width + 0.5, height: size.height, alignment: .topLeading)
                .padding(room)
                .environment(\.self, environment))
            picture.scale = scale
            return picture.cgImage
        }
        func sheet(_ pass: SheetRenderer) -> CGImage? {
            sheet(text.textRenderer(pass), shadow: pass.glow == nil ? look.shadow : 0)
        }

        var sheets: [Int: CGImage] = [:]
        sheets[0] = sheet(SheetRenderer(shade: 0, room: room, found: found))
        for run in found.runs where run.timing != nil && sheets[run.shade] == nil {
            sheets[run.shade] = sheet(SheetRenderer(shade: run.shade, room: room, found: nil))
        }
        var glows: [Int: CGImage] = [:]
        func held(_ timing: LyricWordTiming?) -> Bool {
            guard look.glowAlpha > 0, let timing else { return false }
            return timing.endMs - timing.startMs >= look.heldNoteMs
        }
        for run in found.runs where held(run.timing) && glows[run.shade] == nil {
            glows[run.shade] = sheet(SheetRenderer(shade: run.shade, room: room, found: nil, glow: look.glowRadius))
        }

        // A renderer does not always put the words where the plain text has
        // them: a line that wraps at a space comes out that space to the left.
        // So the plain text is drawn too, and each row moved onto it.
        let rows = Dictionary(grouping: found.runs.filter { $0.timing != nil }, by: \.row)
        let bands = rows.mapValues { runs in
            let top = runs.map(\.rect.minY).min() ?? 0, foot = runs.map(\.rect.maxY).max() ?? 0
            return Int((top + room) * scale)..<max(Int((top + room) * scale) + 1, Int((foot + room) * scale))
        }
        let plain = sheet(text, shadow: look.shadow).map { Self.firstInk(in: $0, rows: bands) } ?? [:]
        let drawn = sheets.mapValues { Self.firstInk(in: $0, rows: bands) }
        // How far each row has to move, and whether what the renderer said of
        // its words' places was wrong along with them.
        var moves: [Int: (by: CGFloat, placesToo: Bool)] = [:]
        for (row, runs) in rows {
            guard let real = plain[row],
                  let ours = Set(runs.map(\.shade)).compactMap({ drawn[$0]?[row] }).min() else { continue }
            let by = CGFloat(real - ours) / scale
            guard by != 0, abs(by) <= 32 else { continue }
            let said = ((runs.map(\.rect.minX).min() ?? 0) + room) * scale
            moves[row] = (by, abs(said - CGFloat(ours)) <= abs(said - CGFloat(real)))
        }

        words = found.runs.compactMap { run in
            // The spaces between words: nothing to light.
            guard run.timing != nil else { return nil }
            // Whole pixels, or the cut would be drawn softened.
            let move = moves[run.row] ?? (0, false)
            let rect = move.placesToo ? run.rect : run.rect.offsetBy(dx: -move.by, dy: 0)
            let wide = rect.insetBy(dx: -room, dy: -room)
            let pixels = CGRect(x: ((wide.minX + room) * scale).rounded(.down), y: ((wide.minY + room) * scale).rounded(.down),
                                width: (wide.width * scale).rounded(.up) + 1, height: (wide.height * scale).rounded(.up) + 1)
                .intersection(CGRect(x: 0, y: 0, width: (size.width + room * 2) * scale, height: (size.height + room * 2) * scale))
            guard !pixels.isNull, pixels.width >= 1, pixels.height >= 1 else { return nil }
            let crop = CGRect(x: pixels.minX / scale - room, y: pixels.minY / scale - room,
                              width: pixels.width / scale, height: pixels.height / scale)
            return Word(rect: rect.offsetBy(dx: move.by, dy: 0), crop: crop.offsetBy(dx: move.by, dy: 0),
                        timing: run.timing, rightToLeft: run.rightToLeft,
                        picture: sheets[run.shade]?.cropping(to: pixels),
                        glow: held(run.timing) ? glows[run.shade]?.cropping(to: pixels) : nil)
        }
    }

    /// The first column with a glyph in it, in each band of pixel rows. What
    /// is only a shadow does not count.
    private static func firstInk(in image: CGImage, rows: [Int: Range<Int>]) -> [Int: Int] {
        let width = image.width, height = image.height
        guard let context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width,
                                      space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.alphaOnly.rawValue)
        else { return [:] }
        context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
        guard let data = context.data else { return [:] }
        let alpha = data.assumingMemoryBound(to: UInt8.self)
        var out: [Int: Int] = [:]
        for (row, band) in rows {
            var first = width
            for y in band.clamped(to: 0..<height) {
                let line = alpha + y * context.bytesPerRow
                for x in 0..<first where line[x] > 140 {
                    first = x
                    break
                }
            }
            if first < width { out[row] = first }
        }
        return out
    }

    final class Found: @unchecked Sendable {
        struct Run {
            let row: Int
            let rect: CGRect
            let timing: LyricWordTiming?
            let rightToLeft: Bool
            let shade: Int
        }
        var runs: [Run] = []
    }

    /// Draws one sheet: every other word of every other line.
    struct SheetRenderer: TextRenderer {
        let shade: Int
        let room: CGFloat
        let found: Found?
        var glow: CGFloat?

        var displayPadding: EdgeInsets { EdgeInsets(top: room, leading: room, bottom: room, trailing: room) }

        func draw(layout: Text.Layout, in context: inout GraphicsContext) {
            var context = context
            if let glow { context.addFilter(.blur(radius: glow)) }
            var runs: [Found.Run] = []
            // The room asked for around the text also widens what centred and
            // right-aligned lines are laid out in, and pushes them along. On
            // screen the text is as wide as its widest line, which starts at 0.
            let left = layout.flatMap { $0 }.filter { $0[LyricWordTiming.self] != nil }
                .map(\.typographicBounds.rect.minX).min() ?? 0
            context.translateBy(x: -left, y: 0)
            for (row, line) in layout.enumerated() {
                var count = 0
                for run in line {
                    let timing = run[LyricWordTiming.self]
                    let own = (row % 2) * 2 + count % 2
                    if timing != nil { count += 1 }
                    runs.append(.init(row: row, rect: run.typographicBounds.rect.offsetBy(dx: -left, dy: 0), timing: timing,
                                      rightToLeft: run.layoutDirection == .rightToLeft, shade: own))
                    if timing != nil, own == shade { context.draw(run) }
                }
            }
            // May be called more than once; the last is the one drawn.
            found?.runs = runs
        }
    }
}

// MARK: - Dots

private final class DotsView: LyricStageView {
    private var fromMs: Int64 = 0
    private var untilMs: Int64 = 0
    private var size: CGFloat = 0
    private var spacing: CGFloat = 0
    private var shade = 0.0
    private var breathes = false
    private var appears = true

    /// One swell and settle, and the gathering at the end, in seconds.
    private static let breath = 3.0
    private static let exit = 0.6
    /// How long after the break begins the first dot comes in, how much later
    /// each of the others does, and how long one takes.
    private static let enterDelay = 0.18
    private static let enterStep = 0.16
    private static let enter = 0.62

    func show(fromMs: Int64, untilMs: Int64, size: CGFloat, spacing: CGFloat, shadow: Double, breathes: Bool, appears: Bool) {
        guard (fromMs, untilMs, size, spacing, shadow) != (self.fromMs, self.untilMs, self.size, self.spacing, self.shade)
            || (breathes, appears) != (self.breathes, self.appears) else { return }
        (self.fromMs, self.untilMs, self.size, self.spacing, self.shade) = (fromMs, untilMs, size, spacing, shadow)
        (self.breathes, self.appears) = (breathes, appears)
        rebuild()
    }

    override func build() {
        stage.sublayers?.forEach { $0.removeFromSuperlayer() }
        baseMs = fromMs
        let each = max(1, untilMs - fromMs) / 3
        let group = CALayer()
        group.frame = CGRect(origin: .zero, size: bounds.size)
        stage.addSublayer(group)
        breathe(group)
        for index in 0..<3 {
            let holder = CALayer()
            holder.frame = CGRect(x: CGFloat(index) * (size + spacing), y: (bounds.height - size) / 2, width: size, height: size)
            group.addSublayer(holder)
            if appears { appear(holder, index: index) }
            let dot = CALayer()
            dot.frame = holder.bounds
            dot.cornerRadius = size / 2
            dot.backgroundColor = CGColor(gray: 1, alpha: 1)
            if shade > 0 {
                dot.shadowColor = CGColor(gray: 0, alpha: 1)
                dot.shadowOpacity = Float(shade)
                dot.shadowRadius = 3
                dot.shadowOffset = CGSize(width: 0, height: up(-1))
                dot.shadowPath = CGPath(ellipseIn: dot.bounds, transform: nil)
            }
            let light = CABasicAnimation(keyPath: "opacity")
            light.fromValue = 0.25
            light.toValue = 1
            animate(dot, light, from: fromMs + Int64(index) * each, for: Double(each) / 1000, calm: true)
            holder.addSublayer(dot)
        }
    }

    /// The dots come in one after the other, each growing out of nothing and
    /// settling, rather than all three being there at once.
    private func appear(_ holder: CALayer, index: Int) {
        let start = fromMs + Int64((Self.enterDelay + Double(index) * Self.enterStep) * 1000)
        // Nothing to see of it in a break that is over almost at once.
        guard Double(untilMs - fromMs) / 1000 > Self.enterDelay + Self.enterStep * 2 + Self.enter + Self.exit else { return }
        let fade = CABasicAnimation(keyPath: "opacity")
        fade.fromValue = 0
        fade.toValue = 1
        fade.timingFunction = CAMediaTimingFunction(name: .easeOut)
        animate(holder, fade, from: start, for: Self.enter * 0.7)
        guard breathes else { return }
        let grow = CAKeyframeAnimation(keyPath: "transform.scale")
        // A spring's way there: quick at first, a touch too far, and back.
        let steps = 20
        grow.values = (0...steps).map { step -> Double in
            let t = Double(step) / Double(steps)
            return 1 - 0.8 * exp(-5.5 * t) * cos(4.6 * t) * (1 - t)
        }
        animate(holder, grow, from: start, for: Self.enter)
        let rise = CABasicAnimation(keyPath: "transform.translation.y")
        rise.fromValue = -up(size * 0.45)
        rise.toValue = 0
        rise.timingFunction = CAMediaTimingFunction(controlPoints: 0.22, 1, 0.36, 1)
        animate(holder, rise, from: start, for: Self.enter)
    }

    /// Whole breaths up to the exit, so the dots are at rest when they gather:
    /// a last swell, then down to nothing as the line comes in.
    private func breathe(_ group: CALayer) {
        let total = Double(untilMs - fromMs) / 1000
        let waiting = total - Self.exit
        guard breathes, waiting > Self.exit else { return }
        // A break too short to take a breath in only gathers at its end.
        let breaths = (waiting / Self.breath).rounded(.down)
        let points = Int(breaths) * 12
        let peak = (waiting + Self.exit * 0.45) / total
        var sizes: [Double] = [1], times: [Double] = [0]
        for point in 0...points where point > 0 {
            sizes.append(1 + 0.07 * (1 - cos(2 * Double.pi * Double(point) / 12)))
            times.append(Double(point) / Double(points) * waiting / total)
        }
        if points == 0 {
            sizes.append(1)
            times.append(waiting / total)
        }
        sizes += [1.22, 0.4]
        times += [peak, 1]
        let scale = CAKeyframeAnimation(keyPath: "transform.scale")
        scale.values = sizes
        scale.keyTimes = times.map { NSNumber(value: $0) }
        animate(group, scale, from: fromMs, for: total)
        // Gone from here on: the row is closing.
        group.opacity = 0
        let fade = CAKeyframeAnimation(keyPath: "opacity")
        fade.values = [1, 1, 0]
        fade.keyTimes = [0, NSNumber(value: peak), 1]
        animate(group, fade, from: fromMs, for: total)
    }
}
