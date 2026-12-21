fn main() {
    // The updater's key, feed and consent mode are compiled in (src/updates/mod.rs).
    for var in [
        "LAKE_UPDATER_PUBKEY",
        "LAKE_UPDATE_URL",
        "LAKE_UPDATE_CONSENT",
    ] {
        println!("cargo:rerun-if-env-changed={var}");
    }
    tauri_build::build()
}
