//! Which process listens on a loopback port, so that the key and the audio go only to the
//! program that was started.

use std::io;

/// Whether the loopback address listens on `port`, and `pid`, or what it started, is who
/// listens there.
#[cfg(target_os = "linux")]
pub(super) async fn listens(pid: u32, port: u16) -> io::Result<bool> {
    tokio::task::spawn_blocking(move || owns(pid, port))
        .await
        .map_err(io::Error::other)?
}

/// As the kernel tells it: every socket that listens there is one the family has open.
#[cfg(target_os = "linux")]
fn owns(pid: u32, port: u16) -> io::Result<bool> {
    // The kernel writes an address as the number its bytes make on this machine.
    let loopback = u32::from_ne_bytes(std::net::Ipv4Addr::LOCALHOST.octets());
    let there = format!("{loopback:08X}:{port:04X}");
    let sockets: Vec<String> = std::fs::read_to_string("/proc/net/tcp")?
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            // The local address, the state, of which 0A is listening, and the inode.
            let listening = fields.get(1) == Some(&there.as_str()) && fields.get(3) == Some(&"0A");
            listening.then(|| format!("socket:[{}]", fields.get(9).unwrap_or(&"")))
        })
        .collect();
    let open: Vec<std::path::PathBuf> = family(pid, &parents()?)
        .into_iter()
        // One that ended has nothing open.
        .filter_map(|pid| std::fs::read_dir(format!("/proc/{pid}/fd")).ok())
        .flatten()
        .filter_map(|file| std::fs::read_link(file.ok()?.path()).ok())
        .collect();
    Ok(!sockets.is_empty()
        && sockets
            .iter()
            .all(|socket| open.iter().any(|file| file.as_os_str() == socket.as_str())))
}

/// Every process with its parent.
#[cfg(target_os = "linux")]
fn parents() -> io::Result<Vec<(u32, u32)>> {
    Ok(std::fs::read_dir("/proc")?
        .filter_map(|entry| {
            let pid: u32 = entry.ok()?.file_name().to_str()?.parse().ok()?;
            let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
            // The name before it is in brackets, and can hold anything.
            let parent = stat.rsplit_once(')')?.1.split_whitespace().nth(1)?;
            Some((pid, parent.parse().ok()?))
        })
        .collect())
}

/// As `lsof` tells it, which macOS ships.
#[cfg(target_os = "macos")]
pub(super) async fn listens(pid: u32, port: u16) -> io::Result<bool> {
    let table = tokio::process::Command::new("/bin/ps")
        .args(["-axo", "pid=,ppid="])
        .output()
        .await?;
    let parents: Vec<(u32, u32)> = String::from_utf8_lossy(&table.stdout)
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            Some((fields.next()?.parse().ok()?, fields.next()?.parse().ok()?))
        })
        .collect();
    let family: Vec<String> = family(pid, &parents).iter().map(u32::to_string).collect();
    let found = tokio::process::Command::new("/usr/sbin/lsof")
        .args(["-nP", "-t", "-a", "-p", &family.join(",")])
        .arg(format!("-iTCP@127.0.0.1:{port}"))
        .arg("-sTCP:LISTEN")
        .output()
        .await?;
    // It exits with a failure when one of them has no such socket, so what it lists counts.
    Ok(!found.stdout.is_empty())
}

/// NVIDIA has no program for another system, so nothing there is the one that was started.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) async fn listens(_pid: u32, _port: u16) -> io::Result<bool> {
    Ok(false)
}

/// `pid` and what it started, from each process with its parent.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn family(pid: u32, parents: &[(u32, u32)]) -> Vec<u32> {
    let mut family = vec![pid];
    let mut next = 0;
    while let Some(&parent) = family.get(next) {
        let children: Vec<u32> = parents
            .iter()
            .filter(|(child, of)| *of == parent && !family.contains(child))
            .map(|&(child, _)| child)
            .collect();
        family.extend(children);
        next += 1;
    }
    family
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_family_is_a_process_and_all_that_came_from_it() {
        let parents = [(2, 1), (3, 2), (4, 3), (5, 1), (6, 5)];
        assert_eq!(family(2, &parents), [2, 3, 4]);
        assert_eq!(family(6, &parents), [6]);
    }

    #[tokio::test]
    async fn a_port_belongs_to_who_listens_on_it_and_to_who_started_that() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut other = std::process::Command::new("sleep")
            .arg("60")
            .spawn()
            .unwrap();
        assert!(listens(std::process::id(), port).await.unwrap());
        assert!(
            listens(std::os::unix::process::parent_id(), port)
                .await
                .unwrap()
        );
        assert!(!listens(other.id(), port).await.unwrap());
        drop(listener);
        assert!(!listens(std::process::id(), port).await.unwrap());
        other.kill().unwrap();
        other.wait().unwrap();
    }
}
