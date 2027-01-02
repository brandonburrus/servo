//! What holds the browser of an app to its sites: a proxy that everything of Chromium goes
//! through, and that knows each profile by its password.

pub(super) mod downloads;
pub(super) mod profiles;
mod proxy;
mod reach;
pub(super) mod tabs;

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD as BASE64, URL_SAFE_NO_PAD as URL64};
use servo_agent_core::host::BrowserLender;
use servo_agent_core::sha256_hex;
use servo_agent_plugin_sdk::protocol::EmptyResult;
use servo_agent_plugin_sdk::protocol::rpc::{
    AdmitBrowser, BrowserAdmitted, BrowserRefusal, BrowserRefused, LendBrowser,
};
use servo_agent_plugin_sdk::{ErrorCode, HostPort, RpcError};
use tokio::net::TcpListener;

use super::App;
use super::workspaces::{Result, beside};
use reach::{Reach, Watched};

/// The name that Chromium gives with the password.
const USER: &str = "servo";

/// How many refused sites of a profile are told apart. Past it nothing more is told.
const TOLD_MOST: usize = 256;

/// The proxy, once a browser is there.
#[derive(Default)]
pub(super) struct Browsing {
    /// Where it is. Held while it is started, so that there is one.
    address: tokio::sync::Mutex<Option<String>>,
    profiles: Arc<Profiles>,
}

#[derive(Default)]
struct Profiles {
    all: Mutex<BTreeMap<String, Profile>>,
    watched: Watched,
}

struct Profile {
    password: String,
    reach: Arc<Reach>,
    /// The sites that the app was told of.
    told: Vec<String>,
}

impl Profiles {
    fn all(&self) -> MutexGuard<'_, BTreeMap<String, Profile>> {
        self.all.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Let `name` reach `reach` from now on, and give back its password.
    fn admit(&self, name: &str, reach: Reach) -> Result<String> {
        let mut all = self.all();
        let reach = Arc::new(reach);
        if let Some(profile) = all.get_mut(name) {
            profile.reach = reach;
            profile.told.clear();
            return Ok(profile.password.clone());
        }
        let password = password()?;
        let profile = Profile {
            password: password.clone(),
            reach,
            told: Vec::new(),
        };
        all.insert(name.to_owned(), profile);
        Ok(password)
    }

    /// The profile whose password `header`, a `Proxy-Authorization`, holds.
    fn behind(&self, header: &str) -> Option<(String, Arc<Reach>)> {
        let given = header.strip_prefix("Basic ")?.trim();
        let given = String::from_utf8(BASE64.decode(given).ok()?).ok()?;
        let given = given.strip_prefix(USER)?.strip_prefix(':')?;
        let all = self.all();
        let (name, profile) = all.iter().find(|(_, it)| it.password == given)?;
        Some((name.clone(), Arc::clone(&profile.reach)))
    }

    /// What to tell the app of a refusal, if it was not told of it yet.
    fn refused(&self, profile: &str, site: &str, why: BrowserRefusal) -> Option<BrowserRefused> {
        let mut all = self.all();
        let told = &mut all.get_mut(profile)?.told;
        if told.len() >= TOLD_MOST || told.iter().any(|it| it == site) {
            return None;
        }
        told.push(site.to_owned());
        Some(BrowserRefused::new(profile, site, why))
    }
}

fn password() -> Result<String> {
    let mut bytes = [0_u8; 24];
    getrandom::fill(&mut bytes).map_err(|error| failed(&error))?;
    Ok(URL64.encode(bytes))
}

fn failed(error: &dyn std::fmt::Display) -> RpcError {
    RpcError::of(
        ErrorCode::Other,
        format!("the browser's proxy could not be started: {error}"),
        "try again, or start the app again",
    )
}

fn invalid(problem: String) -> RpcError {
    let hint = "write a host with its port, such as example.com or localhost:5173";
    RpcError::of(ErrorCode::Invalid, problem, hint)
}

fn sites(all: &[String]) -> Result<Vec<HostPort>> {
    let site = |it: &String| {
        HostPort::parse(it).ok_or_else(|| invalid(format!("{it} is not the name of a site")))
    };
    all.iter().map(site).collect()
}

/// The name of the profile that is meant, which is also that of its folder.
fn name(home: &Path, asked: &AdmitBrowser) -> Result<String> {
    match (&asked.session, &asked.server) {
        (Some(session), Some(server)) => {
            let server = HostPort::parse(server)
                .ok_or_else(|| invalid(format!("{server} is not the name of a server")))?;
            let server = sha256_hex(server.to_string().as_bytes()).to_string();
            Ok(format!("session-{session}-{}", &server[..12]))
        }
        (None, None) => Ok(profiles::name(
            home,
            &profiles::main_checkout(&asked.project)?,
        )),
        _ => Err(invalid(
            "a session and its server are named together or not at all".to_owned(),
        )),
    }
}

/// Have sessions know that this app has a browser for them, or no longer.
pub(super) async fn lend(app: Arc<App>, asked: LendBrowser) -> Result<EmptyResult> {
    beside(move || {
        // Held over the wait for the disk, so that two calls are done in turn.
        let mut lender = app.lender.lock().unwrap_or_else(PoisonError::into_inner);
        if !asked.on {
            *lender = None;
        } else if lender.is_none() {
            let begun = BrowserLender::begin(&app.home);
            *lender = Some(begun.map_err(|error| {
                RpcError::of(
                    ErrorCode::Other,
                    format!("the sessions could not be told that a browser is there: {error}"),
                    "free some disk space",
                )
            })?);
        }
        Ok(EmptyResult::default())
    })
    .await
}

/// Let a profile through the proxy, which starts with the first one.
pub(super) async fn admit(app: Arc<App>, asked: AdmitBrowser) -> Result<BrowserAdmitted> {
    let reach = Reach {
        is_server: asked.server.is_some(),
        allow: sites(&asked.allow)?,
        deny: sites(&asked.deny)?,
        ports: asked.ports.clone(),
    };
    // Only the port counts: it is on this computer in any case.
    let port = match &asked.address {
        Some(address) => address
            .parse::<SocketAddr>()
            .map_err(|_| invalid(format!("{address} is not where a proxy was")))?
            .port(),
        None => 0,
    };
    let home = app.home.clone();
    let named = beside(move || name(&home, &asked)).await?;
    let mut address = app.browsing.address.lock().await;
    let address = match &*address {
        Some(address) => address.clone(),
        None => {
            let listener = TcpListener::bind(("127.0.0.1", port));
            let listener = listener.await.map_err(|error| failed(&error))?;
            let own = listener.local_addr().map_err(|error| failed(&error))?;
            app.go_on_with(proxy::serve(Arc::downgrade(&app), listener));
            if port == 0 {
                // Chromium begins after this, so nothing uses what is left over.
                let home = app.home.clone();
                tokio::task::spawn_blocking(move || profiles::sweep(&home));
            }
            address.insert(own.to_string()).clone()
        }
    };
    let password = app.browsing.profiles.admit(&named, reach)?;
    Ok(BrowserAdmitted::new(named, address, password))
}
