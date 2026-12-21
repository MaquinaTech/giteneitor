use slint_build::{CompilerConfiguration, DefaultTranslationContext};

fn main() {
    let style = if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") { "cupertino" } else { "fluent" };
    let config = CompilerConfiguration::new()
        .with_style(style.to_owned())
        .with_edition((1, 19))
        .with_bundled_translations("lang")
        // The tests find the window's elements with it.
        .with_debug_info(std::env::var("PROFILE").as_deref() == Ok("debug"))
        .with_default_translation_context(DefaultTranslationContext::None);
    slint_build::compile_with_config("ui/app.slint", config).expect("the interface does not compile");
}
