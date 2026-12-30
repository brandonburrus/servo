//! The two loopback addresses, and nothing else.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use tokio::net::TcpListener;

/// How many free ports are tried until one is free at both addresses.
const TRIES: usize = 10;

/// What Servo listens on.
#[derive(Debug)]
pub struct Listeners {
    pub(crate) port: u16,
    pub(crate) all: Vec<TcpListener>,
}

impl Listeners {
    #[must_use]
    pub fn port(&self) -> u16 {
        self.port
    }
}

/// Listen on `port` of this computer, or on a free one for 0. It takes both loopback
/// addresses or neither, or somebody else could answer for `localhost` at the other. Where
/// there is no IPv6, the one is enough.
///
/// # Errors
///
/// When one of them is taken.
pub async fn listen(port: u16) -> io::Result<Listeners> {
    let mut tried = 0;
    loop {
        tried += 1;
        match both(port).await {
            // The port that was free at one was not at the other.
            Err(error)
                if port == 0 && error.kind() == io::ErrorKind::AddrInUse && tried < TRIES => {}
            done => return done,
        }
    }
}

async fn both(port: u16) -> io::Result<Listeners> {
    let first = TcpListener::bind((IpAddr::from(Ipv4Addr::LOCALHOST), port)).await?;
    let port = first.local_addr()?.port();
    let mut all = vec![first];
    match TcpListener::bind((IpAddr::from(Ipv6Addr::LOCALHOST), port)).await {
        Ok(second) => all.push(second),
        // Only a machine without the address is let off.
        Err(error) if is_missing(&error) => {}
        Err(error) => return Err(error),
    }
    Ok(Listeners { port, all })
}

fn is_missing(error: &io::Error) -> bool {
    // The family is not supported: 97 on Linux, 47 on macOS.
    error.kind() == io::ErrorKind::AddrNotAvailable
        || matches!(error.raw_os_error(), Some(97) if cfg!(target_os = "linux"))
        || matches!(error.raw_os_error(), Some(47) if cfg!(target_os = "macos"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn it_listens_on_this_computer_alone() {
        let on = listen(0).await.expect("a free port");
        for one in &on.all {
            let at = one.local_addr().expect("it listens");
            assert!(at.ip().is_loopback());
            assert_eq!(at.port(), on.port());
        }
        let taken = listen(on.port()).await.expect_err("it is taken");
        assert_eq!(taken.kind(), io::ErrorKind::AddrInUse);
    }

    #[tokio::test]
    async fn one_address_that_is_taken_is_enough_to_refuse() {
        let Ok(other) = TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).await else {
            return;
        };
        let port = other.local_addr().expect("it listens").port();
        let refused = listen(port).await.expect_err("half of it is taken");
        assert_eq!(refused.kind(), io::ErrorKind::AddrInUse);
    }
}
