import AppKit

/// Opens folders, files and web pages in other apps.
enum Openers {
    /// Editors tried, in order, when none is chosen in Settings.
    static let editorBundleIDs = [
        "com.microsoft.VSCode", "com.todesktop.230313mzl4w4u92" /* Cursor */, "dev.zed.Zed",
        "com.exafunction.windsurf", "com.vscodium", "com.microsoft.VSCodeInsiders", "com.sublimetext.4",
        "com.panic.Nova", "com.barebones.bbedit", "com.apple.dt.Xcode",
    ]
    static let terminalBundleID = "com.apple.Terminal"

    static func open(_ url: URL) {
        NSWorkspace.shared.open(url)
    }

    static func revealInFinder(_ url: URL) {
        NSWorkspace.shared.activateFileViewerSelecting([url])
    }

    static func editorURL(settings: AppSettings) -> URL? {
        if let path = settings.editorAppPath { return URL(fileURLWithPath: path) }
        return installedEditor
    }

    /// Looked up once: menus and views ask for the editor on every update.
    private static let installedEditor: URL? = editorBundleIDs.lazy
        .compactMap { NSWorkspace.shared.urlForApplication(withBundleIdentifier: $0) }.first

    static func terminalURL(settings: AppSettings) -> URL? {
        if let path = settings.terminalAppPath { return URL(fileURLWithPath: path) }
        return NSWorkspace.shared.urlForApplication(withBundleIdentifier: terminalBundleID)
    }

    static func openInEditor(_ url: URL, settings: AppSettings) {
        open(url, with: editorURL(settings: settings))
    }

    static func openInTerminal(_ url: URL, settings: AppSettings) {
        open(url, with: terminalURL(settings: settings))
    }

    /// Name of an app without `.app`; "Editor" when there is none.
    static func appName(_ url: URL?) -> String {
        guard let url else { return String(localized: "Editor") }
        if let name = appNames[url.path] { return name }
        // Asks Launch Services, which is slow: menus and views call this on every update.
        let name = FileManager.default.displayName(atPath: url.path).replacingOccurrences(of: ".app", with: "")
        appNames[url.path] = name
        return name
    }

    private static var appNames: [String: String] = [:]

    /// Opens the repository's remote web page, or says why it can't.
    static func openOnWeb(_ repo: RepoModel, app: AppModel) async {
        await repo.loadRemoteInfo()
        if let web = repo.remoteWeb?.url {
            open(web)
        } else {
            app.toast(String(localized: "\(repo.name) has no remote with a web page."), style: .info)
        }
    }

    private static func open(_ url: URL, with app: URL?) {
        guard let app else {
            NSWorkspace.shared.open(url)
            return
        }
        NSWorkspace.shared.open([url], withApplicationAt: app, configuration: NSWorkspace.OpenConfiguration())
    }
}
