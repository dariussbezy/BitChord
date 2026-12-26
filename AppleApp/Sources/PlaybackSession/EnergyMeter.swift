import Darwin
import Foundation
#if os(iOS)
import MetricKit
#endif
import Observation
#if os(iOS)
import UIKit
#endif

/// What the app has been spending, so a warm phone can be traced to the work
/// behind it.
///
/// iOS tells an app nothing about its share of the battery. What it does tell
/// is how long each of the app's own threads ran, how long the app kept the
/// GPU, and, on some devices, the energy its processor time took. Those are
/// read every ten seconds and kept for an hour along with what was on screen,
/// so the time that made the phone warm is there to look back on.
@MainActor
@Observable
final class EnergyMeter {
    static let shared = EnergyMeter()

    /// The part of the app a thread belongs to, told by the thread's name.
    enum Worker: Int, CaseIterable, Identifiable {
        case interface, audio, analysis, video, network, scripts, other
        var id: Int { rawValue }

        var title: String {
            switch self {
            case .interface: String(localized: "Screen and animations")
            case .audio: String(localized: "Playback")
            case .analysis: String(localized: "Automix models")
            case .video: String(localized: "Video and animated covers")
            case .network: String(localized: "Network")
            case .scripts: String(localized: "YouTube scripts")
            case .other: String(localized: "Background work")
            }
        }

        nonisolated static func of(thread name: String, isMain: Bool) -> Worker {
            if isMain { return .interface }
            let name = name.lowercased()
            func has(_ parts: String...) -> Bool { parts.contains { name.contains($0) } }
            if has("automix", "beat", "onnx", "espresso", "coreml", "rten", "lyric") { return .analysis }
            if has("coremedia", "videotoolbox", "avfoundation") { return .video }
            if has("audio", "remoteio", "mixer", "native-core-output") { return .audio }
            if has("http", "nsurl", "cfnetwork", "cfsocket", "network") { return .network }
            if has("jsc", "javascript", "heap helper", "jit worklist", "webcore") { return .scripts }
            if has("uikit", "render", "swiftui", "caanimation") { return .interface }
            return .other
        }
    }

    /// Where the listener was during a sample.
    enum Place: Int, CaseIterable, Identifiable {
        case background, library, player, lyrics, queue
        var id: Int { rawValue }

        var title: String {
            switch self {
            case .background: String(localized: "Screen off or another app")
            case .library: String(localized: "Browsing")
            case .player: String(localized: "Player")
            case .lyrics: String(localized: "Lyrics")
            case .queue: String(localized: "Up Next")
            }
        }
    }

    struct Sample {
        var date: Date
        var seconds: Double
        /// Processor seconds: more than `seconds` when several cores ran.
        var cpu: Double
        var workers: [Worker: Double]
        var gpu: Double
        var joules: Double
        var place: Place
        /// Seconds the lyric model ran, and those of a song's analysis, which
        /// the system does outside the app and counts to nobody.
        var words: Double
        var songs: Double
        var analyzing: Bool { words + songs > 0.05 }
        /// The battery's level, when the system said.
        var level: Double?
        /// The words were in the Dynamic Island.
        var island: Bool
        var playing: Bool
        var heat: ProcessInfo.ThermalState
        /// What the whole phone sent and received, in megabytes.
        var wifi: Double
        var cellular: Double
        /// From 0 to 1; nil where there is no screen to ask.
        var brightness: Double?
        var charging: Bool
    }

    private(set) var samples: [Sample] = []
    /// The battery's level each time it changed, since it last charged.
    private(set) var battery: [(date: Date, level: Double)] = []

    @ObservationIgnored private var loop: Task<Void, Never>?
    @ObservationIgnored private var last: Reading?
    private static let interval = 10.0
    private static let kept = 360

    func start() {
        guard loop == nil else { return }
        #if os(iOS)
        UIDevice.current.isBatteryMonitoringEnabled = true
        // The system begins to keep count for the app when this is first asked for.
        _ = MXMetricManager.shared
        #endif
        loop = Task { [weak self] in
            while !Task.isCancelled {
                await self?.sample()
                try? await Task.sleep(for: .seconds(Self.interval), tolerance: .seconds(2))
            }
        }
    }

    func clear() {
        samples = []
    }

    private func sample() async {
        let reading = await Task.detached(priority: .utility) { Reading.take() }.value
        noteBattery()
        defer { self.last = reading }
        // A gap means the app was asleep, not that it was idle.
        guard let last, case let seconds = reading.uptime - last.uptime, seconds > 1, seconds < 60 else { return }
        var workers: [Worker: Double] = [:]
        for (id, thread) in reading.threads {
            let spent = thread.seconds - (last.threads[id]?.seconds ?? 0)
            if spent > 0 { workers[thread.worker, default: 0] += spent }
        }
        let cpu = max(0, reading.cpu - last.cpu)
        // Threads that ended in between left their time only in the total.
        let missing = cpu - workers.values.reduce(0, +)
        if missing > 0 { workers[.other, default: 0] += missing }
        let playing = AppServices.shared.controller.isPlaying
        let wifi = Double(reading.wifi &- last.wifi) / 1_000_000
        let cellular = Double(reading.cellular &- last.cellular) / 1_000_000
        let sample = Sample(
            date: Date(), seconds: seconds, cpu: cpu, workers: workers,
            gpu: max(0, reading.gpu - last.gpu), joules: max(0, reading.joules - last.joules), place: place,
            words: max(0, reading.words - last.words), songs: max(0, reading.songs - last.songs),
            level: battery.last?.level, island: island, playing: playing,
            heat: ProcessInfo.processInfo.thermalState, wifi: wifi, cellular: cellular,
            brightness: brightness, charging: charging
        )
        samples.append(sample)
        if samples.count > Self.kept { samples.removeFirst(samples.count - Self.kept) }
    }

    private var island: Bool {
        #if os(iOS)
        LyricProgressTask.shared.shows || LyricActivityController.shared.shows
        #else
        false
        #endif
    }

    private var place: Place {
        #if os(iOS)
        guard UIApplication.shared.applicationState != .background else { return .background }
        #endif
        guard AppServices.shared.appModel.nowPlayingPresented else { return .library }
        switch PlayerPane.restored {
        case .main: return .player
        case .lyrics: return .lyrics
        case .queue: return .queue
        }
    }

    private var brightness: Double? {
        #if os(iOS)
        UIApplication.shared.connectedScenes
            .compactMap { ($0 as? UIWindowScene)?.screen.brightness }.first.map { Double($0) }
        #else
        nil
        #endif
    }

    private var charging: Bool {
        #if os(iOS)
        UIDevice.current.batteryState == .charging || UIDevice.current.batteryState == .full
        #else
        false
        #endif
    }

    private func noteBattery() {
        #if os(iOS)
        let device = UIDevice.current
        guard device.batteryLevel >= 0, device.batteryState == .unplugged else {
            if !battery.isEmpty { battery = [] }
            return
        }
        let level = Double(device.batteryLevel)
        if battery.last?.level != level { battery.append((Date(), level)) }
        #endif
    }

    // MARK: - Summaries

    /// Share of one core over the samples: 1 is a core kept busy throughout.
    func load(where matches: (Sample) -> Bool = { _ in true }) -> Double? {
        let chosen = samples.filter(matches)
        let seconds = chosen.reduce(0) { $0 + $1.seconds }
        guard seconds > 0 else { return nil }
        return chosen.reduce(0) { $0 + $1.cpu } / seconds
    }

    func load(of worker: Worker) -> Double {
        let seconds = samples.reduce(0) { $0 + $1.seconds }
        guard seconds > 0 else { return 0 }
        return samples.reduce(0) { $0 + ($1.workers[worker] ?? 0) } / seconds
    }

    /// Share of the time the app kept the GPU; nil where the system is silent.
    var gpuLoad: Double? {
        let seconds = samples.reduce(0) { $0 + $1.seconds }
        let gpu = samples.reduce(0) { $0 + $1.gpu }
        return seconds > 0 && gpu > 0 ? gpu / seconds : nil
    }

    /// Average power of the app's processor time, in watts; nil where the
    /// system is silent.
    var watts: Double? {
        let seconds = samples.reduce(0) { $0 + $1.seconds }
        let joules = samples.reduce(0) { $0 + $1.joules }
        return seconds > 0 && joules > 0 ? joules / seconds : nil
    }

    /// The whole phone's drain in percent an hour, between the first and the
    /// latest change of level seen. The first point is only where the watch
    /// began, somewhere inside a step, so it takes three.
    var drainPerHour: Double? {
        guard battery.count >= 3, let latest = battery.last else { return nil }
        let first = battery[1]
        let hours = latest.date.timeIntervalSince(first.date) / 3600
        guard hours > 0.01, first.level > latest.level else { return nil }
        return (first.level - latest.level) * 100 / hours
    }

    /// How much the battery fell over the samples that match, and in how long.
    /// Its level comes in steps, so it takes a while to say anything.
    private func drain(where matches: (Sample) -> Bool) -> String {
        var fell = 0.0, seconds = 0.0
        for (before, now) in zip(samples, samples.dropFirst()) where matches(now) {
            seconds += now.seconds
            if let a = before.level, let b = now.level, b < a { fell += a - b }
        }
        return String(format: "-%.0f%% in %.0f min", fell * 100, seconds / 60)
    }

    /// What the system itself counted for the app over the last days, the GPU
    /// included. It hands it over once a day.
    private static var systemCount: [String] {
        #if os(iOS)
        MXMetricManager.shared.pastPayloads.suffix(3).map { day in
            func minutes(_ value: Measurement<UnitDuration>?) -> String {
                value.map { String(format: "%.0f min", $0.converted(to: .minutes).value) } ?? "-"
            }
            let time = day.applicationTimeMetrics
            return "system, \(day.timeStampBegin.formatted(date: .abbreviated, time: .shortened)): "
                + "gpu \(minutes(day.gpuMetrics?.cumulativeGPUTime)), cpu \(minutes(day.cpuMetrics?.cumulativeCPUTime)), "
                + "open \(minutes(time?.cumulativeForegroundTime)), away \(minutes(time?.cumulativeBackgroundTime)), "
                + "away with sound \(minutes(time?.cumulativeBackgroundAudioTime))"
        }
        #else
        []
        #endif
    }

    static func name(_ heat: ProcessInfo.ThermalState) -> String {
        switch heat {
        case .nominal: String(localized: "Normal")
        case .fair: String(localized: "Warm")
        case .serious: String(localized: "Hot")
        case .critical: String(localized: "Very Hot")
        @unknown default: String(localized: "Unknown")
        }
    }

    /// The page as plain text, for sending to someone.
    var report: String {
        func percent(_ value: Double?) -> String { value.map { "\(Int(($0 * 100).rounded()))%" } ?? "-" }
        let controller = AppServices.shared.controller
        let minutes = Int(samples.reduce(0) { $0 + $1.seconds } / 60)
        var out = ["BitChord energy, last \(minutes) min"]
        out.append("system: \(ProcessInfo.processInfo.operatingSystemVersionString)")
        out.append("heat now: \(Self.name(ProcessInfo.processInfo.thermalState)), low power mode: \(ProcessInfo.processInfo.isLowPowerModeEnabled)")
        out.append("cpu: \(percent(load())) of a core, gpu: \(percent(gpuLoad)), cpu power: \(watts.map { String(format: "%.2f W", $0) } ?? "-")")
        out.append("battery drain: \(drainPerHour.map { String(format: "%.0f%%/h, whole phone", $0) } ?? "-")")
        out.append("automix: \(controller.automixEnabled) (\(controller.automixPerformanceMode)), word timing: \(LyricModelFile.wanted)")
        #if os(iOS)
        out.append(NowPlayingOwner.summary)
        #endif
        out.append("")
        for worker in Worker.allCases { out.append("\(worker.title): \(percent(load(of: worker)))") }
        out.append("")
        for place in Place.allCases { out.append("\(place.title): \(percent(load { $0.place == place }))") }
        out.append("")
        out.append("while analyzing songs: \(percent(load { $0.analyzing }))")
        out.append("not analyzing: \(percent(load { !$0.analyzing }))")
        out.append("")
        for (title, matches) in [
            ("playing, screen off or another app", { $0.playing && $0.place == .background }),
            ("playing, app open", { $0.playing && $0.place != .background }),
            ("words in the island", { $0.island }),
        ] as [(String, (Sample) -> Bool)] {
            out.append("\(title): \(percent(load(where: matches))) cpu, battery \(drain(where: matches))")
        }
        let words = samples.reduce(0) { $0 + $1.words }, songs = samples.reduce(0) { $0 + $1.songs }
        out.append(String(format: "models ran: words %.0f s, songs %.0f s", words, songs))
        out.append(contentsOf: Self.systemCount)
        out.append("")
        out.append("time,seconds,cpu%,battery%,place,words s,songs s,island,playing,heat,wifi MB,cellular MB,brightness%,charging")
        let clock = DateFormatter()
        clock.dateFormat = "HH:mm:ss"
        for sample in samples {
            out.append([
                clock.string(from: sample.date), String(format: "%.0f", sample.seconds),
                percent(sample.cpu / sample.seconds), percent(sample.level),
                "\(sample.place)", String(format: "%.1f", sample.words), String(format: "%.1f", sample.songs),
                sample.island ? "yes" : "-", sample.playing ? "yes" : "-", "\(sample.heat.rawValue)",
                String(format: "%.1f", sample.wifi), String(format: "%.1f", sample.cellular),
                percent(sample.brightness), "\(sample.charging)",
            ].joined(separator: ","))
        }
        return out.joined(separator: "\n")
    }
}

/// One look at the process's own counters.
private struct Reading: Sendable {
    struct Thread: Sendable {
        var worker: EnergyMeter.Worker
        var seconds: Double
    }

    var uptime: Double
    var cpu: Double
    var gpu = 0.0
    var joules = 0.0
    /// Bytes in and out since the phone started, by the system's own counters,
    /// which go round at four gigabytes.
    var wifi: UInt32 = 0
    var cellular: UInt32 = 0
    var threads: [UInt64: Thread] = [:]
    var words = ModelWork.lyricSeconds
    var songs = ModelWork.songSeconds

    static func take() -> Reading {
        var reading = Reading(
            uptime: Double(clock_gettime_nsec_np(CLOCK_UPTIME_RAW)) / 1e9,
            cpu: Double(clock_gettime_nsec_np(CLOCK_PROCESS_CPUTIME_ID)) / 1e9
        )
        reading.readPower()
        reading.readThreads()
        reading.readNetwork()
        return reading
    }

    private mutating func readPower() {
        var info = task_power_info_v2_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_power_info_v2_data_t>.size / MemoryLayout<natural_t>.size)
        let result = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                task_info(mach_task_self_, task_flavor_t(TASK_POWER_INFO_V2), $0, &count)
            }
        }
        guard result == KERN_SUCCESS else { return }
        gpu = Double(info.gpu_energy.task_gpu_utilisation) / 1e9
        #if arch(arm64)
        joules = Double(info.task_energy) / 1e9
        #endif
    }

    private mutating func readNetwork() {
        var list: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&list) == 0 else { return }
        defer { freeifaddrs(list) }
        var next = list
        while let item = next {
            next = item.pointee.ifa_next
            guard let address = item.pointee.ifa_addr, Int32(address.pointee.sa_family) == AF_LINK,
                  let data = item.pointee.ifa_data else { continue }
            let name = String(cString: item.pointee.ifa_name)
            let counts = data.assumingMemoryBound(to: if_data.self).pointee
            let bytes = counts.ifi_ibytes &+ counts.ifi_obytes
            if name.hasPrefix("pdp_ip") { cellular = cellular &+ bytes } else if name == "en0" { wifi = bytes }
        }
    }

    private mutating func readThreads() {
        var list: thread_act_array_t?
        var total: mach_msg_type_number_t = 0
        guard task_threads(mach_task_self_, &list, &total) == KERN_SUCCESS, let list else { return }
        defer {
            let bytes = vm_size_t(Int(total) * MemoryLayout<thread_t>.stride)
            vm_deallocate(mach_task_self_, vm_address_t(UInt(bitPattern: list)), bytes)
        }
        for index in 0..<Int(total) {
            let port = list[index]
            defer { mach_port_deallocate(mach_task_self_, port) }

            var ident = thread_identifier_info_data_t()
            var identCount = mach_msg_type_number_t(MemoryLayout<thread_identifier_info_data_t>.size / MemoryLayout<natural_t>.size)
            let identified = withUnsafeMutablePointer(to: &ident) {
                $0.withMemoryRebound(to: integer_t.self, capacity: Int(identCount)) {
                    thread_info(port, thread_flavor_t(THREAD_IDENTIFIER_INFO), $0, &identCount)
                }
            }
            var basic = thread_basic_info_data_t()
            var basicCount = mach_msg_type_number_t(MemoryLayout<thread_basic_info_data_t>.size / MemoryLayout<natural_t>.size)
            let timed = withUnsafeMutablePointer(to: &basic) {
                $0.withMemoryRebound(to: integer_t.self, capacity: Int(basicCount)) {
                    thread_info(port, thread_flavor_t(THREAD_BASIC_INFO), $0, &basicCount)
                }
            }
            guard identified == KERN_SUCCESS, timed == KERN_SUCCESS else { continue }

            var extended = thread_extended_info_data_t()
            var extendedCount = mach_msg_type_number_t(MemoryLayout<thread_extended_info_data_t>.size / MemoryLayout<natural_t>.size)
            let named = withUnsafeMutablePointer(to: &extended) {
                $0.withMemoryRebound(to: integer_t.self, capacity: Int(extendedCount)) {
                    thread_info(port, thread_flavor_t(THREAD_EXTENDED_INFO), $0, &extendedCount)
                }
            }
            let name = named == KERN_SUCCESS
                ? withUnsafeBytes(of: &extended.pth_name) { String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self) }
                : ""
            let seconds = Double(basic.user_time.seconds) + Double(basic.system_time.seconds)
                + Double(basic.user_time.microseconds + basic.system_time.microseconds) / 1e6
            // The first thread of a process is its main one.
            threads[ident.thread_id] = Thread(worker: .of(thread: name, isMain: index == 0), seconds: seconds)
        }
    }
}
