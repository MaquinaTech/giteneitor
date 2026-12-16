# Sourced by the other scripts: sets SDK_ARGS for `swift build` / `swift test`.
#
# The build uses the default SDK: the newest one of the selected developer tools (Xcode or the Command Line
# Tools). Any macOS 26 or later SDK works, and the app still runs on macOS 26. With the macOS 27 SDK and only the
# Command Line Tools, `@State` is a macro whose plugin ships only with Xcode, so the app writes
# `@ViewLocalState` instead (App/Sources/Giteneitor/Support/ViewLocalState.swift).
#
# GITENEITOR_SDK=/path/to/MacOSX.sdk forces an SDK. GITENEITOR_JOBS limits parallel compile jobs.
SDK_ARGS=()
if [[ -n "${GITENEITOR_SDK:-}" ]]; then
    if [[ ! -d "$GITENEITOR_SDK" ]]; then
        echo "GITENEITOR_SDK points at a folder that doesn't exist: $GITENEITOR_SDK" >&2
        exit 1
    fi
    SDK_ARGS=(--sdk "$GITENEITOR_SDK")
else
    if ! xcode-select -p >/dev/null 2>&1 || ! command -v swift >/dev/null 2>&1; then
        echo "The Command Line Tools are not installed. Install them with:" >&2
        echo "    xcode-select --install" >&2
        exit 1
    fi
    SDK_VERSION="$(xcrun --sdk macosx --show-sdk-version 2>/dev/null || true)"
    if [[ -z "$SDK_VERSION" ]]; then
        echo "No macOS SDK was found in the selected developer tools ($(xcode-select -p))." >&2
        echo "Install or update the Command Line Tools (xcode-select --install), select Xcode" >&2
        echo "(sudo xcode-select -s /Applications/Xcode.app), or point GITENEITOR_SDK at an SDK:" >&2
        echo "    GITENEITOR_SDK=/path/to/MacOSX.sdk $0" >&2
        exit 1
    fi
    if (( ${SDK_VERSION%%.*} < 26 )); then
        echo "Giteneitor needs the macOS 26 SDK or later; the selected developer tools have macOS $SDK_VERSION." >&2
        echo "Update the Command Line Tools or Xcode, or point GITENEITOR_SDK at a newer SDK." >&2
        exit 1
    fi
fi
if [[ -n "${GITENEITOR_JOBS:-}" ]]; then
    SDK_ARGS+=(-j "$GITENEITOR_JOBS")
fi
