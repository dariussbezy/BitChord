import Foundation

/// The GitHub repository this version is published from: its releases are the
/// updates the app offers, and its site is where signing apps get them.
///
/// Moving the project is changing `owner` and `name`, here, in
/// `scripts/build-install-site.py` and in `AppleApp/project.yml` (`SUFeedURL`).
enum HomeRepository {
    static let owner = "dariussbezy"
    static let name = "BitChord-Enhanced"

    static let path = "/\(owner)/\(name)"
    static let page = "https://github.com\(path)"
    static let api = "https://api.github.com/repos\(path)"
    static let site = "https://\(owner).github.io/\(name)/"
    static let raw = "https://raw.githubusercontent.com\(path)/main/"
}
