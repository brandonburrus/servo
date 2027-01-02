//! The sites that a page may load from: those that the owner let it, and those of the config.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Value, json};
use servo_agent_plugin_sdk::{Error, HostPort, NarrowRule, PluginConfig, Result};

/// How many sites one page has at most.
pub(crate) const SITES_MOST: usize = 20;

/// A project can only take sites away.
pub(crate) const NARROW: &[NarrowRule] = &[NarrowRule::deny_only("sites")];

/// The block as written.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Raw {
    sites: BTreeMap<String, Says>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Says {
    Allow,
    Deny,
}

/// What the config may hold.
pub(crate) fn schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "sites": {
                "type": "object",
                "description": "Sites that every page that the model shows may load from without \
                                asking, and sites that none may, such as `{\"cdn.jsdelivr.net\": \
                                \"allow\", \"*.ads.example\": \"deny\"}`. A page can also send \
                                there what it holds. A project file may only deny.",
                "additionalProperties": { "enum": ["allow", "deny"] },
            },
        },
    })
}

/// What the config says of sites.
#[derive(Debug, Default)]
pub(crate) struct Sites(Vec<(HostPort, Says)>);

impl Sites {
    pub(crate) fn of(config: &PluginConfig) -> Result<Self> {
        let raw: Raw = config.parse()?;
        let sites = raw.sites.into_iter().map(|(text, says)| {
            let named = site_of(text.strip_prefix("*.").unwrap_or(&text));
            let site = named.and_then(|_| HostPort::parse(&text));
            let site = site.filter(|_| !text.contains("://")).ok_or_else(|| {
                Error::Invalid(format!(
                    "{}.sites has {text:?}, which is no site: name one such as cdn.jsdelivr.net \
                     or *.example.com, without a port",
                    crate::ID
                ))
            })?;
            Ok((site, says))
        });
        sites.collect::<Result<_>>().map(Self)
    }

    /// Whether the config lets every page load from `site`, or none. A denial wins.
    pub(crate) fn says(&self, site: &str) -> Option<bool> {
        let named = self.0.iter().filter(|(rule, _)| rule.matches(site, 443));
        named
            .map(|(_, says)| *says == Says::Allow)
            .reduce(|a, b| a && b)
    }

    /// Where a page may go that the owner let go to `given`.
    pub(crate) fn reached(&self, given: &[String]) -> Vec<String> {
        let allowed = self.0.iter().filter(|(_, says)| *says == Says::Allow);
        let allowed = allowed.map(|(rule, _)| &rule.host);
        let mut all: Vec<String> = Vec::new();
        for site in given.iter().chain(allowed) {
            if !self.is_denied_in(site) && !all.contains(site) {
                all.push(site.clone());
            }
        }
        all
    }

    /// Whether `site` is denied, or something below it when it stands for all names there. The
    /// policy of a page cannot leave one out of those.
    fn is_denied_in(&self, site: &str) -> bool {
        let Some(below) = site.strip_prefix("*.") else {
            return self.says(site) == Some(false);
        };
        let mut denied = self.0.iter().filter(|(_, says)| *says == Says::Deny);
        denied.any(|(rule, _)| {
            let name = rule.host.strip_prefix("*.").unwrap_or(&rule.host);
            let is_around = rule.host.starts_with("*.")
                && (below == name || below.ends_with(&format!(".{name}")));
            is_around || name.ends_with(&format!(".{below}"))
        })
    }
}

/// The site that `text` names, as `cdn.example.com` or with `https://` in front: a whole host name
/// on the internet, and no address in numbers.
pub(crate) fn site_of(text: &str) -> Option<String> {
    let name = text.strip_prefix("https://").unwrap_or(text);
    let name = name.strip_suffix('/').unwrap_or(name);
    let site = HostPort::parse(name)?;
    let last = site.host.rsplit_once('.')?.1;
    let is_fine = |it: u8| it.is_ascii_lowercase() || it.is_ascii_digit() || b"-.".contains(&it);
    let is_site = site.port.is_none()
        && site.host.bytes().all(is_fine)
        && last.starts_with(|it: char| it.is_ascii_lowercase())
        && last != "localhost";
    is_site.then_some(site.host)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sites(config: &Value) -> Result<Sites> {
        Sites::of(&PluginConfig::new(config.as_object().unwrap().clone()))
    }

    #[test]
    fn a_site_is_a_whole_host_name() {
        for (text, site) in [
            ("cdn.jsdelivr.net", "cdn.jsdelivr.net"),
            ("https://Fonts.Example.com/", "fonts.example.com"),
            ("xn--bcher-kva.example", "xn--bcher-kva.example"),
        ] {
            assert_eq!(site_of(text).as_deref(), Some(site), "{text}");
        }
        for text in [
            "",
            "*",
            "*.example.com",
            "localhost",
            "a.localhost",
            "127.0.0.1",
            "127.1",
            "0x7f.0x1",
            "[::1]",
            "a.example:8443",
            "http://a.example",
            "a.example/b",
            "a.example;",
            "a b.example",
            "a.example https://b.example",
            "a_b.example",
        ] {
            assert_eq!(site_of(text), None, "{text}");
        }
    }

    #[test]
    fn the_config_settles_sites_and_a_denial_wins() {
        let it = sites(&json!({"sites": {
            "cdn.test": "allow", "*.a.test": "allow", "ads.a.test": "deny", "*.b.test": "allow",
            "*.evil.test": "deny", "*.in.evil.test": "allow",
        }}))
        .unwrap();
        assert_eq!(it.says("cdn.test"), Some(true));
        assert_eq!(it.says("ads.a.test"), Some(false));
        assert_eq!(it.says("x.evil.test"), Some(false));
        assert_eq!(it.says("other.test"), None);
        let given = ["own.test", "x.evil.test", "cdn.test"].map(str::to_owned);
        // `*.a.test` cannot be had without what is denied below it.
        assert_eq!(it.reached(&given), ["own.test", "cdn.test", "*.b.test"]);
        assert!(Sites::default().reached(&[]).is_empty());
    }

    #[test]
    fn a_config_that_names_no_site_is_refused() {
        for wrong in [
            json!({"sites": {"localhost": "allow"}}),
            json!({"sites": {"a.test:8080": "deny"}}),
            json!({"sites": {"https://a.test": "allow"}}),
            json!({"sites": {"a.test": "ask"}}),
            json!({"other": 1}),
        ] {
            assert!(sites(&wrong).is_err(), "{wrong}");
        }
        assert!(sites(&json!({})).is_ok());
    }
}
