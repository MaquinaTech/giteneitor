import SwiftUI

/// SwiftUI's `State`, under a name that is not a macro.
///
/// In the macOS 27 SDK, `@State` resolves to a macro (`SwiftUICore.State()`) whose compiler plugin,
/// SwiftUIMacros, ships only with Xcode. With just the Command Line Tools that plugin is missing and every
/// `@State` fails to build. A type alias of the property wrapper is never looked up as a macro, so
/// `@ViewLocalState` is the plain property wrapper with every SDK, from 26 (where `@State` is not a macro yet)
/// on. Use it instead of `@State` everywhere in the app.
typealias ViewLocalState<Value> = SwiftUI.State<Value>
