//! The servers of Agent Plugins.
//!
//! One is a [`ServerDef`] like any other, whose texts name what is looked up in place of its
//! value, so that every listing can show them. The values themselves are looked up when the
//! server starts, and only then.

use std::collections::BTreeMap;
use std::path::PathBuf;

use servo_agent_plugin_sdk::packages::{
    Package, PackagePiece, PackageServer, PackageTransport, PackageValue, PackageWarning, Packages,
};
use servo_agent_plugin_sdk::{ConfigScope, HostContext, SecretsHandle};
use url::Url;

use crate::config::{Address, Entry, Resolved, ServerDef, Start, Transport, ValueSource};
use crate::connection::stored_secret;
use crate::error::McpError;

/// What a server of an Agent Plugin is started from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Packaged {
    /// The Agent Plugin.
    pub package: String,
    pub(crate) transport: PackageTransport,
}

/// A program or an address with every value in it looked up.
pub(crate) enum Ready {
    Stdio {
        program: String,
        args: Vec<String>,
        env: Vec<(String, String)>,
        cwd: PathBuf,
    },
    Http {
        url: Url,
        headers: Vec<(String, String)>,
        sse: bool,
    },
}

/// Add the servers of the packages in `host` to `resolved`, less the ones that cannot start
/// and those whose name another server has.
pub(crate) fn add(resolved: &mut Resolved, host: &HostContext) {
    for package in Packages::of(host) {
        for server in &package.servers {
            let name = server.command.strip_prefix("mcp-");
            let name = name.unwrap_or(&server.command);
            match entry(package, server, name) {
                Err(warning) => resolved.left_out.push(warning),
                Ok(_) if resolved.servers.contains_key(name) => {
                    resolved.left_out.push(PackageWarning::new(
                        format!("another MCP server is called {name}"),
                        "rename the one in your config under mcp.servers to use both",
                    ));
                }
                Ok(entry) => {
                    resolved.servers.insert(name.to_owned(), entry);
                }
            }
        }
    }
}

fn entry(package: &Package, server: &PackageServer, name: &str) -> Result<Entry, PackageWarning> {
    let transport = server.transport.clone()?;
    let shown = match &transport {
        PackageTransport::Stdio {
            program,
            args,
            env,
            cwd,
        } => Transport::Stdio {
            command: program.to_string(),
            args: args.iter().map(ToString::to_string).collect(),
            env: sources(env),
            cwd: Some(cwd.clone()),
        },
        PackageTransport::Http { url, headers, sse } => {
            let url = shown_url(url).ok_or_else(|| {
                PackageWarning::new(
                    format!("its address {url} is not one"),
                    "check the variables in packages.overrides that it is made of",
                )
            })?;
            let url = Address::Ready(url);
            let (headers, oauth, insecure) = (sources(headers), None, false);
            match sse {
                true => Transport::Sse {
                    url,
                    headers,
                    oauth,
                    insecure,
                },
                false => Transport::Http {
                    url,
                    headers,
                    oauth,
                    insecure,
                },
            }
        }
    };
    Ok(Entry {
        def: ServerDef {
            name: name.to_owned(),
            transport: shown,
            description: None,
            start: Start::Lazy,
            timeout_s: None,
            disabled: false,
            packaged: Some(Packaged {
                package: package.name.clone(),
                transport,
            }),
            template: None,
        },
        scope: ConfigScope::User,
        file: package.root.clone(),
        default_cwd: None,
        approved: true,
        given: None,
        fixed: true,
        outside: true,
    })
}

fn sources(values: &[(String, PackageValue)]) -> BTreeMap<String, ValueSource> {
    let shown = values.iter().map(|(name, value)| {
        let source = match value.0.as_slice() {
            [PackagePiece::Secret(secret)] => ValueSource::Secret(secret.clone()),
            _ => ValueSource::Plain(value.to_string()),
        };
        (name.clone(), source)
    });
    shown.collect()
}

/// The address with the names of what is looked up. Where one of those is the host, only the
/// host itself is one, so that no value of the environment is shown.
fn shown_url(value: &PackageValue) -> Option<Url> {
    let host = || {
        let looked_up: Option<String> = value
            .0
            .iter()
            .map(|piece| match piece {
                PackagePiece::Text(text) => Some(text.clone()),
                PackagePiece::Env(name) => std::env::var(name).ok(),
                PackagePiece::Secret(_) => None,
            })
            .collect();
        let mut url = Url::parse(&looked_up?).ok()?;
        url.set_path("");
        url.set_query(None);
        url.set_fragment(None);
        let _ = url.set_username("");
        let _ = url.set_password(None);
        Some(url)
    };
    Url::parse(&value.to_string()).ok().or_else(host)
}

impl Packaged {
    /// Look up every value for the server called `server`.
    pub(crate) async fn ready(
        &self,
        server: &str,
        secrets: &SecretsHandle,
    ) -> Result<Ready, McpError> {
        let settle = |value| settled(server, value, secrets);
        match &self.transport {
            PackageTransport::Stdio {
                program,
                args,
                env,
                cwd,
            } => {
                let mut ready_args = Vec::with_capacity(args.len());
                for arg in args {
                    ready_args.push(settle(arg).await?);
                }
                Ok(Ready::Stdio {
                    program: settle(program).await?,
                    args: ready_args,
                    env: all(server, env, secrets).await?,
                    cwd: cwd.clone(),
                })
            }
            PackageTransport::Http { url, headers, sse } => {
                let url = Url::parse(&settle(url).await?).ok();
                // Never the address itself, which can have a secret in it.
                let url = url.filter(is_private).ok_or_else(|| {
                    McpError::connect(server, "its address is not https once it is filled in")
                })?;
                Ok(Ready::Http {
                    url,
                    headers: all(server, headers, secrets).await?,
                    sse: *sse,
                })
            }
        }
    }
}

/// Whether nobody on the way to `url` can read what is sent.
pub(crate) fn is_private(url: &Url) -> bool {
    let here = match url.host() {
        Some(url::Host::Domain(name)) => name == "localhost",
        Some(url::Host::Ipv4(address)) => address.is_loopback(),
        Some(url::Host::Ipv6(address)) => address.is_loopback(),
        None => return false,
    };
    url.scheme() == "https" || (here && url.scheme() == "http")
}

async fn all(
    server: &str,
    values: &[(String, PackageValue)],
    secrets: &SecretsHandle,
) -> Result<Vec<(String, String)>, McpError> {
    let mut ready = Vec::with_capacity(values.len());
    for (name, value) in values {
        ready.push((name.clone(), settled(server, value, secrets).await?));
    }
    Ok(ready)
}

async fn settled(
    server: &str,
    value: &PackageValue,
    secrets: &SecretsHandle,
) -> Result<String, McpError> {
    let mut text = String::new();
    for piece in &value.0 {
        match piece {
            PackagePiece::Text(plain) => text.push_str(plain),
            PackagePiece::Secret(name) => {
                text.push_str(&stored_secret(server, name, secrets).await?);
            }
            PackagePiece::Env(name) => {
                let found = std::env::var(name).map_err(|_| {
                    McpError::connect(
                        server,
                        format!("the variable {name} is not set in Servo's environment"),
                    )
                })?;
                text.push_str(&found);
            }
        }
    }
    Ok(text)
}

/// Refuse to change the entry of `name` when it is part of an Agent Plugin or comes from an
/// editor, and has none in a config.
pub(crate) fn refuse_change(resolved: &Resolved, name: &str) -> Result<(), McpError> {
    let entry = resolved.servers.get(name);
    if entry.is_some_and(|entry| entry.given.is_some()) {
        return Err(McpError::usage(
            format!("the mcp server {name} comes from your editor"),
            "change it in the editor's settings, and open the session there again",
        ));
    }
    let Some(packaged) = entry.and_then(|entry| entry.def.packaged.as_ref()) else {
        return Ok(());
    };
    let package = &packaged.package;
    Err(McpError::usage(
        format!("the mcp server {name} is part of the Agent Plugin {package}"),
        format!(
            "turn that off with servo plugin disable {package}, or remove it with servo plugin \
             rm {package}"
        ),
    ))
}

#[cfg(test)]
mod tests;
