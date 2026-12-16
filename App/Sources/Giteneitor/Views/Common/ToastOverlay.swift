import SwiftUI

struct ToastOverlay: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        VStack(spacing: 8) {
            ForEach(model.toasts) { toast in
                ToastView(toast: toast)
                    .transition(.move(edge: .top).combined(with: .opacity))
            }
        }
        .padding(.top, 12)
        .animation(.spring(duration: 0.3), value: model.toasts.map(\.id))
    }
}

private struct ToastView: View {
    @Environment(AppModel.self) private var model
    let toast: Toast

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: icon)
                .font(.title3)
                .foregroundStyle(tint)
                .symbolRenderingMode(.hierarchical)
                .accessibilityHidden(true)
            Text(toast.message)
                .lineLimit(3)
                .fixedSize(horizontal: false, vertical: true)
            if toast.details != nil {
                Button("Details") { model.showDetails(of: toast) }
                    .buttonStyle(.link)
            }
            if let action = toast.action {
                Button(action.title) {
                    action.perform()
                    model.dismiss(toast)
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
            }
            Button {
                model.dismiss(toast)
            } label: {
                Image(systemName: "xmark")
                    .font(.caption2.weight(.bold))
                    .frame(width: 18, height: 18)
                    .contentShape(Circle())
            }
            .buttonStyle(.plain)
            .foregroundStyle(.secondary)
            .accessibilityLabel("Close")
        }
        .padding(.leading, 14)
        .padding(.trailing, 10)
        .padding(.vertical, 10)
        // Floating over the content: Liquid Glass, as a system notification.
        .glassEffect(.regular, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        .shadow(color: .black.opacity(0.12), radius: 12, y: 4)
        .onHover { model.hold(toast, $0) }
        .frame(maxWidth: 560)
        .padding(.horizontal, 20)
        .accessibilityElement(children: .contain)
    }

    private var icon: String {
        switch toast.style {
        case .success: "checkmark.circle.fill"
        case .info: "info.circle.fill"
        case .warning: "exclamationmark.triangle.fill"
        case .error: "xmark.octagon.fill"
        }
    }

    private var tint: Color {
        switch toast.style {
        case .success: StatusColor.added
        case .info: .accentColor
        case .warning: StatusColor.modified
        case .error: StatusColor.removed
        }
    }
}

struct ErrorDetailsSheet: View {
    @Environment(\.dismiss) private var dismiss
    let details: ErrorDetails

    /// Longer output (a hook that printed a whole build log) is cut: it can be copied whole.
    private static let shownCharacters = 100_000

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Label {
                Text(details.title).font(.headline)
            } icon: {
                Image(systemName: "xmark.octagon.fill").foregroundStyle(StatusColor.removed)
            }
            ScrollView {
                Text(verbatim: shown)
                    .font(.system(.callout, design: .monospaced))
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(10)
            }
            .background(Color(nsColor: .textBackgroundColor), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            .overlay { RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(.separator) }
            HStack {
                Button("Copy") {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(details.details, forType: .string)
                }
                Spacer()
                Button("Close") { dismiss() }
                    .keyboardShortcut(.defaultAction)
            }
        }
        .padding(20)
        .frame(width: 620, height: 420)
        .onExitCommand { dismiss() }
    }

    private var shown: String {
        guard details.details.count > Self.shownCharacters else { return details.details }
        return String(details.details.prefix(Self.shownCharacters)) + "\n…\n"
            + String(localized: "(Cut. Copy shows everything.)")
    }
}
