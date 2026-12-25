fn main() {
    let config = slint_build::CompilerConfiguration::new().with_style("cupertino-dark".into());
    slint_build::compile_with_config("ui/app.slint", config).expect("the interface compiles");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        println!("cargo:rerun-if-changed=windows.rc");
        embed_resource::compile("windows.rc", embed_resource::NONE).manifest_required().expect("the icon and manifest");
    }
}
