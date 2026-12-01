//! Embeds the Windows manifest: the release exe always asks for administrator rights;
//! debug builds and test binaries use `asInvoker`, so `cargo test` and `cargo run`
//! work from a shell without elevation. `XIOX_UI_ADMIN` gives a debug build the release's manifest, to try what
//! depends on the elevation (the tray) on a build CI made.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let admin = std::env::var("PROFILE").as_deref() == Ok("release") || std::env::var_os("XIOX_UI_ADMIN").is_some();
    let manifest = if admin { "xiox-ui.manifest" } else { "xiox-ui.dev.manifest" };
    println!("cargo:rerun-if-env-changed=XIOX_UI_ADMIN");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=xiox-ui.manifest");
    println!("cargo:rerun-if-changed=xiox-ui.dev.manifest");
    println!("cargo:rerun-if-changed=tauri.conf.json");
    println!("cargo:rerun-if-changed=capabilities");
    let windows = tauri_build::WindowsAttributes::new().app_manifest(std::fs::read_to_string(manifest)?);
    tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(windows))?;
    Ok(())
}
