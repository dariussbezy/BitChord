#if os(iOS)
import AVFoundation
import AVKit
import BitChordShared
import CoreMedia
import UIKit

/// The words of the song in a small window that stays up over other apps.
///
/// iOS folds an opened Dynamic Island away as soon as the screen is touched
/// anywhere else, and gives no app a say in it. A Picture in Picture window is
/// what an app may keep on screen, and it can be put anywhere, or be pushed off
/// the edge and pulled back.
///
/// A frame is drawn when the line changes, with a few more to ease from one to
/// the other, and none in between. All of it on the processor: iOS allows no
/// work on the GPU in the background, which is where this mostly runs.
@MainActor
@Observable
final class LyricsWindow {
    static let shared = LyricsWindow()
    private static let settingKey = "lyrics_window"

    static var supported: Bool { AVPictureInPictureController.isPictureInPictureSupported() }

    /// The listener asked for the window. It then also opens by itself when
    /// the app is left while a song plays, until they close it.
    private(set) var on = UserDefaults.standard.bool(forKey: LyricsWindow.settingKey)

    @ObservationIgnored private var stage: LyricsWindowStage?

    func toggle(_ player: PlaybackController) {
        set(!on)
        if on { ready(player, openNow: true) } else { close() }
    }

    /// The player's own quarter-second tick: this adds no timer.
    func tick(_ player: PlaybackController) {
        guard on else { return }
        if let stage {
            stage.tick()
        } else if player.isPlaying, UIApplication.shared.applicationState == .active {
            ready(player, openNow: false)
        }
    }

    private func ready(_ player: PlaybackController, openNow: Bool) {
        guard Self.supported else { return }
        let stage = self.stage ?? LyricsWindowStage(player: player) { [weak self] in
            // Closed with its own button: it does not come back unasked.
            self?.set(false)
            self?.close()
        }
        guard stage.prepare() else { return }
        self.stage = stage
        if openNow { stage.open() }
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

    private static let width = 840, height = 300
    /// How a line gives way to the next: this many frames, at thirty a second.
    private static let easing = 10

    private let player: PlaybackController
    private let closed: () -> Void
    private let holder = Holder()
    private var layer: AVSampleBufferDisplayLayer { holder.layer as! AVSampleBufferDisplayLayer }
    private var pip: AVPictureInPictureController?
    private let reader = SungLineReader()

    private var pool: CVPixelBufferPool?
    private var backdrop: CGImage?
    private var backdropSong: String?
    private var shown: (face: Face, words: CGImage?)?
    private var last: CVPixelBuffer?
    private var lastAt: CFTimeInterval = 0
    private var change: Task<Void, Never>?
    private var soon: Task<Void, Never>?
    private var reported: (playing: Bool, duration: Double) = (false, -1)

    private var active = false
    /// How many frames the layer was given. The system calls the window possible
    /// before there is one, and sizing it for a layer without crashes the app.
    private var frames = 0
    private var pausing: Task<Void, Never>?
    /// Asked to open, and waiting for the system to call it possible.
    private var openBy: CFTimeInterval?
    /// Going back into the app rather than being closed.
    private var returning = false

    init(player: PlaybackController, closed: @escaping () -> Void) {
        self.player = player
        self.closed = closed
        super.init()
        holder.isUserInteractionEnabled = false
        holder.isAccessibilityElement = false
        layer.videoGravity = .resizeAspect
        layer.backgroundColor = CGColor(red: 0, green: 0, blue: 0, alpha: 1)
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

    func open() {
        guard !active else { return }
        openBy = CACurrentMediaTime() + 3
        openWhenPossible()
    }

    private func openWhenPossible() {
        guard let openBy, let pip else { return }
        if frames > 1, pip.isPictureInPicturePossible {
            self.openBy = nil
            pip.startPictureInPicture()
        } else if CACurrentMediaTime() > openBy {
            self.openBy = nil
            report("not possible")
        }
    }

    func finish() {
        change?.cancel()
        soon?.cancel()
        pausing?.cancel()
        change = nil
        soon = nil
        pausing = nil
        openBy = nil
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
        openWhenPossible()
        // Both windows are the app's, and there is room for one.
        let free = !VideoPlayback.shared.pictureInPictureActive
        if let pip, pip.canStartPictureInPictureAutomaticallyFromInline != free {
            pip.canStartPictureInPictureAutomaticallyFromInline = free
        }
        reportPlayback()
        follow()
        // The system can drop what it was showing, above all around a lock.
        let renderer = layer.sampleBufferRenderer
        let lost = renderer.status == .failed || renderer.requiresFlushToResumeDecoding
        if let last, change == nil, lost || frames < 2 || (active && CACurrentMediaTime() - lastAt > 2) { show(last) }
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
        if face != shown?.face { turn(to: face) }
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

    /// The old line up and out, the new one up and in.
    private func turn(to face: Face) {
        let old = shown?.words
        let new = Self.words(line: face.line, next: face.next)
        shown = (face, new)
        change?.cancel()
        change = nil
        guard active, pip?.isPictureInPictureSuspended == false, old != nil, !UIAccessibility.isReduceMotionEnabled else {
            draw(from: nil, to: new, at: 1)
            return
        }
        change = Task { [weak self] in
            for step in 1...Self.easing {
                guard let self, !Task.isCancelled else { return }
                let t = CGFloat(step) / CGFloat(Self.easing)
                self.draw(from: old, to: new, at: 1 - (1 - t) * (1 - t) * (1 - t))
                if step < Self.easing { try? await Task.sleep(for: .milliseconds(33)) }
            }
            guard let self, !Task.isCancelled else { return }
            self.change = nil
        }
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
            if self.change == nil { self.draw(from: nil, to: self.shown?.words, at: 1) }
        }
    }

    // MARK: - Drawing

    /// Both lines as one picture, as large as fits.
    private static func words(line: String, next: String) -> CGImage? {
        let size = CGSize(width: width, height: height), margin: CGFloat = 34
        let room = CGSize(width: size.width - margin * 2, height: 2000)
        let style = NSMutableParagraphStyle()
        style.alignment = .natural
        style.lineBreakMode = .byWordWrapping
        let options: NSStringDrawingOptions = [.usesLineFragmentOrigin, .usesFontLeading, .truncatesLastVisibleLine]

        var top = NSAttributedString(), topHeight: CGFloat = 0
        for points in [60, 54, 48, 42, 36] as [CGFloat] {
            let font = UIFont.systemFont(ofSize: points, weight: .heavy)
            top = NSAttributedString(string: line, attributes: [
                .font: font, .foregroundColor: UIColor.white, .paragraphStyle: style,
            ])
            let rows: CGFloat = points > 36 ? 2 : 3
            let most = ceil(font.lineHeight * rows) + 2
            let needed = ceil(top.boundingRect(with: room, options: options, context: nil).height)
            topHeight = min(needed, most)
            if needed <= most { break }
        }
        let tail = NSMutableParagraphStyle()
        tail.alignment = .natural
        tail.lineBreakMode = .byTruncatingTail
        let small = UIFont.systemFont(ofSize: 32, weight: .bold)
        let foot = NSAttributedString(string: next, attributes: [
            .font: small, .foregroundColor: UIColor.white.withAlphaComponent(0.5), .paragraphStyle: tail,
        ])
        let footHeight = next.isEmpty ? 0 : ceil(small.lineHeight), gap: CGFloat = next.isEmpty ? 0 : 14
        let start = max(12, (size.height - topHeight - gap - footHeight) / 2)

        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        format.opaque = false
        return UIGraphicsImageRenderer(size: size, format: format).image { _ in
            top.draw(with: CGRect(x: margin, y: start, width: room.width, height: topHeight), options: options, context: nil)
            foot.draw(
                with: CGRect(x: margin, y: start + topHeight + gap, width: room.width, height: footHeight),
                options: options, context: nil
            )
        }.cgImage
    }

    private func draw(from old: CGImage?, to new: CGImage?, at progress: CGFloat) {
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
            // This context counts up from its foot.
            if let old, progress < 1 {
                context.setAlpha(1 - progress)
                context.draw(old, in: whole.offsetBy(dx: 0, dy: 26 * progress))
            }
            if let new {
                context.setAlpha(progress)
                context.draw(new, in: whole.offsetBy(dx: 0, dy: -26 * (1 - progress)))
            }
        }
        CVPixelBufferUnlockBaseAddress(buffer, [])
        guard context != nil else { return }
        show(buffer)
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
