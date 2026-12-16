import AppKit
import Darwin
import SwiftUI

/// Diagnostic mode: saves PNG captures of the app's windows without screen-recording permission.
///
/// Environment variables (all optional, read only at launch):
/// - `GITENEITOR_ROOT=/folder`: show only the repositories in that folder. The user's settings and cache are
///   neither read nor written, and the app's `UserDefaults` are put back as they were when the process exits
///   (see `AppModel.persistsSettings`).
/// - `GITENEITOR_SNAPSHOT=/path/base`: after launch, save `base-0.png`, then run each step and save
///   `base-N.png` (plus `base-N-wK.png` for other windows, such as Settings). The app quits at the end.
///   Captures come from the window server, as on screen: Liquid Glass, the sidebar, and the sheets and popovers
///   over the main window are drawn. A process may capture its own windows without screen-recording permission.
///   If the window server can't be used, the views are drawn offscreen instead, which leaves glass blank.
///   Debug builds draw the app as active even when macOS keeps it in the background (a locked screen).
/// - `GITENEITOR_APPEARANCE=light|dark`: the appearance to capture in (default: the system's).
/// - `GITENEITOR_SNAPSHOT_STEPS="step;step;…"`, applied in order:
///   `repo:/path`, `group:name` (select in the sidebar), `deselect`, `file:relative/path`, `sfile:relative/path`
///   (select the unstaged or staged version), `files:a,b` (several unstaged files), `size:800x500` (window
///   size), `appearance:light|dark`, `palette`, `palette-query:text`, `branches`, `branch-query:text`, `merge`,
///   `settings:general|branches|apps` (open Settings on that tab), `menus` (write every menu item and its
///   shortcut to `base-menus.txt`), `sidebar` (a copy of the sidebar in a plain window), `menubar` (a copy of
///   the menu bar panel in a plain window), `toast:success|info|warning|error:message[|details]`, `details`
///   (open the details of the last toast), `stop` (stop the running git command, as the toolbar's Stop button),
///   `sidebar-end` (scroll the sidebar to its last row), `wait:seconds`.
///   Debug builds only (they change repositories or settings): `fontsize:14`, `stage-all`, `unstage-all`,
///   `stage:path`, `commit:message`, `commit-push:message`, `push`, `pull`, `merge-branch:ref`,
///   `resolve-theirs:path`, `continue`, `abort`, `checkout:branch`.
///   A step that starts with `&` runs without waiting for it to finish, to capture what it shows meanwhile
///   (`&push` captures the protected-branch confirmation; `&commit:message` with a slow hook, the Stop button).
/// - `GITENEITOR_TRACE=1`: startup timings on stderr (see `Trace`).
enum DebugSnapshot {
    static func runIfRequested(model: AppModel) {
        let env = ProcessInfo.processInfo.environment
        guard let base = env["GITENEITOR_SNAPSHOT"] else { return }
        let steps = (env["GITENEITOR_SNAPSHOT_STEPS"] ?? "").split(separator: ";").map(String.init)
        if let appearance = env["GITENEITOR_APPEARANCE"] { setAppearance(appearance) }

        Task {
            // The window server only draws windows that are on screen, in their active state when the app is in front.
            #if DEBUG
            drawAsActive()
            #else
            NSApp.activate()
            #endif
            if let window = model.mainWindow, let screen = window.screen ?? NSScreen.main {
                window.setFrameTopLeftPoint(NSPoint(x: screen.visibleFrame.minX + 40, y: screen.visibleFrame.maxY - 40))
                window.makeKeyAndOrderFront(nil)
                // Windows redraw their active look when told that they became key and main.
                NotificationCenter.default.post(name: NSWindow.didBecomeKeyNotification, object: window)
                NotificationCenter.default.post(name: NSWindow.didBecomeMainNotification, object: window)
            }
            try? await Task.sleep(for: .seconds(3))
            focusMainWindow(model)
            try? await Task.sleep(for: .milliseconds(300))
            capture(to: "\(base)-0.png", model: model)
            for (index, step) in steps.enumerated() {
                if step.hasPrefix("&") {
                    let step = String(step.dropFirst())
                    Task { await apply(step, model: model, base: base) }
                } else {
                    await apply(step, model: model, base: base)
                }
                try? await Task.sleep(for: .seconds(2))
                capture(to: "\(base)-\(index + 1).png", model: model)
                reset(model: model)
            }
            NSApp.terminate(nil)
        }
    }

    private static func apply(_ step: String, model: AppModel, base: String) async {
        let repo = model.selectedRepo
        let name = step.split(separator: ":", maxSplits: 1).first.map(String.init) ?? step
        let argument = step.split(separator: ":", maxSplits: 1).dropFirst().first.map(String.init) ?? ""
        switch name {
        case "repo", "group":
            if let selection = SidebarSelection(storageKey: step) { model.selection = selection }
        case "deselect": model.selection = nil
        case "file":
            repo?.selection = [FileSelection(path: argument, staged: false)]
        case "sfile":
            repo?.selection = [FileSelection(path: argument, staged: true)]
        case "files":
            repo?.selection = Set(argument.split(separator: ",").map { FileSelection(path: String($0), staged: false) })
        case "size":
            // size:800x520 resizes the main window (down to its minimum size).
            let parts = argument.split(separator: "x").compactMap { Double($0) }
            if parts.count == 2, let window = model.mainWindow {
                let top = window.frame.maxY
                window.setContentSize(NSSize(width: parts[0], height: parts[1]))
                window.setFrameTopLeftPoint(NSPoint(x: window.frame.minX, y: top))
            }
        case "appearance": setAppearance(argument)
        case "palette": model.isPalettePresented = true
        case "palette-query":
            model.isPalettePresented = true
            try? await Task.sleep(for: .milliseconds(400))
            typeIntoFirstResponder(argument)
        case "branches": model.isBranchPickerPresented = true
        case "branch-query":
            model.isBranchPickerPresented = true
            try? await Task.sleep(for: .seconds(1))
            typeIntoFirstResponder(argument)
        case "merge": model.isMergeSheetPresented = true
        case "settings":
            // settings:branches opens that tab. The app menu's "Settings…" item (⌘,), as the user would open it.
            model.settingsTab = SettingsTab(rawValue: argument) ?? .general
            if let menu = NSApp.mainMenu?.items.first?.submenu,
               let index = menu.items.firstIndex(where: { $0.keyEquivalent == "," }) {
                menu.performActionForItem(at: index)
            }
        case "menus": dumpMenus(to: "\(base)-menus.txt")
        case "sidebar": showCopy(of: SidebarView(), size: NSSize(width: 280, height: 640), model: model)
        case "menubar": showCopy(of: MenuBarView(), size: NSSize(width: 340, height: 420), model: model)
        case "toast":
            // toast:error:Push failed|remote: rejected…
            let parts = argument.split(separator: ":", maxSplits: 1).map(String.init)
            let style: Toast.Style = switch parts.first {
            case "success": .success
            case "warning": .warning
            case "error": .error
            default: .info
            }
            let text = (parts.count > 1 ? parts[1] : argument).split(separator: "|", maxSplits: 1).map(String.init)
            model.toast(text.first ?? "", style: style, details: text.count > 1 ? text[1] : nil)
        case "details":
            if let toast = model.toasts.last { model.showDetails(of: toast) }
        case "stop": repo?.cancelOperation()
        case "sidebar-end": scrollSidebarToEnd(in: model.mainWindow)
        case "wait": try? await Task.sleep(for: .seconds(Double(argument) ?? 1))
        #if DEBUG
        // Steps that change repositories or settings: never in a release build.
        case "fontsize": if let size = Double(argument) { model.settings.codeFontSize = size }
        case "stage-all": await repo?.stageAll()
        case "unstage-all": await repo?.unstageAll()
        case "stage": await repo?.stage([argument])
        case "commit":
            repo?.commitMessage = argument
            await repo?.commit(andPush: false)
        case "commit-push":
            repo?.commitMessage = argument
            await repo?.commit(andPush: true)
        case "push": await repo?.push()
        case "pull": await repo?.pull()
        case "merge-branch": await repo?.merge(argument, fetchFirst: false)
        case "resolve-theirs": await repo?.resolve(argument, using: .theirs)
        case "continue": await repo?.continueOperation()
        case "abort": await repo?.abortOperation()
        case "checkout":
            await repo?.loadBranches()
            if let branch = repo?.branches.first(where: { $0.name == argument }) { await repo?.checkout(branch) }
        #endif
        default:
            FileHandle.standardError.write(Data("[snapshot] unknown step: \(step)\n".utf8))
        }
    }

    /// Scrolls the sidebar (the leftmost list of the window) to its last row.
    private static func scrollSidebarToEnd(in window: NSWindow?) {
        func tables(in view: NSView) -> [NSTableView] {
            (view as? NSTableView).map { [$0] } ?? view.subviews.flatMap(tables)
        }
        guard let content = window?.contentView,
              let sidebar = tables(in: content).min(by: {
                  $0.convert($0.bounds, to: nil).minX < $1.convert($1.bounds, to: nil).minX
              }),
              sidebar.numberOfRows > 0 else { return }
        sidebar.scrollRowToVisible(sidebar.numberOfRows - 1)
    }

    private static func reset(model: AppModel) {
        for window in copies { window.close() }
        copies = []
        // Settings and other windows of their own.
        for window in NSApp.windows where window !== model.mainWindow && window.isVisible
            && window.styleMask.contains(.titled) && window.sheetParent == nil {
            window.close()
        }
        model.isPalettePresented = false
        model.isBranchPickerPresented = false
        model.isMergeSheetPresented = false
        // Toasts stay while their details are open, then go: one fading out would show in the next capture.
        if model.errorDetails != nil {
            for toast in model.toasts { model.dismiss(toast) }
        }
        model.errorDetails = nil
        // An alert shown as a sheet (the protected-branch confirmation) is cancelled.
        if let window = model.mainWindow, let sheet = window.attachedSheet, sheet.contentViewController == nil {
            window.endSheet(sheet, returnCode: .alertSecondButtonReturn)
        }
        focusMainWindow(model)
    }

    /// Key and main again, as after a click, once what was over it is gone.
    private static func focusMainWindow(_ model: AppModel) {
        guard let window = model.mainWindow, window.attachedSheet == nil else { return }
        window.makeKey()
        window.makeMain()
    }

    private static func setAppearance(_ name: String) {
        NSApp.appearance = switch name {
        case "dark": NSAppearance(named: .darkAqua)
        case "light": NSAppearance(named: .aqua)
        default: nil
        }
    }

    /// Types `text` into the focused field of the frontmost window that has one, as the keyboard would.
    private static func typeIntoFirstResponder(_ text: String) {
        guard let responder = NSApp.orderedWindows.lazy.compactMap({ $0.firstResponder as? NSTextView }).first
        else { return }
        responder.insertText(text, replacementRange: responder.selectedRange())
    }

    #if DEBUG
    /// Captures show the app as active even when it can't come to the front (a locked screen, another app in
    /// front): `NSApplication.isActive` answers `true` for the rest of this diagnostic run. Debug builds only.
    private static func drawAsActive() {
        guard !NSApp.isActive,
              let method = class_getInstanceMethod(NSApplication.self, #selector(getter: NSApplication.isActive))
        else { return }
        let alwaysActive: @convention(block) (NSApplication) -> Bool = { _ in true }
        method_setImplementation(method, imp_implementationWithBlock(alwaysActive))
        NotificationCenter.default.post(name: NSApplication.didBecomeActiveNotification, object: NSApp)
    }
    #endif

    /// Every menu item with its shortcut, to check for duplicated or conflicting shortcuts.
    private static func dumpMenus(to path: String) {
        var lines: [String] = []
        func visit(_ menu: NSMenu, _ prefix: String) {
            for item in menu.items where !item.isSeparatorItem {
                var shortcut = ""
                if !item.keyEquivalent.isEmpty {
                    let flags = item.keyEquivalentModifierMask
                    if flags.contains(.control) { shortcut += "⌃" }
                    if flags.contains(.option) { shortcut += "⌥" }
                    if flags.contains(.shift) { shortcut += "⇧" }
                    if flags.contains(.command) { shortcut += "⌘" }
                    shortcut += item.keyEquivalent.unicodeScalars.map { scalar -> String in
                        switch scalar.value {
                        case 0x0D, 0x03: "↩"
                        case 0xF700: "↑"
                        case 0xF701: "↓"
                        default: String(scalar).uppercased()
                        }
                    }.joined()
                }
                lines.append("\(prefix)\(item.title)\t\(shortcut)")
                if let submenu = item.submenu { visit(submenu, prefix + item.title + " > ") }
            }
        }
        if let menu = NSApp.mainMenu { visit(menu, "") }
        try? lines.joined(separator: "\n").write(toFile: path, atomically: true, encoding: .utf8)
    }

    // MARK: - Capture

    /// Saves the main window with what is attached to it (sheets, popovers) to `path`, and every other visible
    /// window of the app to `path-wK.png`.
    private static func capture(to path: String, model: AppModel) {
        let windows = NSApp.windows.filter { $0.isVisible && $0.frame.width > 50 }
        guard let main = model.mainWindow.flatMap({ windows.contains($0) ? $0 : nil })
            ?? windows.max(by: { $0.frame.width * $0.frame.height < $1.frame.width * $1.frame.height })
        else { return }
        // Sheets, child windows and popovers (their windows are not children of the main one).
        let attached = windows.filter { window in
            window !== main && (attachedWindows(of: main).contains(window)
                || String(describing: type(of: window)).contains("Popover"))
        }
        // The window server composites the list front to back.
        let group = Set(([main] + attached).map(ObjectIdentifier.init))
        let ordered = NSApp.orderedWindows.filter { group.contains(ObjectIdentifier($0)) }
        let unordered = ([main] + attached).filter { window in !ordered.contains { $0 === window } }
        let list = attached.filter { window in unordered.contains { $0 === window } } + ordered
            + (ordered.contains { $0 === main } ? [] : [main])
        if let image = windowServerImage(of: list) ?? offscreenImage(of: main) {
            write(image, to: path)
        }
        let others = windows.filter { $0 !== main && !attached.contains($0) }
        for (index, extra) in others.enumerated() {
            if let image = windowServerImage(of: [extra]) ?? offscreenImage(of: extra) {
                write(image, to: path.replacingOccurrences(of: ".png", with: "-w\(index).png"))
            }
        }
    }

    /// Sheets (and their sheets) and child windows such as popovers.
    private static func attachedWindows(of window: NSWindow) -> [NSWindow] {
        var result: [NSWindow] = []
        for child in (window.childWindows ?? []) + [window.attachedSheet].compactMap({ $0 }) where !result.contains(child) {
            result.append(child)
            result += attachedWindows(of: child)
        }
        return result
    }

    private static func write(_ image: CGImage, to path: String) {
        try? NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:])?
            .write(to: URL(fileURLWithPath: path))
    }

    /// `CGWindowListCreateImageFromArray`: the window server's composite of these windows, as on screen. It is
    /// unavailable to Swift in current SDKs (replaced by ScreenCaptureKit, which always needs screen-recording
    /// permission), so it is looked up at run time; `nil` if it is gone.
    private static func windowServerImage(of windows: [NSWindow]) -> CGImage? {
        typealias CreateImage = @convention(c) (CGRect, CFArray, UInt32) -> Unmanaged<CGImage>?
        guard let symbol = dlsym(UnsafeMutableRawPointer(bitPattern: -2), "CGWindowListCreateImageFromArray") else {
            return nil
        }
        let create = unsafeBitCast(symbol, to: CreateImage.self)
        var ids = windows.map { UnsafeRawPointer(bitPattern: UInt($0.windowNumber)) }
        guard let array = CFArrayCreate(nil, &ids, ids.count, nil) else { return nil }
        // kCGWindowImageBoundsIgnoreFraming | kCGWindowImageBestResolution; CGRect.null = the windows' bounds.
        return create(.null, array, (1 << 0) | (1 << 3))?.takeRetainedValue()
    }

    /// The views drawn offscreen: Liquid Glass comes out blank.
    private static func offscreenImage(of window: NSWindow) -> CGImage? {
        guard let view = window.contentView?.superview ?? window.contentView,
              let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds) else { return nil }
        view.cacheDisplay(in: view.bounds, to: rep)
        return rep.cgImage
    }

    /// Opens a copy of a view in an ordinary window, beside the main one.
    private static func showCopy(of view: some View, size: NSSize, model: AppModel) {
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: size), styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: view.environment(model))
        if let main = model.mainWindow {
            window.setFrameTopLeftPoint(NSPoint(x: main.frame.maxX + 20, y: main.frame.maxY))
        }
        window.orderFront(nil)
        copies.append(window)
    }

    private static var copies: [NSWindow] = []
}
