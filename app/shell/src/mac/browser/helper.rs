//! Chromium's other processes: a page, the graphics, the network. Each locks itself in the sandbox before
//! it loads anything of Chromium.

#[cfg(target_os = "macos")]
fn main() {
    let args = cef::args::Args::new();
    let mut sandbox = cef::sandbox::Sandbox::new();
    sandbox.initialize(args.as_main_args());
    let exe = std::env::current_exe().expect("a program knows its path");
    let loader = cef::library_loader::LibraryLoader::new(&exe, true);
    assert!(loader.load(), "Chromium loads");
    let _ = cef::api_hash(cef::sys::CEF_API_VERSION_LAST, 0);
    let code = cef::execute_process(
        Some(args.as_main_args()),
        None::<&mut cef::App>,
        std::ptr::null_mut(),
    );
    std::process::exit(code.max(0));
}

#[cfg(not(target_os = "macos"))]
fn main() {}
