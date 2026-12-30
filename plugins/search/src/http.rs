//! Asking a service, and what can go wrong.

use std::net::{IpAddr, Ipv4Addr};
use std::sync::OnceLock;
use std::time::Duration;

use reqwest::header::{ACCEPT, CONTENT_TYPE, RETRY_AFTER};
use reqwest::{Client, RequestBuilder, Response, StatusCode, redirect};
use serde_json::Value;

use crate::arguments::Query;
use crate::services::{self, Access, Request, Sends, Service};
use crate::text::Found;
use crate::trial;

/// How long a service has for one reply, from the connection to its last byte.
const PATIENCE: Duration = Duration::from_secs(20);
const REPLY_MAX: usize = 2 * 1024 * 1024;
/// The same for a page, which a service opens in a browser first.
const PAGE_PATIENCE: Duration = Duration::from_secs(45);
const PAGE_MAX: usize = 8 * 1024 * 1024;
/// The longest that a service may ask to wait before the one more try.
const WAIT_MAX: u64 = 10;
const AGENT: &str = concat!("servo-agent/", env!("CARGO_PKG_VERSION"));

/// Why a search gave nothing.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Failure {
    /// The allowance is used up, or searches come too fast.
    Limit,
    /// The free trial does not work from this network.
    Network,
    /// The key was not accepted.
    Key,
    /// The SearXNG server does not give JSON.
    NoJson,
    /// No answer, or none that can be read, for the reason given.
    NoAnswer(String),
}

/// The way to the services.
#[derive(Debug, Default)]
pub(crate) struct Web {
    /// One client for `https` alone, and one that also takes `http`.
    secure: OnceLock<Option<Client>>,
    open: OnceLock<Option<Client>>,
    /// The one for the free trial, which refuses some networks over IPv6.
    trial: OnceLock<Option<Client>>,
    /// Where every service with a key is, in a test.
    #[cfg(test)]
    pub(crate) stand_in: Option<String>,
}

impl Web {
    fn client(&self, service: Service, address: &str) -> Option<&Client> {
        let secure = address.starts_with("https:");
        let build = || {
            let client = Client::builder()
                .https_only(secure)
                .redirect(redirect::Policy::none())
                .user_agent(AGENT);
            let client = match service {
                Service::Trial => client.local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED)),
                _ => client,
            };
            client.build().ok()
        };
        let kept = match (service, secure) {
            (Service::Trial, _) => &self.trial,
            (_, true) => &self.secure,
            (_, false) => &self.open,
        };
        kept.get_or_init(build).as_ref()
    }

    fn address(&self, access: &Access) -> String {
        if let Access::Server(address) = access {
            return address.clone();
        }
        #[cfg(test)]
        if let Some(address) = &self.stand_in {
            return address.clone();
        }
        access.service().address().to_owned()
    }

    /// The results for `query`, from the service of `access` and no other.
    pub(crate) async fn search(
        &self,
        access: &Access,
        query: &Query,
    ) -> Result<Vec<Found>, Failure> {
        let request = services::request(access, query).ok_or(Failure::Key)?;
        let body = self.send(access, request).await?;
        let service = access.service();
        if service == Service::Trial {
            return trial::results(&body, query.limit);
        }
        services::results(service, &read(&body)?, query.limit).ok_or_else(unreadable)
    }

    /// The reply to `request`, which is one for the service of `access`.
    pub(crate) async fn ask(&self, access: &Access, request: Request) -> Result<Value, Failure> {
        read(&self.send(access, request).await?)
    }

    async fn send(&self, access: &Access, request: Request) -> Result<Vec<u8>, Failure> {
        let service = access.service();
        let address = self.address(access);
        let (patience, most) = match request.is_page {
            true => (PAGE_PATIENCE, PAGE_MAX),
            false => (PATIENCE, REPLY_MAX),
        };
        let client = self
            .client(service, &address)
            .ok_or_else(|| Failure::NoAnswer("Servo could not start a connection".to_owned()))?;
        let address = format!("{address}{}", request.path);
        let mut call = match &request.sends {
            Sends::Json(body) => client
                .post(address)
                .header(CONTENT_TYPE, "application/json")
                .header(ACCEPT, "application/json, text/event-stream")
                .body(body.to_string()),
            Sends::Parameters(parameters) => client.get(address).query(parameters),
        };
        if let Some((name, value)) = request.key {
            call = call.header(name, value);
        }
        let again = call.try_clone();
        let (mut status, mut wait, mut body) = answer(call, patience, most).await?;
        // The trial's limit does not pass in seconds.
        if service != Service::Trial
            && status == StatusCode::TOO_MANY_REQUESTS
            && let Some(wait) = wait.take()
            && let Some(again) = again
        {
            tokio::time::sleep(Duration::from_secs(wait)).await;
            (status, _, body) = answer(again, patience, most).await?;
        }
        match status.as_u16() {
            200 => {}
            403 if service == Service::Trial => return Err(Failure::Network),
            403 if service == Service::Searxng => return Err(Failure::NoJson),
            // A page can be one that the service does not open.
            403 if request.is_page => {
                return Err(Failure::NoAnswer("it refused this page".to_owned()));
            }
            401 | 403 if !matches!(service, Service::Searxng | Service::Trial) => {
                return Err(Failure::Key);
            }
            code if service.is_limit(code) => return Err(Failure::Limit),
            code => return Err(Failure::NoAnswer(format!("it answered with HTTP {code}"))),
        }
        Ok(body)
    }
}

fn read(body: &[u8]) -> Result<Value, Failure> {
    serde_json::from_slice(body).map_err(|_| unreadable())
}

fn unreadable() -> Failure {
    Failure::NoAnswer("its reply could not be read".to_owned())
}

/// The status, how long to wait when it says so and that is short, and the body.
async fn answer(
    call: RequestBuilder,
    patience: Duration,
    most: usize,
) -> Result<(StatusCode, Option<u64>, Vec<u8>), Failure> {
    let read = async {
        // The error of the client names the address, which holds the query for one service.
        let response = call.send().await.map_err(|error| {
            Failure::NoAnswer(match error.is_connect() {
                true => "it could not be reached".to_owned(),
                false => "the connection broke off".to_owned(),
            })
        })?;
        let status = response.status();
        let wait = response.headers().get(RETRY_AFTER);
        let wait = wait.and_then(|wait| wait.to_str().ok()?.trim().parse().ok());
        let body = body(response, most).await?;
        Ok((status, wait.filter(|&wait| wait <= WAIT_MAX), body))
    };
    match tokio::time::timeout(patience, read).await {
        Ok(read) => read,
        Err(_) => Err(Failure::NoAnswer(format!(
            "it did not answer within {} seconds",
            patience.as_secs()
        ))),
    }
}

async fn body(mut response: Response, most: usize) -> Result<Vec<u8>, Failure> {
    let mut body = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(piece)) if body.len() + piece.len() > most => {
                return Err(Failure::NoAnswer("its reply is too long".to_owned()));
            }
            Ok(Some(piece)) => body.extend_from_slice(&piece),
            Ok(None) => return Ok(body),
            Err(_) => return Err(Failure::NoAnswer("the connection broke off".to_owned())),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
