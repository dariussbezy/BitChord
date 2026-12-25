#if os(iOS)
import AVFoundation
import AVKit
import BitChordShared
import CoreMedia
import UIKit

/// The words of the song in a small window that stays up over other apps.
///
/// The Dynamic Island has its place, and opens or folds as iOS sees fit. A
/// Picture in Picture window is what an app may simply keep on screen: it can be
/// put anywhere, or be pushed off the edge and pulled back.
///
/// It is there while other apps are used, and not over BitChord, which has the
/// lyrics itself.
///
/// Frames are drawn while one line gives way to the next, and none in between.
/// All of it on the processor: iOS allows no work on the GPU in the background,
/// which is where this runs.
@MainActor
@Observable
final class LyricsWindow {
    static let shared = LyricsWindow()
    private static let settingKey = "lyrics_window"

    static var supported: Bool { AVPictureInPictureController.isPictureInPictureSupported() }

    /// The listener asked for the window. It opens when the app is left while a
    /// song plays, and goes away on the way back, until they close it.
    private(set) var on = UserDefaults.standard.bool(forKey: LyricsWindow.settingKey)

    @ObservationIgnored private var stage: LyricsWindowStage?

    /// It is on screen.
    var open: Bool { stage?.active == true }

    func toggle(_ player: PlaybackController) {
        set(!on)
        if on { ready(player) } else { close() }
    }

    /// The player's own quarter-second tick: this adds no timer.
    func tick(_ player: PlaybackController) {
        guard on else { return }
        if let stage {
            stage.tick()
        } else if player.isPlaying, UIApplication.shared.applicationState == .active {
            ready(player)
        }
    }

    private func ready(_ player: PlaybackController) {
        guard Self.supported else { return }
        let stage = self.stage ?? LyricsWindowStage(player: player) { [weak self] in
            // Closed with its own button: it does not come back unasked.
            self?.set(false)
            self?.close()
        }
        guard stage.prepare() else { return }
        self.stage = stage
    }

    private func set(_ value: Bool) {
        on = value
        UserDefaults.standard.set(value, forKey: Self.settingKey)
    }

    private func close() {
        stage?.finish()
        stage = nil
    }
}

@MainActor
private final class LyricsWindowStage: NSObject {
    /// The layer belongs to a view: the system looks for the scene through it,
    /// and refuses to open the window for a bare layer.
    private final class Holder: UIView {
        override class var layerClass: AnyClass { AVSampleBufferDisplayLayer.self }
    }

    /// What one picture says.
    private struct Face: Equatable {
        var song = ""
        var line = ""
        var next = ""
    }

    /// The two lines of a face, drawn apart, and where each belongs. Heights
    /// count up from the foot, as the picture they go on does.
    private struct Words {
        var line: CGImage?
        var lineAt = CGRect.zero
        var next: CGImage?
        var nextAt = CGRect.zero
        /// How large the coming line is beside the sung one.
        var small: CGFloat = 1
        var rightToLeft = false
    }

    /// One face giving way to another.
    private struct Turn {
        var from: Words
        var to: Words
        /// The coming line is the one that is sung now.
        var follows: Bool
        var began: CFTimeInterval
        var long: CFTimeInterval
    }

    private static let width = 840, height = 300
    /// Room around a line's picture for what reaches out of its letters.
    private static let edge: CGFloat = 12
    /// How long a line takes to give way to the next.
    private static let easing: CFTimeInterval = 0.62
    /// iOS did not open the window by itself when the app was left, so it is
    /// asked to as the app is about to be.
    private static let byHandKey = "lyrics_window_by_hand"

    private let player: PlaybackController
    private let closed: () -> Void
    private let holder = Holder()
    private var layer: AVSampleBufferDisplayLayer { holder.layer as! AVSampleBufferDisplayLayer }
    private var pip: AVPictureInPictureController?
    private let reader = SungLineReader()

    private var pool: CVPixelBufferPool?
    private var backdrop: CGImage?
    private var backdropSong: String?
    private var shown: (face: Face, words: Words)?
    private var last: CVPixelBuffer?
    private var lastAt: CFTimeInterval = 0
    private var turn: Turn?
    private var frameTimer: (any DispatchSourceTimer)?
    private var soon: Task<Void, Never>?
    private var reported: (playing: Bool, duration: Double) = (false, -1)

    private(set) var active = false
    /// How many ticks in a row found the app in front, or away.
    private var inFront = 0, away = 0
    /// How many frames the layer was given. The system calls the window possible
    /// before there is one, and sizing it for a layer without crashes the app.
    private var frames = 0
    private var pausing: Task<Void, Never>?
    /// Going back into the app rather than being closed.
    private var returning = false
    /// Put away because the app is in front, which says nothing about the page.
    private var hiding = false

    init(player: PlaybackController, closed: @escaping () -> Void) {
        self.player = player
        self.closed = closed
        super.init()
        holder.isUserInteractionEnabled = false
        holder.isAccessibilityElement = false
        layer.videoGravity = .resizeAspect
        layer.backgroundColor = CGColor(red: 0, green: 0, blue: 0, alpha: 1)
        NotificationCenter.default.addObserver(
            self, selector: #selector(leaving), name: UIApplication.willResignActiveNotification, object: nil
        )
    }

    // MARK: - Opening and closing

    /// Puts the layer in the app's window, under everything, with a first
    /// frame on it. False while there is no window to put it in.
    func prepare() -> Bool {
        guard pip == nil else { return true }
        guard let window = UIApplication.shared.connectedScenes
            .compactMap({ ($0 as? UIWindowScene)?.keyWindow }).first else { return false }
        let wide = max(100, min(window.bounds.width - 32, 420))
        holder.frame = CGRect(
            x: (window.bounds.width - wide) / 2, y: window.safeAreaInsets.top + 8,
            width: wide, height: wide * CGFloat(Self.height) / CGFloat(Self.width)
        )
        window.insertSubview(holder, at: 0)
        CVPixelBufferPoolCreate(nil, [kCVPixelBufferPoolMinimumBufferCountKey as String: 3] as CFDictionary, [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA,
            kCVPixelBufferWidthKey as String: Self.width,
            kCVPixelBufferHeightKey as String: Self.height,
            kCVPixelBufferIOSurfacePropertiesKey as String: [:] as [String: Any],
        ] as CFDictionary, &pool)
        var timebase: CMTimebase?
        CMTimebaseCreateWithSourceClock(allocator: nil, sourceClock: CMClockGetHostTimeClock(), timebaseOut: &timebase)
        layer.controlTimebase = timebase
        let pip = AVPictureInPictureController(contentSource: .init(sampleBufferDisplayLayer: layer, playbackDelegate: self))
        pip.delegate = self
        pip.canStartPictureInPictureAutomaticallyFromInline = true
        self.pip = pip
        tick()
        return true
    }

    /// Both windows are the app's, and there is room for one.
    private var vacant: Bool { !VideoPlayback.shared.pictureInPictureActive }

    /// The last moment at which iOS lets an app open its window itself.
    @objc private func leaving() {
        guard UserDefaults.standard.bool(forKey: Self.byHandKey), !active, vacant, player.isPlaying,
              frames > 1, let pip, pip.isPictureInPicturePossible else { return }
        pip.startPictureInPicture()
    }

    /// Away with it over the app's own lyrics, and a look at whether iOS opened
    /// it when the app was left.
    private func place() {
        switch UIApplication.shared.applicationState {
        case .active:
            inFront += 1
            away = 0
            // Not at once: the window's own way back into the app comes first.
            if active, inFront > 1, !returning || inFront % 8 == 0 {
                returning = true
                hiding = true
                pip?.stopPictureInPicture()
            }
        case .background:
            inFront = 0
            away += 1
            if away == 6, !active, vacant, player.isPlaying, !LyricActivityController.shared.locking,
               !UserDefaults.standard.bool(forKey: Self.byHandKey) {
                UserDefaults.standard.set(true, forKey: Self.byHandKey)
                report("did not open by itself")
            }
        default:
            break
        }
    }

    func finish() {
        settle()
        soon?.cancel()
        pausing?.cancel()
        soon = nil
        pausing = nil
        if let pip {
            self.pip = nil
            pip.canStartPictureInPictureAutomaticallyFromInline = false
            pip.delegate = nil
            if pip.isPictureInPictureActive { pip.stopPictureInPicture() }
        }
        active = false
        layer.sampleBufferRenderer.flush(removingDisplayedImage: true)
        layer.controlTimebase = nil
        holder.removeFromSuperview()
        last = nil
        shown = nil
    }

    // MARK: - Following the song

    func tick() {
        place()
        let room = vacant
        if let pip, pip.canStartPictureInPictureAutomaticallyFromInline != room {
            pip.canStartPictureInPictureAutomaticallyFromInline = room
        }
        reportPlayback()
        follow()
        // The system can drop what it was showing, above all around a lock.
        let renderer = layer.sampleBufferRenderer
        let lost = renderer.status == .failed || renderer.requiresFlushToResumeDecoding
        if let last, turn == nil, lost || frames < 2 || (active && CACurrentMediaTime() - lastAt > 2) { show(last) }
    }

    private func follow() {
        guard let song = player.current else { return }
        loadBackdrop(song)
        reader.read(player.lyrics)
        var face = Face(song: song.id)
        if reader.timed {
            let sung = reader.sung(by: player)
            face.line = sung.line ?? "♪"
            face.next = sung.next ?? ""
        } else {
            face.line = song.title
            face.next = song.artist
        }
        if face != shown?.face { change(to: face) }
        // A line due before the next tick is not left waiting for it.
        soon?.cancel()
        soon = nil
        guard player.isPlaying, let wait = reader.untilNext(player), wait < 0.28 else { return }
        soon = Task { [weak self] in
            try? await Task.sleep(for: .seconds(max(0.01, wait)))
            guard !Task.isCancelled else { return }
            self?.follow()
        }
    }

    /// The lyric moves up by a line: the sung one leaves, the coming one grows
    /// into its place, and the one after that comes in at the foot.
    private func change(to face: Face) {
        let before = shown, new = Self.words(line: face.line, next: face.next)
        shown = (face, new)
        settle()
        guard active, pip?.isPictureInPictureSuspended == false, let old = before, !UIAccessibility.isReduceMotionEnabled else {
            draw()
            return
        }
        // Done before the line after this one is due.
        let left = player.isPlaying ? reader.untilNext(player) ?? 10 : 10
        turn = Turn(
            from: old.words, to: new,
            follows: old.face.song == face.song && !old.face.next.isEmpty && old.face.next == face.line,
            began: CACurrentMediaTime(), long: max(0.24, min(Self.easing, left * 0.75))
        )
        // Not the screen's own clock: that one stands still in the background.
        let timer = DispatchSource.makeTimerSource(flags: .strict, queue: .main)
        timer.schedule(deadline: .now(), repeating: ThermalRelief.shared.hot ? 1.0 / 30 : 1.0 / 60, leeway: .nanoseconds(0))
        timer.setEventHandler { [weak self] in
            MainActor.assumeIsolated { self?.step() }
        }
        frameTimer = timer
        timer.resume()
    }

    private func step() {
        guard let turn else { return }
        if CACurrentMediaTime() - turn.began >= turn.long { settle() }
        draw()
    }

    private func settle() {
        frameTimer?.cancel()
        frameTimer = nil
        turn = nil
    }

    private func loadBackdrop(_ song: QueueEntry) {
        guard backdropSong != song.id else { return }
        backdropSong = song.id
        let size = (width: Self.width, height: Self.height)
        Task { [weak self] in
            guard let cover = await VisualMixCoordinator.picture(song, pixels: 200) else { return }
            let made = await Task.detached(priority: .utility) {
                PictureInPictureStage.blurred(cover, width: size.width, height: size.height)
            }.value
            guard let self, let made, self.backdropSong == song.id, self.pip != nil else { return }
            self.backdrop = made
            if self.turn == nil { self.draw() }
        }
    }

    // MARK: - Drawing

    /// Both lines, the sung one as large as fits.
    private static func words(line: String, next: String) -> Words {
        let size = CGSize(width: width, height: height), margin: CGFloat = 34
        let room = CGSize(width: size.width - margin * 2, height: 2000)
        let style = NSMutableParagraphStyle()
        style.alignment = .natural
        style.lineBreakMode = .byWordWrapping

        var top = NSAttributedString(), topHeight: CGFloat = 0, points: CGFloat = 60
        for tried in [60, 54, 48, 42, 36] as [CGFloat] {
            points = tried
            let font = UIFont.systemFont(ofSize: points, weight: .heavy)
            top = NSAttributedString(string: line, attributes: [
                .font: font, .foregroundColor: UIColor.white, .paragraphStyle: style,
            ])
            let rows: CGFloat = points > 36 ? 2 : 3
            let most = ceil(font.lineHeight * rows) + 2
            let needed = ceil(top.boundingRect(with: room, options: drawing, context: nil).height)
            topHeight = min(needed, most)
            if needed <= most { break }
        }
        let tail = NSMutableParagraphStyle()
        tail.alignment = .natural
        tail.lineBreakMode = .byTruncatingTail
        let small = UIFont.systemFont(ofSize: 32, weight: .bold)
        let foot = NSAttributedString(string: next, attributes: [
            .font: small, .foregroundColor: UIColor.white, .paragraphStyle: tail,
        ])
        let footHeight = next.isEmpty ? 0 : ceil(small.lineHeight), gap: CGFloat = next.isEmpty ? 0 : 14
        let start = max(12, (size.height - topHeight - gap - footHeight) / 2)

        func drawn(_ text: NSAttributedString, from y: CGFloat, height: CGFloat) -> (CGImage?, CGRect) {
            let whole = CGSize(width: room.width + edge * 2, height: height + edge * 2)
            let format = UIGraphicsImageRendererFormat()
            format.scale = 1
            format.opaque = false
            format.preferredRange = .standard
            let image = UIGraphicsImageRenderer(size: whole, format: format).image { _ in
                text.draw(
                    with: CGRect(x: edge, y: edge, width: room.width, height: height), options: drawing, context: nil
                )
            }.cgImage
            return (image, CGRect(
                x: margin - edge, y: size.height - y - height - edge, width: whole.width, height: whole.height
            ))
        }
        var words = Words(small: 32 / points, rightToLeft: lyricTextIsRightToLeft(line))
        (words.line, words.lineAt) = drawn(top, from: start, height: topHeight)
        if !next.isEmpty { (words.next, words.nextAt) = drawn(foot, from: start + topHeight + gap, height: footHeight) }
        return words
    }

    private static let drawing: NSStringDrawingOptions = [.usesLineFragmentOrigin, .usesFontLeading, .truncatesLastVisibleLine]
    /// How bright the coming line is.
    private static let dim: CGFloat = 0.5

    private func draw() {
        guard let pool else { return }
        var made: CVPixelBuffer?
        CVPixelBufferPoolCreatePixelBuffer(nil, pool, &made)
        guard let buffer = made else { return }
        CVPixelBufferLockBaseAddress(buffer, [])
        let context = CGContext(
            data: CVPixelBufferGetBaseAddress(buffer), width: Self.width, height: Self.height,
            bitsPerComponent: 8, bytesPerRow: CVPixelBufferGetBytesPerRow(buffer),
            space: CGColorSpace(name: CGColorSpace.sRGB)!,
            bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue
        )
        if let context {
            let whole = CGRect(x: 0, y: 0, width: Self.width, height: Self.height)
            context.interpolationQuality = .low
            context.setFillColor(gray: 0.07, alpha: 1)
            context.fill(whole)
            if let backdrop { context.draw(backdrop, in: whole) }
            context.interpolationQuality = .medium
            if let turn {
                Self.paint(turn, at: CACurrentMediaTime(), in: context)
            } else if let words = shown?.words {
                Self.paint(words.line, in: words.lineAt, alpha: 1, on: context)
                Self.paint(words.next, in: words.nextAt, alpha: Self.dim, on: context)
            }
        }
        CVPixelBufferUnlockBaseAddress(buffer, [])
        guard context != nil else { return }
        show(buffer)
    }

    private static func paint(_ image: CGImage?, in rect: CGRect, alpha: CGFloat, on context: CGContext) {
        guard let image, alpha > 0.004 else { return }
        context.setAlpha(min(1, alpha))
        context.draw(image, in: rect)
    }

    private static func paint(_ turn: Turn, at time: CFTimeInterval, in context: CGContext) {
        let x = CGFloat(min(1, max(0, (time - turn.began) / turn.long)))
        // A spring without a bounce: away gently, and slower and slower to rest.
        func spring(_ x: CGFloat) -> CGFloat { 1 - (1 + 7 * x) * exp(-7 * x) }
        let p = spring(x) / spring(1)
        func part(_ from: CGFloat, _ to: CGFloat) -> CGFloat { min(1, max(0, (p - from) / (to - from))) }
        let old = turn.from, new = turn.to

        // Where the coming line's top was, and how far up the lyric moves.
        let start = turn.follows ? old.nextAt.maxY : new.lineAt.maxY - 46
        let rise = new.lineAt.maxY - start
        paint(old.line, in: old.lineAt.offsetBy(dx: 0, dy: rise * p), alpha: 1 - part(0, 0.6), on: context)
        // The sung line has rows where the coming one was cut to a single one,
        // so the two change places while they are the same size.
        let swap = part(0, 0.22)
        paint(old.next, in: old.nextAt.offsetBy(dx: 0, dy: rise * p), alpha: dim * (1 - swap), on: context)

        let scale = turn.follows ? new.small + (1 - new.small) * p : 1
        let size = CGSize(width: new.lineAt.width * scale, height: new.lineAt.height * scale)
        // The letters keep their corner, not the picture with its edge.
        let inset = edge * (1 - scale), top = start + rise * p - inset
        paint(new.line, in: CGRect(
            x: new.rightToLeft ? new.lineAt.maxX - inset - size.width : new.lineAt.minX + inset, y: top - size.height,
            width: size.width, height: size.height
        ), alpha: turn.follows ? swap * (dim + (1 - dim) * p) : part(0.1, 0.8), on: context)
        paint(new.next, in: new.nextAt.offsetBy(dx: 0, dy: -34 * (1 - p)), alpha: dim * part(0.3, 1), on: context)
    }

    private func show(_ buffer: CVPixelBuffer) {
        guard pip != nil else { return }
        var description: CMVideoFormatDescription?
        CMVideoFormatDescriptionCreateForImageBuffer(allocator: nil, imageBuffer: buffer, formatDescriptionOut: &description)
        guard let description else { return }
        var timing = CMSampleTimingInfo(
            duration: .invalid, presentationTimeStamp: layer.controlTimebase.map { CMTimebaseGetTime($0) } ?? .zero,
            decodeTimeStamp: .invalid
        )
        var sample: CMSampleBuffer?
        CMSampleBufferCreateReadyWithImageBuffer(
            allocator: nil, imageBuffer: buffer, formatDescription: description,
            sampleTiming: &timing, sampleBufferOut: &sample
        )
        guard let sample else { return }
        if let attachments = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: true) as? [NSMutableDictionary] {
            attachments.first?[kCMSampleAttachmentKey_DisplayImmediately] = true
        }
        let renderer = layer.sampleBufferRenderer
        if renderer.status == .failed || renderer.requiresFlushToResumeDecoding { renderer.flush() }
        renderer.enqueue(sample)
        frames += 1
        last = buffer
        lastAt = CACurrentMediaTime()
    }

    // MARK: - The window's own controls

    private func reportPlayback() {
        guard let timebase = layer.controlTimebase else { return }
        let playing = player.isPlaying, duration = player.duration
        let position = player.livePosition(at: Date())
        let drift = abs(CMTimebaseGetTime(timebase).seconds - position)
        guard playing != reported.playing || abs(duration - reported.duration) > 0.5 || drift > 0.75 else { return }
        reported = (playing, duration)
        CMTimebaseSetTime(timebase, time: CMTime(seconds: position, preferredTimescale: 600))
        CMTimebaseSetRate(timebase, rate: playing ? Double(player.effectivePlaybackRate) : 0)
        pip?.invalidatePlaybackState()
    }

    private func report(_ what: String) {
        PlaybackDebugLog.shared.record("lyrics window: \(what)", about: player.current?.id)
    }
}

extension LyricsWindowStage: @preconcurrency AVPictureInPictureControllerDelegate {
    func pictureInPictureControllerDidStartPictureInPicture(_ controller: AVPictureInPictureController) {
        active = true
        report("opened")
    }

    func pictureInPictureController(
        _ controller: AVPictureInPictureController, failedToStartPictureInPictureWithError error: any Error
    ) {
        report("did not open: \(error.localizedDescription)")
    }

    /// The button that goes back to the app, not the one that closes.
    func pictureInPictureController(
        _ controller: AVPictureInPictureController,
        restoreUserInterfaceForPictureInPictureStopWithCompletionHandler completionHandler: @escaping (Bool) -> Void
    ) {
        returning = true
        guard !hiding else {
            completionHandler(true)
            return
        }
        PlatformSettings.shared.putString(key: "last_player_screen", value: "LYRICS")
        AppServices.shared.appModel.nowPlayingPresented = true
        completionHandler(true)
    }

    func pictureInPictureControllerWillStopPictureInPicture(_ controller: AVPictureInPictureController) {
        pausing?.cancel()
    }

    func pictureInPictureControllerDidStopPictureInPicture(_ controller: AVPictureInPictureController) {
        active = false
        pausing?.cancel()
        report(returning ? "went back to the app" : "closed")
        // Making room for the song's video is not closing it either.
        if !returning, !VideoPlayback.shared.pictureInPictureActive { closed() }
        returning = false
        hiding = false
    }
}

extension LyricsWindowStage: @preconcurrency AVPictureInPictureSampleBufferPlaybackDelegate {
    func pictureInPictureController(_ pip: AVPictureInPictureController, setPlaying playing: Bool) {
        pausing?.cancel()
        if playing {
            if !player.isPlaying { player.togglePlayPause() }
            return
        }
        // Closing a window can come with a request to pause what it shows. This
        // one shows words: the song goes on without them.
        pausing = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(250))
            guard let self, !Task.isCancelled, self.player.isPlaying else { return }
            self.player.togglePlayPause()
        }
    }

    func pictureInPictureControllerTimeRangeForPlayback(_ pip: AVPictureInPictureController) -> CMTimeRange {
        let duration = player.duration
        guard duration.isFinite, duration > 0 else { return CMTimeRange(start: .negativeInfinity, duration: .positiveInfinity) }
        // The timebase has to stay inside the range, or the controls grey out.
        return CMTimeRange(start: .zero, duration: CMTime(seconds: duration + 1, preferredTimescale: 600))
    }

    func pictureInPictureControllerIsPlaybackPaused(_ pip: AVPictureInPictureController) -> Bool { !player.isPlaying }

    func pictureInPictureController(_ pip: AVPictureInPictureController, didTransitionToRenderSize size: CMVideoDimensions) {}

    func pictureInPictureController(_ pip: AVPictureInPictureController, skipByInterval interval: CMTime, completion: @escaping () -> Void) {
        let target = player.livePosition(at: Date()) + interval.seconds
        player.seek(to: min(max(0, target), max(0, player.duration - 1)))
        completion()
    }
}
#endif
