//! What a profile of the browser may reach.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use nix::unistd::{Pid, getpgid};
use servo_agent_plugin_sandbox::{listening, reserved_address};
use servo_agent_sdk::protocol::rpc::{BrowserRefusal, JobPort};
use servo_agent_sdk::{DEFAULT_WEB_PORT, HostPort};

/// What Chromium asks by itself. The switches turn it off, and this holds what they miss. Sites
/// use other names of Google.
const OF_CHROMIUM: &[&str] = &[
    "*.gvt1.com",
    "*.gvt2.com",
    "aiplatform.googleapis.com",
    "clients2.google.com",
    "clients2.googleusercontent.com",
    "clients4.google.com",
    "clientservices.googleapis.com",
    "content-autofill.googleapis.com",
    "mtalk.google.com",
    "optimizationguide-pa.googleapis.com",
    "passwordsleakcheck-pa.googleapis.com",
    "safebrowsing.googleapis.com",
    "safebrowsingohttpgateway.googleapis.com",
    "sb-ssl.google.com",
    "update.googleapis.com",
];

/// Endings of names that no public site has.
const NEARBY: &[&str] = &[".local", ".lan", ".internal", ".home.arpa", ".test"];

/// How long a port is known to be the job's. A page opens many connections at once.
const KNOWN_FOR: Duration = Duration::from_secs(1);

/// What a profile may reach.
#[derive(Clone, Debug, Default)]
pub(super) struct Reach {
    /// Whether it is the profile of a session's server, which reaches only what is allowed.
    pub(super) is_server: bool,
    pub(super) allow: Vec<HostPort>,
    pub(super) deny: Vec<HostPort>,
    pub(super) ports: Vec<JobPort>,
}

impl Reach {
    /// Where to connect for `host` and `port`.
    pub(super) async fn settle(
        &self,
        host: &str,
        port: u16,
        watched: &Watched,
    ) -> Result<Vec<SocketAddr>, Refused> {
        let named = |all: &[HostPort]| all.iter().any(|rule| rule.matches(host, port));
        if named(&self.deny) {
            return Err(Refused::By(BrowserRefusal::Denied));
        }
        let service = |name: &&str| HostPort::parse(name).is_some_and(|it| it.matches(host, port));
        if OF_CHROMIUM.iter().any(|name| service(name)) {
            return Err(Refused::By(BrowserRefusal::Chromium));
        }
        let own = own_address(host);
        if own.is_some() && port == DEFAULT_WEB_PORT {
            return Err(Refused::By(BrowserRefusal::Nearby));
        }
        let job = self.ports.iter().find(|it| it.port == port);
        if let (Some(addresses), Some(job)) = (&own, job)
            && watched.is_job(*job).await
        {
            return Ok(on(addresses, port));
        }
        // One without a port is where a browser goes for a name alone.
        let as_site = |rule: &HostPort| match rule.port {
            Some(_) => rule.matches(host, port),
            None => rule.matches(host, port) && matches!(port, 80 | 443),
        };
        let is_allowed = self.allow.iter().any(as_site);
        if !is_allowed && (self.is_server || own.is_some()) {
            return Err(Refused::By(match (&own, job) {
                (Some(_), Some(_)) => BrowserRefusal::NotTheJob,
                (Some(_), None) if !self.is_server => BrowserRefusal::Nearby,
                _ => BrowserRefusal::NotAllowed,
            }));
        }
        if let Some(addresses) = own {
            return Ok(on(&addresses, port));
        }
        let found = tokio::net::lookup_host((host, port)).await;
        let found: Vec<SocketAddr> = found.map_err(|_| Refused::Unknown)?.collect();
        if found.is_empty() {
            return Err(Refused::Unknown);
        }
        // A name that anybody can own may lead anywhere, so only a name of the network, or the
        // address itself, says that somebody meant what is nearby. No name leads to this computer.
        let may_be_nearby = is_allowed && is_nearby(host);
        let is_fine = |it: &SocketAddr| {
            !reserved_address(it.ip()) || may_be_nearby && !it.ip().to_canonical().is_loopback()
        };
        if found.iter().all(is_fine) {
            Ok(found)
        } else {
            Err(Refused::By(BrowserRefusal::Nearby))
        }
    }
}

/// Why nothing is connected to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Refused {
    By(BrowserRefusal),
    /// No such name is known.
    Unknown,
}

fn on(addresses: &[IpAddr], port: u16) -> Vec<SocketAddr> {
    let on = |it: &IpAddr| SocketAddr::new(*it, port);
    addresses.iter().map(on).collect()
}

/// The addresses of this computer that `host` is a name of, by itself.
fn own_address(host: &str) -> Option<Vec<IpAddr>> {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host == "localhost" || host.ends_with(".localhost") {
        return Some(vec![Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into()]);
    }
    let address: IpAddr = host.parse().ok()?;
    let address = address.to_canonical();
    // To connect to no address in particular is to connect to this computer.
    (address.is_loopback() || address.is_unspecified()).then(|| vec![address])
}

fn is_nearby(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    host.parse::<IpAddr>().is_ok()
        || !host.contains('.')
        || NEARBY.iter().any(|ending| host.ends_with(ending))
}

/// Which ports were the job's a moment ago.
#[derive(Default)]
pub(super) struct Watched {
    known: Mutex<HashMap<(u16, u32), Instant>>,
}

impl Watched {
    /// Whether the job still runs, and all that listens on its port belongs to it.
    async fn is_job(&self, job: JobPort) -> bool {
        let key = (job.port, job.pid);
        let is_known = |it: &Instant| it.elapsed() < KNOWN_FOR;
        if self.known().get(&key).is_some_and(is_known) {
            return true;
        }
        let looked = tokio::task::spawn_blocking(move || belongs(job)).await;
        let is_job = looked.unwrap_or(false);
        let mut known = self.known();
        known.retain(|_, at| is_known(at));
        if is_job {
            known.insert(key, Instant::now());
        }
        is_job
    }

    fn known(&self) -> std::sync::MutexGuard<'_, HashMap<(u16, u32), Instant>> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Nothing that listens there is the job's too: then there is nobody else to reach.
fn belongs(job: JobPort) -> bool {
    let group = i32::try_from(job.pid).ok().map(Pid::from_raw);
    let Some(group) = group.filter(|it| is_running(*it)) else {
        return false;
    };
    let Ok(found) = listening(&[job.port]) else {
        return false;
    };
    let is_its = |pid: Option<u32>| {
        let pid = pid.and_then(|pid| i32::try_from(pid).ok())?;
        Some(getpgid(Some(Pid::from_raw(pid))).ok()? == group)
    };
    found.iter().all(|it| is_its(it.pid) == Some(true))
}

/// Whether anything of the group is left.
fn is_running(group: Pid) -> bool {
    group.as_raw() > 1 && nix::sys::signal::killpg(group, None).is_ok()
}

#[cfg(test)]
mod tests;
