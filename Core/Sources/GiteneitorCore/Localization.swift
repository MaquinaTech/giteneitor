import Foundation

/// Localized text for user-facing messages. English is the development language; the translations live in
/// `Resources/<language>.lproj/Localizable.strings`.
func localized(_ value: String.LocalizationValue) -> String {
    String(localized: value, bundle: .core)
}

private final class BundleFinder {}

extension Bundle {
    /// The package's resource bundle (`GiteneitorCore_GiteneitorCore.bundle`).
    ///
    /// Looks in the same places as SwiftPM's generated `Bundle.module`, but never crashes: an app that forgot
    /// to copy the bundle into `Contents/Resources` gets English text instead of a `fatalError`.
    static let core: Bundle = {
        let name = "GiteneitorCore_GiteneitorCore.bundle"
        var candidates: [URL?] = []
        #if DEBUG
        if let override = ProcessInfo.processInfo.environment["PACKAGE_RESOURCE_BUNDLE_PATH"] {
            candidates.append(URL(fileURLWithPath: override))
        }
        #endif
        let code = Bundle(for: BundleFinder.self)
        // The app's Contents/Resources, the code's own bundle, and the build folder beside a test bundle (swift build
        // with the native build system puts the resource bundle next to the .xctest, not inside it).
        candidates += [Bundle.main.resourceURL, code.resourceURL, Bundle.main.bundleURL,
                       code.bundleURL.deletingLastPathComponent()]
        for candidate in candidates {
            if let bundle = candidate.flatMap({ Bundle(url: $0.appending(path: name)) }) { return bundle }
        }
        return Bundle.main
    }()
}
