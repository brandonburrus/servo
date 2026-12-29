fn main() {
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        // Naming them makes each one need a permission, so the page can call no others.
        tauri_build::AppManifest::new().commands(&[
            "start",
            "send",
            "close",
            "end",
            "read",
            "write",
            "choose_folder",
            "open_link",
            "reveal",
            "look",
            "quit",
            "browser_open",
            "browser_place",
            "browser_step",
        ]),
    ))
    .expect("the app can be built");
}
