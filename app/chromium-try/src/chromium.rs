//! Chromium as views of the app's window, driven by its developer protocol in this process.

use std::{cell::RefCell, collections::HashMap, path::PathBuf};

use cef::*;
use serde_json::{Value as Json, json};

use crate::{pump, say};

/// What Chromium would ask Google for by itself, switched off.
const QUIET_SWITCHES: &[&str] = &[
    "disable-background-networking",
    "disable-component-update",
    "disable-domain-reliability",
    "disable-sync",
    "disable-default-apps",
    "disable-breakpad",
    "disable-field-trial-config",
    "disable-client-side-phishing-detection",
    "no-pings",
    "no-default-browser-check",
    "no-first-run",
    "metrics-recording-only",
];
const QUIET_FEATURES: &str = "OptimizationHints,OptimizationGuideModelDownloading,MediaRouter,\
    Translate,AutofillServerCommunication,InterestFeedContentSuggestions,\
    CertificateTransparencyComponentUpdater,DialMediaRouteProvider,NetworkTimeServiceQuerying,\
    SegmentationPlatform,PushMessaging,AsyncDns,\
    AimEnabled,AimServerEligibilityEnabled,AimServerRequestOnStartupEnabled,\
    AimServerRequestOnIdentityChangeEnabled,AimUrlNavigationFetchEnabled,\
    TranslateRankerQuery,TranslateRankerEnforcement,WebRtcHideLocalIpsWithMdns";
fn quiet_preferences() -> Vec<(&'static str, Json)> {
    let off = [
        "safebrowsing.enabled",
        "safebrowsing.enhanced",
        "safebrowsing.scout_reporting_enabled",
        "browser.enable_spellchecking",
        "spellcheck.use_spelling_service",
        "credentials_enable_service",
        "profile.password_manager_leak_detection",
        "autofill.profile_enabled",
        "autofill.credit_card_enabled",
        "translate.enabled",
        "alternate_error_pages.enabled",
        "search.suggest_enabled",
        "signin.allowed",
        "signin.allowed_on_next_startup",
        "privacy_sandbox.m1.topics_enabled",
        "privacy_sandbox.m1.fledge_enabled",
        "privacy_sandbox.m1.ad_measurement_enabled",
    ];
    let mut all: Vec<_> = off.into_iter().map(|name| (name, json!(false))).collect();
    all.push(("net.network_prediction_options", json!(2)));
    all.push(("webrtc.ip_handling_policy", json!("disable_non_proxied_udp")));
    all
}

/// Where things are and what is wanted, from the first `start` line.
#[derive(Clone)]
pub struct Start {
    /// The folder that holds `Contents/Frameworks` with Chromium in it.
    pub bundle: PathBuf,
    /// Tell Chromium that this folder is the app, which its sandbox then lets a page's process read.
    pub as_main_bundle: bool,
    pub data: PathBuf,
    pub proxy: String,
    pub quiet: bool,
    pub net_log: Option<PathBuf>,
    /// Take Chromium out of memory at the end, as the package does by itself.
    pub unload: bool,
}

struct Tab {
    browser: Browser,
    _registration: Option<Registration>,
}

thread_local! {
    static LOADER: RefCell<Option<library_loader::LibraryLoader>> = const { RefCell::new(None) };
    static RUNNING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static TABS: RefCell<HashMap<String, Tab>> = RefCell::new(HashMap::new());
    static CONTEXTS: RefCell<HashMap<String, RequestContext>> = RefCell::new(HashMap::new());
}

wrap_browser_process_handler! {
    struct Process {}
    impl BrowserProcessHandler {
        fn on_context_initialized(&self) {
            say(json!({ "event": "ready" }));
        }
        fn on_schedule_message_pump_work(&self, delay_ms: i64) {
            pump::schedule(delay_ms);
        }
    }
}

wrap_app! {
    struct TryApp { start: Start }
    impl App {
        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(Process::new())
        }
        fn on_before_command_line_processing(
            &self,
            process_type: Option<&CefString>,
            command_line: Option<&mut CommandLine>,
        ) {
            let Some(line) = command_line else { return };
            if process_type.is_some_and(|kind| !kind.to_string().is_empty()) {
                return;
            }
            let set = |name: &str, value: &str| {
                line.append_switch_with_value(Some(&name.into()), Some(&value.into()));
            };
            // No question about the keychain in a prototype.
            line.append_switch(Some(&"use-mock-keychain".into()));
            // One proxy for everything, Chromium's own requests included, from the first moment on.
            // It knows a profile by its password. A preference for each profile loses against this.
            set("proxy-server", &self.start.proxy);
            set("proxy-bypass-list", "<-loopback>");
            // Or Chrome's own window asks for the proxy's password, and `auth_credentials` is not called.
            line.append_switch(Some(&"disable-chrome-login-prompt".into()));
            if let Some(path) = &self.start.net_log {
                set("log-net-log", &path.to_string_lossy());
            }
            if self.start.quiet {
                for name in QUIET_SWITCHES {
                    line.append_switch(Some(&(*name).into()));
                }
                // The proxy looks names up. Chromium itself has no reason to, and WebRTC would.
                set("host-resolver-rules", "MAP * ~NOTFOUND , EXCLUDE 127.0.0.1");
                set("force-webrtc-ip-handling-policy", "disable_non_proxied_udp");
                // A second value would replace the one CEF has set, which it needs.
                let name = CefString::from("disable-features");
                let before = CefString::from(&line.switch_value(Some(&name))).to_string();
                line.remove_switch(Some(&name));
                let all = format!("{before},{QUIET_FEATURES}");
                line.append_switch_with_value(Some(&name), Some(&all.trim_start_matches(',').into()));
            }
        }
    }
}

pub fn start(start: Start) {
    let began = std::time::Instant::now();
    // The loader goes from `MacOS` to `Frameworks`, so that folder has to be there.
    let loader =
        library_loader::LibraryLoader::new(&start.bundle.join("Contents/MacOS/any"), false);
    let loaded = loader.load();
    say(json!({ "event": "loaded", "ok": loaded, "ms": began.elapsed().as_millis() as u64 }));
    if !loaded {
        return;
    }
    if start.unload {
        LOADER.set(Some(loader));
    } else {
        // Dropping it takes Chromium out of the process while things of it are still in use.
        std::mem::forget(loader);
    }
    RUNNING.set(true);
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);
    let args = args::Args::new();
    let mut app = TryApp::new(start.clone());
    let frameworks = start.bundle.join("Contents/Frameworks");
    let path = |path: PathBuf| CefString::from(path.to_string_lossy().as_ref());
    let settings = Settings {
        browser_subprocess_path: path(
            frameworks.join("Chromium Try Helper.app/Contents/MacOS/Chromium Try Helper"),
        ),
        framework_dir_path: path(frameworks.join("Chromium Embedded Framework.framework")),
        main_bundle_path: if start.as_main_bundle {
            path(start.bundle.clone())
        } else {
            CefString::default()
        },
        external_message_pump: 1,
        command_line_args_disabled: 1,
        root_cache_path: path(start.data.clone()),
        log_file: path(start.data.join("cef.log")),
        log_severity: LogSeverity::INFO,
        ..Default::default()
    };
    let ok = initialize(Some(args.as_main_args()), Some(&settings), Some(&mut app), std::ptr::null_mut());
    if start.quiet && let Some(all) = preference_manager_get_global() {
        prefer(&all, "dns_over_https.mode", &json!("off"));
    }
    say(json!({
        "event": "initialized", "ok": ok == 1, "ms": began.elapsed().as_millis() as u64,
        "class": crate::nsapp::class_now(),
    }));
    pump::schedule(0);
}

fn to_cef(value: &Json) -> Value {
    let made = value_create().expect("a value");
    match value {
        Json::Bool(it) => made.set_bool((*it).into()),
        Json::Number(it) => made.set_int(it.as_i64().unwrap_or(0) as i32),
        Json::String(it) => made.set_string(Some(&it.as_str().into())),
        Json::Object(entries) => {
            let mut all = dictionary_value_create().expect("a dictionary");
            for (name, entry) in entries {
                all.set_value(Some(&name.as_str().into()), Some(&mut to_cef(entry)));
            }
            made.set_dictionary(Some(&mut all))
        }
        _ => made.set_null(),
    };
    made
}

fn prefer(context: &impl ImplPreferenceManager, name: &str, value: &Json) {
    let mut error = CefString::from("");
    let name_ = CefString::from(name);
    let can = context.can_set_preference(Some(&name_)) == 1;
    let set = can
        && context.set_preference(Some(&name_), Some(&mut to_cef(value)), Some(&mut error)) == 1;
    if !set {
        say(json!({ "event": "refused_preference", "name": name, "known": can, "error": error.to_string() }));
    }
}

/// A tab, with the profile it belongs to.
#[derive(Clone)]
pub struct Open {
    pub tab: String,
    pub address: String,
    pub profile: String,
    pub password: String,
    pub quiet: bool,
    pub data: PathBuf,
    /// The window's view, as a number, so that this can be kept until the profile is there.
    pub parent: usize,
    pub bounds: [i32; 4],
}

wrap_request_context_handler! {
    struct Ready { open: Open }
    impl RequestContextHandler {
        fn on_request_context_initialized(&self, request_context: Option<&mut RequestContext>) {
            let Some(context) = request_context else { return };
            if self.open.quiet {
                for (name, value) in quiet_preferences() {
                    prefer(context, name, &value);
                }
            }
            CONTEXTS.with_borrow_mut(|all| all.insert(self.open.profile.clone(), context.clone()));
            make(&self.open, context);
        }
    }
}

pub fn open(open: Open) {
    let known = CONTEXTS.with_borrow(|all| all.get(&open.profile).cloned());
    if let Some(mut context) = known {
        return make(&open, &mut context);
    }
    let folder = open.data.join(&open.profile);
    let settings = RequestContextSettings {
        cache_path: folder.to_string_lossy().as_ref().into(),
        ..Default::default()
    };
    let mut handler = Ready::new(open.clone());
    // Kept, or the profile would be gone before it is ready.
    if let Some(context) = request_context_create_context(Some(&settings), Some(&mut handler)) {
        CONTEXTS.with_borrow_mut(|all| all.insert(format!("{} (starting)", open.profile), context));
    }
}

fn make(open: &Open, context: &mut RequestContext) {
    let [x, y, width, height] = open.bounds;
    let info = WindowInfo {
        runtime_style: RuntimeStyle::ALLOY,
        ..WindowInfo::default().set_as_child(open.parent as *mut _, &Rect { x, y, width, height })
    };
    let mut client = TabClient::new(open.tab.clone(), open.password.clone());
    let browser = browser_host_create_browser_sync(
        Some(&info), Some(&mut client), Some(&open.address.as_str().into()),
        Some(&BrowserSettings::default()), None, Some(context),
    );
    let Some(browser) = browser else {
        return say(json!({ "event": "no_tab", "tab": open.tab }));
    };
    let mut observer = Watch::new(open.tab.clone());
    let registration =
        browser.host().and_then(|host| host.add_dev_tools_message_observer(Some(&mut observer)));
    TABS.with_borrow_mut(|all| {
        all.insert(open.tab.clone(), Tab { browser, _registration: registration })
    });
    say(json!({ "event": "opened", "tab": open.tab }));
}

/// One line of Chromium's developer protocol to a tab.
pub fn tell(tab: &str, message: &Json) {
    let host = TABS.with_borrow(|all| all.get(tab).and_then(|tab| tab.browser.host()));
    let sent = host.is_some_and(|host| {
        host.send_dev_tools_message(Some(message.to_string().as_bytes())) == 1
    });
    if !sent {
        say(json!({ "event": "not_sent", "tab": tab, "message": message }));
    }
}

/// The view of a tab, to move or hide it.
pub fn view(tab: &str) -> Option<usize> {
    let host = TABS.with_borrow(|all| all.get(tab).and_then(|tab| tab.browser.host()))?;
    Some(host.window_handle() as usize)
}

pub fn close(tab: &str) {
    let gone = TABS.with_borrow_mut(|all| all.remove(tab));
    if let Some(host) = gone.and_then(|tab| tab.browser.host()) {
        host.close_browser(1);
    }
}

pub fn stop() {
    if !RUNNING.replace(false) {
        return;
    }
    let names: Vec<_> = TABS.with_borrow(|all| all.keys().cloned().collect());
    // AppKit keeps a view that was taken out until the pool around it ends. The pool that is there
    // ends after Chromium, and a view of Chromium's that goes after it takes the app down.
    objc2::rc::autoreleasepool(|_| {
        for name in names {
            close(&name);
        }
        CONTEXTS.take();
    });
    // Views close over a few turns of Chromium's loop.
    for _ in 0..50 {
        objc2::rc::autoreleasepool(|_| do_message_loop_work());
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    pump::stop();
    shutdown();
    say(json!({ "event": "stopped" }));
}

wrap_dev_tools_message_observer! {
    struct Watch { tab: String }
    impl DevToolsMessageObserver {
        fn on_dev_tools_message(&self, _u1: Option<&mut Browser>, message: Option<&[u8]>) -> std::os::raw::c_int {
            if let Some(message) = message.and_then(|it| serde_json::from_slice::<Json>(it).ok()) {
                say(json!({ "tab": self.tab, "message": message }));
            }
            1
        }
    }
}

wrap_client! {
    struct TabClient { tab: String, password: String }
    impl Client {
        fn request_handler(&self) -> Option<RequestHandler> {
            Some(Requests::new(self.tab.clone(), self.password.clone()))
        }
        fn load_handler(&self) -> Option<LoadHandler> {
            Some(Loads::new(self.tab.clone()))
        }
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(Life::new(self.tab.clone()))
        }
    }
}

wrap_life_span_handler! {
    struct Life { tab: String }
    impl LifeSpanHandler {
        /// Without this, Chromium closes the window that its view is in, which is the whole app.
        fn do_close(&self, browser: Option<&mut Browser>) -> std::os::raw::c_int {
            if let Some(host) = browser.and_then(|browser| browser.host()) {
                crate::remove(host.window_handle() as usize);
            }
            1
        }
        fn on_before_close(&self, _u2: Option<&mut Browser>) {
            say(json!({ "event": "closed", "tab": self.tab }));
        }
    }
}

wrap_load_handler! {
    struct Loads { tab: String }
    impl LoadHandler {
        fn on_load_end(&self, _u3: Option<&mut Browser>, frame: Option<&mut Frame>, status: std::os::raw::c_int) {
            if let Some(frame) = frame.filter(|frame| frame.is_main() == 1) {
                let address = CefString::from(&frame.url()).to_string();
                say(json!({ "event": "loaded_page", "tab": self.tab, "status": status, "address": address }));
            }
        }
        fn on_load_error(
            &self, _u4: Option<&mut Browser>, _u5: Option<&mut Frame>, _u6: Errorcode,
            text: Option<&CefString>, address: Option<&CefString>,
        ) {
            say(json!({
                "event": "load_error", "tab": self.tab, "error": text.map(ToString::to_string),
                "address": address.map(ToString::to_string),
            }));
        }
    }
}

wrap_request_handler! {
    struct Requests { tab: String, password: String }
    impl RequestHandler {
        fn auth_credentials(
            &self, _u7: Option<&mut Browser>, _u8: Option<&CefString>, is_proxy: std::os::raw::c_int,
            _u9: Option<&CefString>, _u10: std::os::raw::c_int, _u11: Option<&CefString>,
            _u12: Option<&CefString>, callback: Option<&mut AuthCallback>,
        ) -> std::os::raw::c_int {
            if is_proxy != 1 {
                return 0;
            }
            if let Some(callback) = callback {
                callback.cont(Some(&"servo".into()), Some(&self.password.as_str().into()));
            }
            1
        }
        fn on_render_process_terminated(
            &self, _u13: Option<&mut Browser>, status: TerminationStatus, code: std::os::raw::c_int,
            text: Option<&CefString>,
        ) {
            say(json!({
                "event": "page_gone", "tab": self.tab, "status": format!("{status:?}"), "code": code,
                "text": text.map(ToString::to_string),
            }));
        }
    }
}
