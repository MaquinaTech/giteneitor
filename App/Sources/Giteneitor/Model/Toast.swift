import Foundation

struct ToastAction {
    let title: String
    let perform: () -> Void
}

/// A short message over the detail pane. It goes away by itself unless the pointer is over it.
struct Toast: Identifiable {
    enum Style {
        case success
        case info
        case warning
        case error
    }

    let id = UUID()
    let message: String
    let style: Style
    let details: String?
    let action: ToastAction?

    /// How long it stays on screen.
    var duration: Duration {
        if style == .error { return .seconds(8) }
        return action == nil ? .seconds(3) : .seconds(6)
    }
}
