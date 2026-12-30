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
            "choose_save",
            "choose_files",
            "copied_files",
            "open_link",
            "reveal",
            "edit",
            "look",
            "prefer",
            "fonts",
            "open_settings",
            "settings_changed",
            "show",
            "notifying",
            "allow_notices",
            "notify",
            "withdraw",
            "notice_settings",
            "quit",
            "browser_start",
            "browser_open",
            "browser_send",
            "browser_place",
            "browser_close",
        ]),
    ))
    .expect("the app can be built");
}
