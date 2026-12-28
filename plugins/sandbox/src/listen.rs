//! What is listening on a job's ports, for the monitor that ends a server
//! others could reach.

use std::io::Read as _;
use std::net::IpAddr;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use servo_agent_sdk::{Error, Listener, Result};

/// How long lsof has to answer before the monitor treats the check as failed.
const LSOF_TIMEOUT: Duration = Duration::from_secs(2);

/// Every listener lsof reports on `ports`. A failed lookup is an error, so the
/// monitor never mistakes an unreadable port for a clean one.
pub(crate) fn listening(ports: &[u16]) -> Result<Vec<Listener>> {
    if ports.is_empty() {
        return Ok(Vec::new());
    }
    let program = if std::path::Path::new("/usr/sbin/lsof").exists() {
        "/usr/sbin/lsof"
    } else {
        "lsof"
    };
    let mut command = Command::new(program);
    command.arg("-nP").arg("-sTCP:LISTEN");
    for port in ports {
        command.arg(format!("-iTCP:{port}"));
    }
    command.args(["-Fpcn"]);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = command
        .spawn()
        .map_err(|error| Error::Process(format!("could not run {program}: {error}")))?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| Error::Process(format!("{program} gave no output pipe")))?;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.read_to_end(&mut bytes);
        bytes
    });
    let deadline = Instant::now() + LSOF_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err(Error::Process(format!("{program} timed out")));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err(Error::Process(format!("{program} failed: {error}")));
            }
        }
    };
    let bytes = reader.join().unwrap_or_default();
    // lsof exits 1 when nothing matches; anything else is a failed lookup.
    if status.code() == Some(1) {
        return Ok(Vec::new());
    }
    if !status.success() {
        return Err(Error::Process(format!("{program} exited {status}")));
    }
    Ok(parse(&String::from_utf8_lossy(&bytes), ports))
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
