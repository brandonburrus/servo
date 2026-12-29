//! Chromium itself: one page, what it may do, and what the app hears of it.

use crate::{Options, Step, pump};
use cef::{args::Args, library_loader::LibraryLoader, *};
use objc2_app_kit::{NSAutoresizingMaskOptions, NSView};
use std::{
    cell::{Cell, RefCell},
    rc::Rc as Shared,
    time::{Duration, Instant},
};

/// What the bar above the page shows.
#[derive(Clone, Default, PartialEq)]
pub struct Seen {
    pub address: String,
    pub title: String,
    pub is_loading: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub problem: Option<String>,
}

struct Open {
    browser: Option<Browser>,
    seen: Seen,
    tell: Shared<dyn Fn(Seen)>,
}

thread_local! {
    static LIBRARY: RefCell<Option<LibraryLoader>> = const { RefCell::new(None) };
    static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
    static IS_CLOSED: Cell<bool> = const { Cell::new(true) };
}

fn change(what: impl FnOnce(&mut Seen)) {
    let told = OPEN.with_borrow_mut(|it| {
        let open = it.as_mut()?;
        let was = open.seen.clone();
        what(&mut open.seen);
        (open.seen != was).then(|| (open.tell.clone(), open.seen.clone()))
    });
    if let Some((tell, seen)) = told {
        tell(seen);
    }
}

/// Pages of the web, and nothing on this computer's disk or inside Chromium.
fn may_open(address: &str) -> bool {
    let address = address.to_ascii_lowercase();
    address == "about:blank"
        || ["https://", "http://"]
            .iter()
            .any(|it| address.starts_with(it))
}

wrap_app! {
    struct ServoApp;
    impl App {
        fn on_before_command_line_processing(
            &self,
            _process_type: Option<&CefString>,
            command_line: Option<&mut CommandLine>,
        ) {
            let Some(line) = command_line else { return };
            for it in [
                // It would ask for the login keychain.
                "use-mock-keychain",
                // A prototype calls nobody by itself.
                "disable-background-networking",
                "disable-component-update",
                "disable-domain-reliability",
                "disable-sync",
                "no-first-run",
            ] {
                line.append_switch(Some(&it.into()));
            }
        }
        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(ServoProcess::new())
        }
    }
}

wrap_browser_process_handler! {
    struct ServoProcess;
    impl BrowserProcessHandler {
        fn on_schedule_message_pump_work(&self, delay_ms: i64) {
            pump::schedule(delay_ms);
        }
        fn on_context_initialized(&self) { stay_quiet(); }
    }
}

wrap_client! {
    struct ServoClient;
    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> { Some(Life::new()) }
        fn display_handler(&self) -> Option<DisplayHandler> { Some(Display::new()) }
        fn load_handler(&self) -> Option<LoadHandler> { Some(Load::new()) }
        fn request_handler(&self) -> Option<RequestHandler> { Some(Requests::new()) }
        fn download_handler(&self) -> Option<DownloadHandler> { Some(Downloads::new()) }
        fn permission_handler(&self) -> Option<PermissionHandler> { Some(Permissions::new()) }
        fn focus_handler(&self) -> Option<FocusHandler> { Some(Focus::new()) }
    }
}

wrap_life_span_handler! {
    struct Life;
    impl LifeSpanHandler {
        fn on_before_popup(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: ::std::os::raw::c_int,
            target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            user_gesture: ::std::os::raw::c_int,
            _popup_features: Option<&PopupFeatures>,
            _window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut ::std::os::raw::c_int>,
        ) -> ::std::os::raw::c_int {
            // There is one tab, so a link for a new window opens in it.
            if user_gesture == 1
                && let (Some(browser), Some(url)) = (browser, target_url)
                && may_open(&url.to_string())
                && let Some(frame) = browser.main_frame()
            {
                frame.load_url(Some(url));
            }
            1
        }
        fn on_after_created(&self, browser: Option<&mut Browser>) {
            IS_CLOSED.set(false);
            let browser = browser.cloned();
            if let Some(host) = browser.as_ref().and_then(ImplBrowser::host) {
                // SAFETY: Chromium has just made this view.
                if let Some(view) = unsafe { host.window_handle().cast::<NSView>().as_ref() } {
                    // SAFETY: it is in the view it was made for.
                    if let Some(under) = unsafe { view.superview() } {
                        view.setFrame(under.bounds());
                    }
                    view.setAutoresizingMask(
                        NSAutoresizingMaskOptions::ViewWidthSizable
                            | NSAutoresizingMaskOptions::ViewHeightSizable,
                    );
                }
            }
            OPEN.with_borrow_mut(|it| if let Some(it) = it { it.browser = browser });
        }
        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            IS_CLOSED.set(true);
            OPEN.set(None);
        }
    }
}

wrap_display_handler! {
    struct Display;
    impl DisplayHandler {
        fn on_address_change(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            url: Option<&CefString>,
        ) {
            if frame.is_some_and(|it| it.is_main() == 1) {
                let address = url.map(ToString::to_string).unwrap_or_default();
                change(|it| it.address = address);
            }
        }
        fn on_title_change(&self, _browser: Option<&mut Browser>, title: Option<&CefString>) {
            let title = title.map(ToString::to_string).unwrap_or_default();
            change(|it| it.title = title);
        }
    }
}

wrap_load_handler! {
    struct Load;
    impl LoadHandler {
        fn on_loading_state_change(
            &self,
            _browser: Option<&mut Browser>,
            is_loading: ::std::os::raw::c_int,
            can_go_back: ::std::os::raw::c_int,
            can_go_forward: ::std::os::raw::c_int,
        ) {
            change(|it| {
                it.is_loading = is_loading == 1;
                it.can_go_back = can_go_back == 1;
                it.can_go_forward = can_go_forward == 1;
                if it.is_loading {
                    it.problem = None;
                }
            });
        }
        fn on_load_error(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            error_code: Errorcode,
            error_text: Option<&CefString>,
            _failed_url: Option<&CefString>,
        ) {
            // A load that another one took the place of is no problem.
            if error_code == Errorcode::ABORTED || frame.is_none_or(|it| it.is_main() != 1) {
                return;
            }
            let text = error_text.map(ToString::to_string).unwrap_or_default();
            change(|it| it.problem = Some(text));
        }
    }
}

wrap_request_handler! {
    struct Requests;
    impl RequestHandler {
        fn on_before_browse(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _user_gesture: ::std::os::raw::c_int,
            _is_redirect: ::std::os::raw::c_int,
        ) -> ::std::os::raw::c_int {
            let address = request.map(|it| CefString::from(&it.url()).to_string());
            i32::from(!address.is_some_and(|it| may_open(&it)))
        }
        fn on_render_process_terminated(
            &self,
            _browser: Option<&mut Browser>,
            _status: TerminationStatus,
            _error_code: ::std::os::raw::c_int,
            _error_string: Option<&CefString>,
        ) {
            change(|it| it.problem = Some("The page's process ended".into()));
        }
    }
}

wrap_download_handler! {
    struct Downloads;
    impl DownloadHandler {
        fn can_download(
            &self,
            _browser: Option<&mut Browser>,
            _url: Option<&CefString>,
            _request_method: Option<&CefString>,
        ) -> ::std::os::raw::c_int {
            0
        }
    }
}

wrap_focus_handler! {
    struct Focus;
    impl FocusHandler {
        // A page that loads by itself must not take the keys from the message field.
        fn on_set_focus(
            &self,
            _browser: Option<&mut Browser>,
            source: FocusSource,
        ) -> std::os::raw::c_int {
            (source == FocusSource::NAVIGATION).into()
        }
    }
}

wrap_permission_handler! {
    struct Permissions;
    impl PermissionHandler {
        // Taken over and never answered with yes: no camera, microphone, place, or notifications.
        fn on_request_media_access_permission(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _requesting_origin: Option<&CefString>,
            _requested_permissions: u32,
            callback: Option<&mut MediaAccessCallback>,
        ) -> ::std::os::raw::c_int {
            if let Some(callback) = callback {
                callback.cancel();
            }
            1
        }
        fn on_show_permission_prompt(
            &self,
            _browser: Option<&mut Browser>,
            _prompt_id: u64,
            _requesting_origin: Option<&CefString>,
            _requested_permissions: u32,
            callback: Option<&mut PermissionPromptCallback>,
        ) -> ::std::os::raw::c_int {
            if let Some(callback) = callback {
                callback.cont(PermissionRequestResult::DENY);
            }
            1
        }
    }
}

/// Chromium asks Google and the internet provider about the pages by itself. These are the
/// calls that no switch turns off.
fn stay_quiet() {
    let set = |all: &PreferenceManager, name: &str, fill: &dyn Fn(&Value) -> i32| {
        let Some(mut value) = value_create() else {
            return;
        };
        fill(&value);
        // An empty default is a null pointer, which the call refuses.
        let mut error = CefString::from(" ");
        if all.set_preference(Some(&name.into()), Some(&mut value), Some(&mut error)) != 1 {
            eprintln!("Chromium kept its own {name}: {error}");
        }
    };
    if let Some(app) = preference_manager_get_global() {
        // Else it asks the provider's encrypted name server in place of the Mac's own.
        set(&app, "dns_over_https.mode", &|it| {
            it.set_string(Some(&"off".into()))
        });
    }
    if let Some(profile) = request_context_get_global_context().map(|it| (&it).into()) {
        // The fields of a page go to Google, to learn what can be filled in or is a password.
        set(&profile, "credentials_enable_service", &|it| it.set_bool(0));
        set(&profile, "autofill.profile_enabled", &|it| it.set_bool(0));
        set(&profile, "autofill.credit_card_enabled", &|it| {
            it.set_bool(0)
        });
        // One call is left: at each start it asks www.google.com/async/folae about the AI search.
    }
}

pub fn start(options: &Options) -> Result<(), String> {
    if LIBRARY.with_borrow(Option::is_some) {
        return Ok(());
    }
    let own = std::env::current_exe().map_err(|error| error.to_string())?;
    let library = LibraryLoader::new(&own, false);
    if !library.load() {
        return Err("Chromium is not in the app".into());
    }
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);
    let text = |path: &std::path::Path| CefString::from(path.to_string_lossy().as_ref());
    let settings = Settings {
        external_message_pump: 1,
        disable_signal_handlers: 1,
        // The app's own arguments are not Chromium's.
        command_line_args_disabled: 1,
        browser_subprocess_path: text(&options.helper),
        root_cache_path: text(&options.folder),
        log_file: text(&options.folder.join("chromium.log")),
        log_severity: LogSeverity::WARNING,
        ..Default::default()
    };
    let args = Args::new();
    let app = &mut ServoApp::new();
    if initialize(
        Some(args.as_main_args()),
        Some(&settings),
        Some(app),
        std::ptr::null_mut(),
    ) != 1
    {
        return Err("Chromium did not start".into());
    }
    LIBRARY.set(Some(library));
    Ok(())
}

pub fn create(
    under: &NSView,
    address: &str,
    options: &Options,
    tell: Box<dyn Fn(Seen)>,
) -> Result<(), String> {
    if !may_open(address) {
        return Err("Only pages of the web can be opened".into());
    }
    let size = under.bounds().size;
    let bounds = Rect {
        x: 0,
        y: 0,
        width: size.width as i32,
        height: size.height as i32,
    };
    let info = WindowInfo {
        runtime_style: RuntimeStyle::ALLOY,
        ..Default::default()
    }
    .set_as_child(std::ptr::from_ref(under).cast_mut().cast(), &bounds);
    let settings = BrowserSettings {
        background_color: options.background,
        ..Default::default()
    };
    OPEN.set(Some(Open {
        browser: None,
        seen: Seen::default(),
        tell: tell.into(),
    }));
    let made = browser_host_create_browser(
        Some(&info),
        Some(&mut ServoClient::new()),
        Some(&address.into()),
        Some(&settings),
        None,
        None,
    );
    if made == 1 {
        Ok(())
    } else {
        Err("Chromium made no page".into())
    }
}

fn browser() -> Option<Browser> {
    OPEN.with_borrow(|it| it.as_ref()?.browser.clone())
}

/// Whether there was a browser that could go there.
pub fn go(address: &str) -> bool {
    let Some(frame) = browser().and_then(|it| it.main_frame()) else {
        return false;
    };
    if may_open(address) {
        frame.load_url(Some(&address.into()));
    }
    true
}

pub fn step(step: &Step) {
    let Some(browser) = browser() else { return };
    match step {
        Step::Back => browser.go_back(),
        Step::Forward => browser.go_forward(),
        Step::Reload => browser.reload(),
        Step::Stop => browser.stop_load(),
    }
}

pub fn end() {
    if LIBRARY.with_borrow(Option::is_none) {
        return;
    }
    if let Some(host) = browser().and_then(|it| it.host()) {
        host.close_browser(1);
    }
    let last = Instant::now() + Duration::from_secs(3);
    while !IS_CLOSED.get() && Instant::now() < last {
        do_message_loop_work();
        std::thread::sleep(Duration::from_millis(5));
    }
    pump::end();
    shutdown();
}
