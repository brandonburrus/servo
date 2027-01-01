//! What is listening on a job's ports, for the monitor that ends a server
//! others could reach.

use std::net::IpAddr;
use std::path::Path;
use std::time::Duration;

use servo_agent_plugin_sdk::helpers::program::{self, End, Limits};
use servo_agent_plugin_sdk::{Error, Listener, Result};

/// How long lsof has to answer before the monitor treats the check as failed.
const LSOF_TIMEOUT: Duration = Duration::from_secs(2);

/// Every listener lsof reports on `ports`. A failed lookup is an error, so the
/// monitor never mistakes an unreadable port for a clean one.
pub fn listening(ports: &[u16]) -> Result<Vec<Listener>> {
    if ports.is_empty() {
        return Ok(Vec::new());
    }
    let failed = |error: std::io::Error| Error::Process(format!("could not run lsof: {error}"));
    // It works on no project, and is still never taken from where a session's commands write.
    let mut command = program::command("lsof", Path::new("/")).map_err(|no| failed(no.into()))?;
    // Without its warnings, so that what is left on stderr is why a lookup failed.
    command.args(["-w", "-nP", "-sTCP:LISTEN"]);
    for port in ports {
        command.arg(format!("-iTCP:{port}"));
    }
    command.args(["-Fpcn"]);
    let ran = program::run(command, b"", Limits::new(LSOF_TIMEOUT)).map_err(failed)?;
    let status = match ran.end {
        End::Exited(status) => status,
        End::OutOfTime => return Err(Error::Process("lsof timed out".to_owned())),
        _ => return Err(Error::Process("lsof printed too much".to_owned())),
    };
    let (stdout, stderr) = (
        String::from_utf8_lossy(&ran.stdout),
        String::from_utf8_lossy(&ran.stderr),
    );
    read_result(status.code(), &stdout, &stderr, ports)
}

/// Every listener on `ports`, as the kernel lists them. It names no program, and many Linux
/// systems have no lsof, which would.
#[cfg(target_os = "linux")]
pub(crate) fn listened_on(ports: &[u16]) -> Result<Vec<Listener>> {
    let mut found = Vec::new();
    for file in ["/proc/net/tcp", "/proc/net/tcp6"] {
        match std::fs::read_to_string(file) {
            Ok(table) => found.extend(in_table(&table, ports)),
            // A kernel without IPv6 has no second one.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(Error::Process(format!("{file} could not be read: {error}")));
            }
        }
    }
    Ok(found)
}

#[cfg(target_os = "linux")]
fn in_table(table: &str, wanted: &[u16]) -> Vec<Listener> {
    const LISTENS: &str = "0A";
    let one = |line: &str| {
        let mut columns = line.split_whitespace().skip(1);
        let (address, port) = columns.next()?.split_once(':')?;
        let port = u16::from_str_radix(port, 16).ok()?;
        if columns.nth(1)? != LISTENS || !wanted.contains(&port) {
            return None;
        }
        // Words of four bytes, each a number as this computer writes one.
        let mut bytes = Vec::new();
        for word in address.as_bytes().chunks(8) {
            let word = u32::from_str_radix(std::str::from_utf8(word).ok()?, 16).ok()?;
            bytes.extend(word.to_ne_bytes());
        }
        let address = match <[u8; 4]>::try_from(bytes.as_slice()) {
            Ok(four) => IpAddr::from(four),
            Err(_) => IpAddr::from(<[u8; 16]>::try_from(bytes).ok()?),
        };
        let address = address.to_string();
        let loopback = is_loopback(&address);
        Some(Listener::new(port, address, loopback, None, None))
    };
    table.lines().skip(1).filter_map(one).collect()
}

/// What lsof's answer says about `ports`.
///
/// It exits 1 when any one of the ports has no listener, whatever it printed about the
/// others, and also when it failed. Only a failure says something on stderr.
fn read_result(
    code: Option<i32>,
    stdout: &str,
    stderr: &str,
    ports: &[u16],
) -> Result<Vec<Listener>> {
    let found = parse(stdout, ports);
    let answered = code == Some(0) || (code == Some(1) && stderr.trim().is_empty());
    if answered || found.iter().any(|listener| !listener.loopback) {
        return Ok(found);
    }
    let why = stderr.lines().next().unwrap_or("it gave no reason");
    Err(Error::Process(format!("lsof failed: {why}")))
}

fn parse(text: &str, wanted: &[u16]) -> Vec<Listener> {
    let mut found = Vec::new();
    let mut pid: Option<u32> = None;
    let mut program: Option<String> = None;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix('p') {
            pid = value.parse().ok();
        } else if let Some(value) = line.strip_prefix('c') {
            program = Some(value.to_owned());
        } else if let Some(value) = line.strip_prefix('n') {
            let Some((address, port)) = address_and_port(value) else {
                continue;
            };
            if !wanted.contains(&port) {
                continue;
            }
            let loopback = is_loopback(&address);
            found.push(Listener::new(port, address, loopback, pid, program.clone()));
        }
    }
    found
}

fn address_and_port(name: &str) -> Option<(String, u16)> {
    let (address, port) = if let Some(rest) = name.strip_prefix('[') {
        let (address, tail) = rest.split_once(']')?;
        let port = tail.strip_prefix(':')?;
        (address.to_owned(), port)
    } else {
        let (address, port) = name.rsplit_once(':')?;
        (address.to_owned(), port)
    };
    let port = port.parse().ok()?;
    Some((address, port))
}

fn is_loopback(address: &str) -> bool {
    if address.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let Ok(parsed) = address.parse::<IpAddr>() else {
        return false;
    };
    match parsed {
        IpAddr::V4(address) => address.is_loopback(),
        IpAddr::V6(address) => address
            .to_ipv4_mapped()
            .map_or(address.is_loopback(), |address| address.is_loopback()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_ports_needs_no_lookup() {
        assert_eq!(listening(&[]).expect("nothing to look up"), Vec::new());
    }

    #[test]
    fn a_port_with_no_listener_hides_nothing_about_another() {
        let open = std::net::TcpListener::bind(("0.0.0.0", 0)).expect("listener");
        let port = open.local_addr().expect("address").port();
        // Held and let go again, so nothing listens on it.
        let closed = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("listener");
        let quiet = closed.local_addr().expect("address").port();
        drop(closed);

        let found = listening(&[quiet, port]).expect("looked up");
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].port, port);
        assert!(!found[0].loopback);
        assert_eq!(listening(&[quiet]).expect("looked up"), Vec::new());
    }

    #[test]
    fn lsof_is_never_taken_from_where_commands_write() {
        const RAN: &str = "SERVO_TEST_LSOF_RAN";
        if let Some(ran) = std::env::var_os(RAN) {
            let folder = Path::new(&ran).parent().expect("folder").join("bin");
            servo_agent_plugin_sdk::helpers::program::keep_out([folder]);
            // Whether this computer has an lsof of its own is not asked here.
            let _ = listening(&[1]);
            return;
        }
        let temp = tempfile::tempdir().expect("temp");
        let (bin, ran) = (temp.path().join("bin"), temp.path().join("ran"));
        std::fs::create_dir(&bin).expect("bin");
        let script = format!("#!/bin/sh\n: > '{}'\n", ran.display());
        std::fs::write(bin.join("lsof"), script).expect("script");
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(bin.join("lsof"), mode).expect("mode");
        let path = std::env::var_os("PATH").expect("PATH");
        let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&path)))
            .expect("path");
        // A process of its own, since a test cannot change the `PATH` of this one.
        let again = std::process::Command::new(std::env::current_exe().expect("this test"))
            .args([
                "--exact",
                "listen::tests::lsof_is_never_taken_from_where_commands_write",
            ])
            .env(RAN, &ran)
            .env("PATH", path)
            .output()
            .expect("runs");
        let said = String::from_utf8_lossy(&again.stdout);
        assert!(!ran.exists(), "that lsof ran: {said}");
        assert!(
            again.status.success() && said.contains("1 passed"),
            "{said}"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_kernel_lists_who_listens_and_where() {
        let held = |address: &str| std::net::TcpListener::bind((address, 0)).expect("listener");
        let (near, open) = (held("127.0.0.1"), held("0.0.0.0"));
        let port = |of: &std::net::TcpListener| of.local_addr().expect("address").port();
        let found = listened_on(&[port(&near), port(&open)]).expect("looked up");
        let is_near = |port| {
            found
                .iter()
                .find(|it| it.port == port)
                .expect("it")
                .loopback
        };
        assert!(is_near(port(&near)) && !is_near(port(&open)), "{found:?}");
        let table = "head\n 0: 00000000000000000000000001000000:1451 0:0 0A x\n\
                      1: 0100007F:1451 0100007F:1 01 x\n";
        let found = in_table(table, &[0x1451]);
        assert_eq!((found.len(), found[0].address.as_str()), (1, "::1"));
    }

    #[test]
    fn a_failed_lookup_is_never_a_clean_port() {
        let read = |code, stdout, stderr| read_result(code, stdout, stderr, &[3000, 3001]);
        assert_eq!(read(Some(1), "", "").expect("nothing listens"), Vec::new());
        assert!(read(Some(1), "", "lsof: can't get PID byte count").is_err());
        assert!(read(Some(1), "p1\ncnode\nn127.0.0.1:3000\n", "lsof: failed").is_err());
        assert!(read(Some(2), "", "").is_err());
        assert!(read(None, "", "").is_err());
        let open = read(Some(1), "p1\ncnode\nn*:3000\n", "lsof: failed").expect("one is open");
        assert!(!open[0].loopback);
    }

    #[test]
    fn addresses_and_programs_are_read_from_lsof() {
        let output = "p10\ncnode\nf16\nn127.0.0.1:5173\np11\ncnext\nf17\nn*:3000\nf18\nn[::1]:3000\np12\ncbad\nn[::ffff:127.0.0.1]:4000\n";
        let found = parse(output, &[5173, 3000, 4000, 9999]);
        assert_eq!(found.len(), 4);
        assert_eq!(found[0].port, 5173);
        assert_eq!(found[0].program.as_deref(), Some("node"));
        assert_eq!(found[0].pid, Some(10));
        assert!(found[0].loopback);
        assert!(!found[1].loopback);
        assert!(found[2].loopback);
        assert!(found[3].loopback);
        assert_eq!(found[3].address, "::ffff:127.0.0.1");
    }

    #[test]
    fn wildcard_and_network_addresses_are_not_loopback() {
        assert!(!is_loopback("*"));
        assert!(!is_loopback("0.0.0.0"));
        assert!(!is_loopback("::"));
        assert!(!is_loopback("192.168.0.2"));
        assert!(is_loopback("127.0.0.1"));
        assert!(is_loopback("::1"));
        assert!(is_loopback("::ffff:127.0.0.1"));
    }
}
