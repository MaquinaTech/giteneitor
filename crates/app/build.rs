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

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        // The AppImage brings some libraries there. This kind of path also counts for the ones that they need.
        println!("cargo:rustc-link-arg-bins=-Wl,--disable-new-dtags,-rpath,$ORIGIN/../lib/giteneitor");
    }
    #[cfg(windows)]
    describe_executable();
}

/// The icon, the name in the task manager and what Windows has to know about the app.
#[cfg(windows)]
fn describe_executable() {
    let mut resource = winresource::WindowsResource::new();
    resource.set_icon("../../packaging/icons/giteneitor.ico");
    resource.set("ProductName", "Giteneitor").set("FileDescription", "Giteneitor");
    resource.set_manifest_file("../../packaging/windows/giteneitor.manifest");
    resource.compile().expect("the resources do not compile");
    println!("cargo:rerun-if-changed=../../packaging");
}
