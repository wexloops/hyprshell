fn main() {
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=assets/icon/hyprshell.ico");
        println!("cargo:rerun-if-changed=app.rc");
        // The file's version follows Cargo.toml.
        let v = std::env::var("CARGO_PKG_VERSION").unwrap();
        let macros = [format!("VER_NUM={},0", v.replace('.', ",")), format!("VER_STR=\"{v}\"")];
        embed_resource::compile("app.rc", &macros).manifest_optional().unwrap();
    }
}
