//! Chromium itself, through CEF. All of it is on the main thread.

use super::{Open, Told, downloads, pump, quiet};
use cef::{
    App, AuthCallback, Browser, BrowserProcessHandler, BrowserSettings, CefString, Client,
    CommandLine, DevToolsMessageObserver, DictionaryValue, DownloadHandler, Frame, ImplApp,
    ImplAuthCallback, ImplBrowser, ImplBrowserHost, ImplBrowserProcessHandler, ImplClient,
    ImplCommandLine, ImplDevToolsMessageObserver, ImplLifeSpanHandler, ImplPermissionHandler,
    ImplPreferenceManager, ImplRequestContextHandler, ImplRequestHandler, ImplValue,
    LifeSpanHandler, LogSeverity, MediaAccessCallback, PermissionHandler, PermissionPromptCallback,
    PopupFeatures, Rect, Registration, RequestContext, RequestContextHandler,
    RequestContextSettings, RequestHandler, RuntimeStyle, Settings, TerminationStatus, WindowInfo,
    WindowOpenDisposition, WrapApp, WrapBrowserProcessHandler, WrapClient,
    WrapDevToolsMessageObserver, WrapLifeSpanHandler, WrapPermissionHandler,
    WrapRequestContextHandler, WrapRequestHandler, rc::Rc, wrap_app, wrap_browser_process_handler,
    wrap_client, wrap_dev_tools_message_observer, wrap_life_span_handler, wrap_permission_handler,
    wrap_request_context_handler, wrap_request_handler,
};
use serde_json::Value as Json;
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    os::raw::c_int,
    path::{Path, PathBuf},
    time::Duration,
};
use tauri::ipc::Channel;

struct Tab {
    browser: Browser,
    /// The number of its view.
    view: usize,
    _hears: Option<Registration>,
}

thread_local! {
    static IS_RUNNING: Cell<bool> = const { Cell::new(false) };
    static DATA: RefCell<PathBuf> = RefCell::default();
    static HEARD: RefCell<Option<Channel<Told>>> = const { RefCell::new(None) };
    static TABS: RefCell<HashMap<String, Tab>> = RefCell::default();
    static PROFILES: RefCell<HashMap<String, RequestContext>> = RefCell::default();
    /// The tabs that wait for their profile.
    static WAITING: RefCell<HashMap<String, Vec<(Open, usize)>>> = RefCell::default();
}

pub fn is_running() -> bool {
    IS_RUNNING.get()
}

pub fn tell(it: Told) {
    HEARD.with_borrow(|heard| heard.as_ref().map(|heard| heard.send(it)));
}

pub fn tab_of(view: usize) -> Option<String> {
    TABS.with_borrow(|all| {
        let (name, _) = all.iter().find(|(_, it)| it.view == view)?;
        Some(name.clone())
    })
}

pub fn view_of(tab: &str) -> Option<usize> {
    TABS.with_borrow(|all| all.get(tab).map(|it| it.view))
}

fn text(of: Option<&CefString>) -> String {
    of.map(ToString::to_string).unwrap_or_default()
}

wrap_browser_process_handler! {
    struct Process {}
    impl BrowserProcessHandler {
        fn on_schedule_message_pump_work(&self, delay: i64) {
            pump::schedule(delay);
        }
    }
}

wrap_app! {
    struct Ours { proxy: String }
    impl App {
        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(Process::new())
        }
        fn on_before_command_line_processing(
            &self,
            process: Option<&CefString>,
            line: Option<&mut CommandLine>,
        ) {
            let Some(line) = line.filter(|_| text(process).is_empty()) else { return };
            let set = |name: &str, value: &str| {
                line.append_switch_with_value(Some(&name.into()), Some(&value.into()));
            };
            // One proxy for everything, Chromium's own requests included, from the first moment on. It
            // knows a profile by its password. A preference of a profile loses against this.
            set("proxy-server", &self.proxy);
            set("proxy-bypass-list", "<-loopback>");
            // The proxy looks names up. Chromium itself has no reason to.
            set("host-resolver-rules", "MAP * ~NOTFOUND , EXCLUDE 127.0.0.1");
            set("force-webrtc-ip-handling-policy", "disable_non_proxied_udp");
            for name in quiet::SWITCHES {
                line.append_switch(Some(&(*name).into()));
            }
            for (name, value) in quiet::VALUES {
                set(name, value);
            }
            // Or a window of Chrome's own asks for the proxy's password, and the app is never asked.
            line.append_switch(Some(&"disable-chrome-login-prompt".into()));
            // A second value would replace the one that CEF has set and needs.
            let name = CefString::from("disable-features");
            let before = CefString::from(&line.switch_value(Some(&name))).to_string();
            line.remove_switch(Some(&name));
            let own = quiet::FEATURES.join(",");
            let all = if before.is_empty() { own } else { format!("{before},{own}") };
            line.append_switch_with_value(Some(&name), Some(&all.as_str().into()));
        }
    }
}

thread_local! { static TRY: Cell<Option<std::time::Instant>> = const { Cell::new(None) }; }
fn lap(what: &str) {
    let at = TRY.get().get_or_insert_with(std::time::Instant::now).to_owned();
    TRY.set(Some(at));
    eprintln!("TRY {what} {} ms", at.elapsed().as_millis());
}

/// Load Chromium and start it. A second call only changes who hears of it.
pub fn start(data: &Path, proxy: &str, heard: Channel<Told>) -> Result<(), String> {
    HEARD.set(Some(heard));
    if is_running() {
        // The page was loaded again, and what it had open is not known to it any more.
        close_all();
        return Ok(());
    }
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let frameworks = exe
        .ancestors()
        .nth(2)
        .ok_or("the app has no folder")?
        .join("Frameworks");
    let framework = frameworks.join("Chromium Embedded Framework.framework");
    if !framework.is_dir() {
        return Err("This build of the app has no browser".into());
    }
    lap("start");
    std::fs::create_dir_all(data).map_err(|error| error.to_string())?;
    downloads::start(data)?;
    let loader = cef::library_loader::LibraryLoader::new(&exe, false);
    if !loader.load() {
        return Err("The browser could not be loaded".into());
    }
    lap("loaded");
    // Dropping it takes Chromium out of the process while things of it are still in use.
    std::mem::forget(loader);
    let _ = cef::api_hash(cef::sys::CEF_API_VERSION_LAST, 0);
    let path = |path: PathBuf| CefString::from(path.to_string_lossy().as_ref());
    let settings = Settings {
        browser_subprocess_path: path(
            frameworks.join("Servo Helper.app/Contents/MacOS/Servo Helper"),
        ),
        framework_dir_path: path(framework),
        external_message_pump: 1,
        command_line_args_disabled: 1,
        root_cache_path: path(data.to_owned()),
        log_file: path(data.join("chromium.log")),
        log_severity: LogSeverity::WARNING,
        // The key of the cookies. With Chromium's own name it would be the entry of every Chromium on
        // this Mac, and macOS would ask the owner whether Servo may have it.
        keychain_service_name: CefString::from(KEY.0),
        keychain_account_name: CefString::from(KEY.1),
        ..Default::default()
    };
    let args = cef::args::Args::new();
    let mut app = Ours::new(proxy.to_owned());
    let is_up = cef::initialize(
        Some(args.as_main_args()),
        Some(&settings),
        Some(&mut app),
        std::ptr::null_mut(),
    ) == 1;
    if !is_up {
        return Err("The browser could not be started".into());
    }
    lap("initialized");
    IS_RUNNING.set(true);
    DATA.set(data.to_owned());
    if let Some(all) = cef::preference_manager_get_global() {
        prefer(&all, quiet::of_all());
    }
    pump::schedule(0);
    Ok(())
}

fn prefer(of: &impl ImplPreferenceManager, wanted: Vec<(&str, Json)>) {
    for (name, wanted) in wanted {
        let Some(mut value) = cef::value_create() else {
            continue;
        };
        match &wanted {
            Json::Bool(it) => value.set_bool((*it).into()),
            Json::Number(it) => value.set_int(it.as_i64().unwrap_or_default() as c_int),
            it => value.set_string(Some(&it.as_str().unwrap_or_default().into())),
        };
        let mut why = CefString::from("");
        let is_set = of.set_preference(Some(&name.into()), Some(&mut value), Some(&mut why)) == 1;
        if !is_set {
            // A new Chromium can have dropped one. The test that nothing is asked for finds what matters.
            eprintln!("the browser has no preference {name}: {why}");
        }
    }
}

wrap_request_context_handler! {
    struct Profile { name: String }
    impl RequestContextHandler {
        fn on_request_context_initialized(&self, context: Option<&mut RequestContext>) {
            let Some(context) = context else { return none_for(&self.name) };
            lap("profile");
            prefer(context, quiet::of_profile());
            let waiting = WAITING.with_borrow_mut(|all| all.remove(&self.name));
            for (open, parent) in waiting.unwrap_or_default() {
                make(&open, parent, context);
            }
        }
    }
}

/// Open a tab in the window whose view is `parent`, once its profile is there.
pub fn open(open: Open, parent: usize) {
    if !is_running() || !is_name(&open.profile) {
        let why = "The browser is not running".into();
        return tell(Told::Failed { tab: open.tab, why });
    }
    let name = open.profile.clone();
    let known = PROFILES.with_borrow(|all| all.get(&name).cloned());
    let is_starting = WAITING.with_borrow(|all| all.contains_key(&name));
    if let Some(mut context) = known.filter(|_| !is_starting) {
        return make(&open, parent, &mut context);
    }
    WAITING.with_borrow_mut(|all| all.entry(name.clone()).or_default().push((open, parent)));
    if is_starting {
        return;
    }
    let settings = RequestContextSettings {
        cache_path: DATA
            .with_borrow(|data| data.join(&name))
            .to_string_lossy()
            .as_ref()
            .into(),
        ..Default::default()
    };
    let mut handler = Profile::new(name.clone());
    let context = cef::request_context_create_context(Some(&settings), Some(&mut handler));
    match context {
        Some(context) => {
            PROFILES.with_borrow_mut(|all| all.insert(name, context));
        }
        None => none_for(&name),
    }
}

/// The profile `name` can't be had, so its tabs wait no more. The next one tries again.
fn none_for(name: &str) {
    PROFILES.with_borrow_mut(|all| all.remove(name));
    let waiting = WAITING.with_borrow_mut(|all| all.remove(name));
    for (Open { tab, .. }, _) in waiting.unwrap_or_default() {
        let why = "The browser could not open its profile".into();
        tell(Told::Failed { tab, why });
    }
}

/// The entry in the keychain and its account. With another one, everybody is signed out everywhere.
const KEY: (&str, &str) = ("Servo Safe Storage", "Servo");

/// A profile is one folder, so its name leads nowhere else.
fn is_name(name: &str) -> bool {
    let is_plain = |it: char| it.is_ascii_alphanumeric() || it == '-';
    !name.is_empty() && name.len() <= 80 && name.chars().all(is_plain)
}

fn make(open: &Open, parent: usize, context: &mut RequestContext) {
    let nothing = Rect {
        x: 0,
        y: 0,
        width: open.place.width as c_int,
        height: open.place.height as c_int,
    };
    let info = WindowInfo {
        runtime_style: RuntimeStyle::ALLOY,
        ..WindowInfo::default().set_as_child(parent as *mut _, &nothing)
    };
    let mut client = Ear::new(open.tab.clone(), open.password.clone());
    let browser = cef::browser_host_create_browser_sync(
        Some(&info),
        Some(&mut client),
        Some(&open.address.as_str().into()),
        Some(&BrowserSettings::default()),
        None,
        Some(context),
    );
    let Some((browser, host)) = browser.and_then(|it| it.host().map(|host| (it, host))) else {
        let why = "The browser could not open a tab".into();
        return tell(Told::Failed {
            tab: open.tab.clone(),
            why,
        });
    };
    let mut watch = Watch::new(open.tab.clone());
    let view = host.window_handle() as usize;
    let tab = Tab {
        view,
        _hears: host.add_dev_tools_message_observer(Some(&mut watch)),
        browser,
    };
    TABS.with_borrow_mut(|all| all.insert(open.tab.clone(), tab));
    lap("view");
    super::place(view, open.place);
    tell(Told::Opened {
        tab: open.tab.clone(),
    });
}

fn browser(tab: &str) -> Option<Browser> {
    TABS.with_borrow(|all| all.get(tab).map(|it| it.browser.clone()))
}

pub fn send(tab: &str, message: &str) {
    lap(&format!("> {}", message.chars().take(90).collect::<String>()));
    if let Some(host) = browser(tab).and_then(|it| it.host()) {
        host.send_dev_tools_message(Some(message.as_bytes()));
    }
}

/// A tab that is not in view draws nothing.
pub fn is_hidden(view: usize, is_hidden: bool) {
    let host = tab_of(view)
        .and_then(|tab| browser(&tab))
        .and_then(|it| it.host());
    if let Some(host) = host {
        host.was_hidden(is_hidden.into());
    }
}

pub fn close(tab: &str) {
    WAITING.with_borrow_mut(|all| {
        for waiting in all.values_mut() {
            waiting.retain(|(it, _)| it.tab != tab);
        }
    });
    if let Some(host) = forget(tab).and_then(|it| it.browser.host()) {
        host.close_browser(1);
    }
}

/// What the app has of a tab that closes. The number of its view can be that of another one soon.
fn forget(tab: &str) -> Option<Tab> {
    downloads::close(tab);
    TABS.with_borrow_mut(|all| all.remove(tab))
}

fn close_all() {
    WAITING.with_borrow_mut(|all| all.values_mut().for_each(Vec::clear));
    let names: Vec<_> = TABS.with_borrow(|all| all.keys().cloned().collect());
    for name in names {
        close(&name);
    }
}

pub fn stop() {
    if !IS_RUNNING.replace(false) {
        return;
    }
    // AppKit keeps a view that was taken out until the pool around it ends. The pool that is there ends
    // after Chromium, and a view of Chromium's that goes after it takes the app down.
    objc2::rc::autoreleasepool(|_| {
        close_all();
        PROFILES.take();
        HEARD.take();
        downloads::stop();
    });
    // Views close over a few turns of Chromium's loop.
    for _ in 0..50 {
        objc2::rc::autoreleasepool(|_| cef::do_message_loop_work());
        std::thread::sleep(Duration::from_millis(5));
    }
    pump::stop();
    cef::shutdown();
}

wrap_dev_tools_message_observer! {
    struct Watch { tab: String }
    impl DevToolsMessageObserver {
        fn on_dev_tools_message(&self, _browser: Option<&mut Browser>, message: Option<&[u8]>) -> c_int {
            if let Some(message) = message {
                let message = String::from_utf8_lossy(message).into_owned();
                lap(&format!("< {}", message.chars().take(70).collect::<String>()));
                tell(Told::Said { tab: self.tab.clone(), message });
            }
            1
        }
    }
}

wrap_client! {
    struct Ear { tab: String, password: String }
    impl Client {
        fn request_handler(&self) -> Option<RequestHandler> {
            Some(Requests::new(self.tab.clone(), self.password.clone()))
        }
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(Life::new(self.tab.clone()))
        }
        fn permission_handler(&self) -> Option<PermissionHandler> {
            Some(Permissions::new())
        }
        fn download_handler(&self) -> Option<DownloadHandler> {
            Some(downloads::handler(self.tab.clone()))
        }
    }
}

wrap_life_span_handler! {
    struct Life { tab: String }
    impl LifeSpanHandler {
        /// A new window becomes a tab, which the page opens.
        fn on_before_popup(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup: c_int,
            address: Option<&CefString>,
            _name: Option<&CefString>,
            _disposition: WindowOpenDisposition,
            by_click: c_int,
            _features: Option<&PopupFeatures>,
            _window: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _more: Option<&mut Option<DictionaryValue>>,
            _no_script: Option<&mut c_int>,
        ) -> c_int {
            tell(Told::Wants { tab: self.tab.clone(), address: text(address), by_click: by_click != 0 });
            1
        }
        /// Without this, Chromium closes the window that its view is in, which is the whole app.
        fn do_close(&self, browser: Option<&mut Browser>) -> c_int {
            if let Some(host) = browser.and_then(|it| it.host()) {
                super::remove(host.window_handle() as usize);
            }
            1
        }
        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            // Chromium can close one by itself.
            drop(forget(&self.tab));
            tell(Told::Closed { tab: self.tab.clone() });
        }
    }
}

// The camera, the microphone, where the computer is, notices, and the clipboard: all refused, for
// the owner too. Saying nothing would show a question of Chromium's own.
wrap_permission_handler! {
    struct Permissions {}
    impl PermissionHandler {
        fn on_request_media_access_permission(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _origin: Option<&CefString>,
            _wanted: u32,
            callback: Option<&mut MediaAccessCallback>,
        ) -> c_int {
            use cef::ImplMediaAccessCallback;
            if let Some(callback) = callback {
                callback.cancel();
            }
            1
        }
        fn on_show_permission_prompt(
            &self,
            _browser: Option<&mut Browser>,
            _id: u64,
            _origin: Option<&CefString>,
            _wanted: u32,
            callback: Option<&mut PermissionPromptCallback>,
        ) -> c_int {
            use cef::{ImplPermissionPromptCallback, PermissionRequestResult};
            if let Some(callback) = callback {
                callback.cont(PermissionRequestResult::DENY);
            }
            1
        }
    }
}

wrap_request_handler! {
    struct Requests { tab: String, password: String }
    impl RequestHandler {
        fn auth_credentials(
            &self,
            _browser: Option<&mut Browser>,
            _origin: Option<&CefString>,
            is_proxy: c_int,
            _host: Option<&CefString>,
            _port: c_int,
            _realm: Option<&CefString>,
            _scheme: Option<&CefString>,
            callback: Option<&mut AuthCallback>,
        ) -> c_int {
            if is_proxy != 1 {
                return 0;
            }
            if let Some(callback) = callback {
                callback.cont(Some(&"servo".into()), Some(&self.password.as_str().into()));
            }
            1
        }
        fn on_render_process_terminated(
            &self,
            _browser: Option<&mut Browser>,
            _status: TerminationStatus,
            _code: c_int,
            _text: Option<&CefString>,
        ) {
            tell(Told::Crashed { tab: self.tab.clone() });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profile_is_one_folder() {
        assert!(is_name("p-01JZ"));
        for name in ["", ".", "..", "a/b", "a b", "ü"] {
            assert!(!is_name(name), "{name}");
        }
        assert!(!is_name(&"a".repeat(81)));
    }
}
