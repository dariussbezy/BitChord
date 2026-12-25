#if os(iOS)
import Foundation

/// Tells iOS that the song it shows belongs to this app.
///
/// iOS works out whose song it is from the name in the app's signature. Signing
/// apps can leave another name there than the one the app is installed under,
/// and the song then belongs to an app that does not exist: the Dynamic Island
/// keeps showing it while BitChord itself is open, and a tap on it opens
/// nothing. Safari has the same problem, as its sound comes from a helper, and
/// names the app outright. This makes the same call. It is not a public one, so
/// nothing happens where it is missing.
enum NowPlayingOwner {
    private typealias LocalOrigin = @convention(c) () -> UnsafeMutableRawPointer?
    private typealias SetParent = @convention(c) (UnsafeMutableRawPointer?, CFString?) -> Void

    private static let calls: (origin: LocalOrigin, setParent: SetParent)? = {
        guard let library = dlopen("/System/Library/PrivateFrameworks/MediaRemote.framework/MediaRemote", RTLD_NOW),
              let origin = dlsym(library, "MRMediaRemoteGetLocalOrigin"),
              let setParent = dlsym(library, "MRMediaRemoteSetParentApplication") else { return nil }
        return (unsafeBitCast(origin, to: LocalOrigin.self), unsafeBitCast(setParent, to: SetParent.self))
    }()

    /// Before each description of the song, as Safari does it.
    static func claim() {
        guard let calls, let app = Bundle.main.bundleIdentifier else { return }
        calls.setParent(calls.origin(), app as CFString)
    }

    /// For the energy report: what the app is called, and what it is signed as.
    static var summary: String {
        "installed as \(Bundle.main.bundleIdentifier ?? "-"), signed as \(signedName ?? "-"), owner call: \(calls != nil)"
    }

    /// The name in the signature, without the team in front of it.
    private static var signedName: String? {
        typealias Create = @convention(c) (CFAllocator?) -> Unmanaged<CFTypeRef>?
        typealias Read = @convention(c) (CFTypeRef, CFString, UnsafeMutableRawPointer?) -> Unmanaged<CFTypeRef>?
        let anywhere = UnsafeMutableRawPointer(bitPattern: -2)
        guard let create = dlsym(anywhere, "SecTaskCreateFromSelf"),
              let read = dlsym(anywhere, "SecTaskCopyValueForEntitlement"),
              let task = unsafeBitCast(create, to: Create.self)(nil)?.takeRetainedValue(),
              let name = unsafeBitCast(read, to: Read.self)(task, "application-identifier" as CFString, nil)?
                  .takeRetainedValue() as? String else { return nil }
        return name.firstIndex(of: ".").map { String(name[name.index(after: $0)...]) } ?? name
    }
}
#endif
