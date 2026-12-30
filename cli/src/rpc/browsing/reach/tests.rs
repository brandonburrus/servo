use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command};

use super::*;

fn sites(all: &[&str]) -> Vec<HostPort> {
    let site = |it: &&str| HostPort::parse(it).expect("a site");
    all.iter().map(site).collect()
}

fn project(allow: &[&str]) -> Reach {
    Reach {
        allow: sites(allow),
        ..Reach::default()
    }
}

fn server(allow: &[&str]) -> Reach {
    Reach {
        is_server: true,
        ..project(allow)
    }
}

async fn asked(reach: &Reach, host: &str, port: u16) -> Result<Vec<SocketAddr>, Refused> {
    reach.settle(host, port, &Watched::default()).await
}

async fn refusal(reach: &Reach, host: &str, port: u16) -> Option<BrowserRefusal> {
    match asked(reach, host, port).await {
        Err(Refused::By(why)) => Some(why),
        _ => None,
    }
}

#[tokio::test]
async fn a_project_reaches_the_internet_and_nothing_nearby() {
    let reach = project(&[]);
    let there = asked(&reach, "93.184.216.34", 443).await.expect("allowed");
    assert_eq!(there, ["93.184.216.34:443".parse().expect("an address")]);
    let near = [
        "localhost",
        "app.localhost",
        "LOCALHOST.",
        "127.0.0.1",
        "127.9.9.9",
        "0.0.0.0",
        "::1",
        "::ffff:127.0.0.1",
        "192.168.1.1",
        "10.0.0.1",
        "169.254.169.254",
        "100.64.0.1",
        "fd00::1",
        "fe80::1",
        "64:ff9b::a00:1",
    ];
    for host in near {
        let why = refusal(&reach, host, 80).await;
        assert_eq!(why, Some(BrowserRefusal::Nearby), "{host}");
    }
}

#[tokio::test]
async fn what_the_owner_allowed_nearby_is_reached_at_that_port_only() {
    let reach = project(&["localhost:3000", "192.168.1.1", "10.0.0.1:8080"]);
    let there = asked(&reach, "localhost", 3000).await.expect("allowed");
    assert_eq!(there[0], "127.0.0.1:3000".parse().expect("an address"));
    assert!(asked(&reach, "192.168.1.1", 80).await.is_ok());
    assert!(asked(&reach, "10.0.0.1", 8080).await.is_ok());
    for (host, port) in [("localhost", 3001), ("192.168.1.1", 8080), ("10.0.0.1", 80)] {
        let why = refusal(&reach, host, port).await;
        assert_eq!(why, Some(BrowserRefusal::Nearby), "{host}:{port}");
    }
}

#[tokio::test]
async fn a_server_of_a_session_reaches_only_what_is_on_its_list() {
    let reach = server(&["93.184.216.34", "*.cdn.example"]);
    assert!(asked(&reach, "93.184.216.34", 443).await.is_ok());
    for host in ["8.8.8.8", "cdn.example", "localhost"] {
        let why = refusal(&reach, host, 443).await;
        assert_eq!(why, Some(BrowserRefusal::NotAllowed), "{host}");
    }
}

#[tokio::test]
async fn servos_own_port_and_chromiums_services_are_never_reached() {
    let all = ["localhost:5470", "127.0.0.1:5470", "update.googleapis.com"];
    let reach = project(&all);
    for host in ["localhost", "127.0.0.1", "::1"] {
        let why = refusal(&reach, host, DEFAULT_WEB_PORT).await;
        assert_eq!(why, Some(BrowserRefusal::Nearby), "{host}");
    }
    for host in [
        "update.googleapis.com",
        "Update.GoogleAPIs.com.",
        "redirector.gvt1.com",
    ] {
        let why = refusal(&reach, host, 443).await;
        assert_eq!(why, Some(BrowserRefusal::Chromium), "{host}");
    }
}

#[tokio::test]
async fn a_denied_site_is_refused_whatever_allows_it() {
    let reach = Reach {
        deny: sites(&["*.ads.example", "localhost:3000"]),
        ..project(&["localhost:3000", "a.ads.example"])
    };
    for (host, port) in [("a.ads.example", 443), ("localhost", 3000)] {
        let why = refusal(&reach, host, port).await;
        assert_eq!(why, Some(BrowserRefusal::Denied), "{host}");
    }
}

#[test]
fn only_a_name_of_the_network_leads_nearby() {
    for host in [
        "nas",
        "nas.local",
        "printer.lan.",
        "10.0.0.1",
        "wiki.home.arpa",
    ] {
        assert!(is_nearby(host), "{host}");
    }
    for host in ["example.com", "local.example.com", "nas.localx"] {
        assert!(!is_nearby(host), "{host}");
    }
}

/// A program in a group of its own, as a job is.
struct Job(Child);

impl Job {
    fn sleeps() -> Self {
        let child = Command::new("sleep").arg("60").process_group(0).spawn();
        Self(child.expect("started"))
    }

    fn at(&self, port: u16) -> JobPort {
        JobPort::new(port, self.0.id())
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test]
async fn a_port_is_the_sessions_only_while_its_job_has_it() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("a port");
    let port = listener.local_addr().expect("an address").port();
    let job = Job::sleeps();
    let reach = Reach {
        ports: vec![job.at(port)],
        ..server(&[])
    };
    // This test listens there, and not the job.
    let why = refusal(&reach, "localhost", port).await;
    assert_eq!(why, Some(BrowserRefusal::NotTheJob));
    drop(listener);
    assert!(asked(&reach, "localhost", port).await.is_ok());
    assert!(asked(&reach, "127.0.0.1", port).await.is_ok());
    drop(job);
    let why = refusal(&reach, "localhost", port).await;
    assert_eq!(why, Some(BrowserRefusal::NotTheJob));
}
