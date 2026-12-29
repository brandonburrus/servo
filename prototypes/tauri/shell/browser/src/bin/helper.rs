//! What Chromium starts for a page, the graphics card, and the network. It locks itself in before it
//! loads Chromium.

fn main() {
    let args = cef::args::Args::new();
    let mut sandbox = cef::sandbox::Sandbox::new();
    sandbox.initialize(args.as_main_args());
    let own = std::env::current_exe().expect("a program has a path");
    let loader = cef::library_loader::LibraryLoader::new(&own, true);
    assert!(loader.load(), "Chromium is beside the helper");
    let _ = cef::api_hash(cef::sys::CEF_API_VERSION_LAST, 0);
    let code = cef::execute_process(Some(args.as_main_args()), None, std::ptr::null_mut());
    std::process::exit(code.max(0));
}
