//! What the MCP Apps extension adds to a tool and a resource: that the tool brings a page, who
//! may call it, and which sites the page needs.
//!
//! The standard is version 2026-01-26 of
//! <https://github.com/modelcontextprotocol/ext-apps>.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rmcp::model::{ExtensionCapabilities, JsonObject, MetaObject, ResourceContents, Tool};
use serde_json::{Value, json};
use servo_agent_plugin_sdk::protocol::connection::McpViewSites;
use url::Host;

const EXTENSION: &str = "io.modelcontextprotocol/ui";
const MEDIA: &str = "text/html;profile=mcp-app";

/// The most bytes of one page.
pub(super) const PAGE_MOST: usize = 10 * 1024 * 1024;

/// The most sites of each kind. The owner has to read them all.
const SITES_MOST: usize = 20;

/// What the handshake says while an app that shows the pages is there.
pub(crate) fn capability() -> ExtensionCapabilities {
    let mut settings = JsonObject::new();
    settings.insert("mimeTypes".to_owned(), json!([MEDIA]));
    ExtensionCapabilities::from([(EXTENSION.to_owned(), settings)])
}

fn ui(meta: Option<&MetaObject>) -> Option<&JsonObject> {
    meta?.0.get("ui")?.as_object()
}

/// The address of the page that `tool` brings.
pub(crate) fn page_of(tool: &Tool) -> Option<&str> {
    let meta = tool.meta.as_ref();
    let named = ui(meta).and_then(|ui| ui.get("resourceUri"));
    // The name that it had before the standard was final.
    let before = || meta?.0.get("ui/resourceUri");
    let uri = named.or_else(before)?.as_str()?;
    uri.starts_with("ui://").then_some(uri)
}

fn is_visible_to(tool: &Tool, who: &str) -> bool {
    let to = ui(tool.meta.as_ref()).and_then(|ui| ui.get("visibility")?.as_array());
    to.is_none_or(|to| to.iter().any(|it| it == who))
}

/// Whether the model may call `tool`. One that it may not is for a page.
pub(crate) fn is_for_model(tool: &Tool) -> bool {
    is_visible_to(tool, "model")
}

/// Whether a page of the same server may call `tool`.
pub(crate) fn is_for_view(tool: &Tool) -> bool {
    is_visible_to(tool, "app")
}

/// A page as its server sent it.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Page {
    pub(super) html: String,
    pub(super) prefers_border: Option<bool>,
    pub(super) sites: McpViewSites,
}

/// The page in what a server answered for its address.
///
/// # Errors
///
/// Why it is none that can be shown.
pub(super) fn read(contents: &[ResourceContents]) -> Result<Page, String> {
    let (media, html, meta) = match contents.first() {
        Some(ResourceContents::TextResourceContents {
            mime_type,
            text,
            meta,
            ..
        }) => (mime_type, text.clone(), meta),
        Some(ResourceContents::BlobResourceContents {
            mime_type,
            blob,
            meta,
            ..
        }) => {
            let bytes = STANDARD.decode(blob).ok();
            let text = bytes.and_then(|bytes| String::from_utf8(bytes).ok());
            (mime_type, text.ok_or("its page is not text")?, meta)
        }
        _ => return Err("the server sent no page".to_owned()),
    };
    if !media
        .as_deref()
        .is_some_and(|it| it.starts_with("text/html"))
    {
        return Err("its page is not HTML".to_owned());
    }
    if html.len() > PAGE_MOST {
        return Err("its page is larger than 10 MB".to_owned());
    }
    let ui = ui(meta.as_ref());
    let csp = ui.and_then(|ui| ui.get("csp"));
    let of = |kind: &str| sites(csp.and_then(|csp| csp.get(kind)));
    let mut wanted = McpViewSites::default();
    wanted.connect = of("connectDomains");
    wanted.resources = of("resourceDomains");
    Ok(Page {
        html,
        prefers_border: ui.and_then(|ui| ui.get("prefersBorder")?.as_bool()),
        sites: wanted,
    })
}

/// The sites in a list of a server that a page may be let reach. One that is not plainly a site
/// out there is left out, so it stays closed: these become part of a policy.
fn sites(declared: Option<&Value>) -> Vec<String> {
    let declared = declared.and_then(Value::as_array).into_iter().flatten();
    let mut sites = Vec::new();
    for site in declared.filter_map(|it| site(it.as_str()?)) {
        if !sites.contains(&site) && sites.len() < SITES_MOST {
            sites.push(site);
        }
    }
    sites
}

/// `text` as a source of a policy, when it names one site or those below one.
fn site(text: &str) -> Option<String> {
    let (scheme, rest) = text.split_once("://")?;
    if !matches!(scheme, "https" | "wss") {
        return None;
    }
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let (host, port) = match rest.rsplit_once(':') {
        Some((host, port)) => (host, Some(port.parse::<u16>().ok()?)),
        None => (rest, None),
    };
    let host = host.to_ascii_lowercase();
    let (below, name) = match host.strip_prefix("*.") {
        Some(name) => ("*.", name),
        None => ("", host.as_str()),
    };
    let is_label = |label: &str| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|it| it.is_ascii_alphanumeric() || it == b'-')
    };
    let is_name = name.len() <= 253 && name.contains('.') && name.split('.').all(is_label);
    // No number, and nothing that only this computer or its network knows.
    let is_near = [".localhost", ".local", ".internal"]
        .iter()
        .any(|end| name.ends_with(end));
    if !is_name || is_near || !matches!(Host::parse(name), Ok(Host::Domain(_))) {
        return None;
    }
    let port = port.map_or(String::new(), |port| format!(":{port}"));
    Some(format!("{scheme}://{below}{name}{port}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(meta: Value) -> Tool {
        let tool = json!({ "name": "t", "inputSchema": { "type": "object" }, "_meta": meta });
        serde_json::from_value(tool).unwrap()
    }

    #[test]
    fn a_tool_says_which_page_it_brings_and_who_may_call_it() {
        for (meta, page) in [
            (
                json!({ "ui": { "resourceUri": "ui://a/b" } }),
                Some("ui://a/b"),
            ),
            (json!({ "ui/resourceUri": "ui://a/c" }), Some("ui://a/c")),
            (
                json!({ "ui": { "resourceUri": "https://a.example" } }),
                None,
            ),
            (json!({ "ui": "ui://a" }), None),
            (json!({}), None),
        ] {
            assert_eq!(page_of(&tool(meta.clone())), page, "{meta}");
        }
        for (to, model, view) in [
            (json!(null), true, true),
            (json!(["app"]), false, true),
            (json!(["model"]), true, false),
            (json!(["model", "app"]), true, true),
        ] {
            let tool = tool(json!({ "ui": { "visibility": to } }));
            assert_eq!((is_for_model(&tool), is_for_view(&tool)), (model, view));
        }
    }

    #[test]
    fn only_sites_out_there_can_be_asked_for() {
        for (text, as_source) in [
            ("https://a.example", Some("https://a.example")),
            ("https://A.example/", Some("https://a.example")),
            (
                "wss://live.a.example:8443",
                Some("wss://live.a.example:8443"),
            ),
            ("https://*.a.example", Some("https://*.a.example")),
            ("http://a.example", None),
            ("https://*", None),
            ("https://*.com", None),
            ("https://localhost", None),
            ("https://a.localhost", None),
            ("https://printer.local", None),
            ("https://127.0.0.1", None),
            ("https://0x7f.1", None),
            ("https://[::1]", None),
            ("https://a.example/path", None),
            ("https://u@a.example", None),
            ("https://a.example; script-src *", None),
            ("https://a.example:x", None),
            ("data:", None),
        ] {
            assert_eq!(site(text).as_deref(), as_source, "{text}");
        }
        let many: Vec<String> = (0..50).map(|it| format!("https://a{it}.example")).collect();
        assert_eq!(sites(Some(&json!(many))).len(), SITES_MOST);
    }

    #[test]
    fn a_page_comes_as_text_or_packed() {
        let of = |content: Value| read(&[serde_json::from_value(content).unwrap()]);
        let meta = json!({ "ui": {
            "prefersBorder": false,
            "csp": { "connectDomains": ["https://a.example"], "frameDomains": ["https://b.example"] },
        } });
        let page = of(json!({ "uri": "ui://a", "mimeType": MEDIA, "text": "<p>a", "_meta": meta }));
        let page = page.unwrap();
        assert_eq!(
            (page.html.as_str(), page.prefers_border),
            ("<p>a", Some(false))
        );
        assert_eq!(page.sites.connect, ["https://a.example"]);
        assert!(page.sites.resources.is_empty());
        let packed = of(json!({ "uri": "ui://a", "mimeType": MEDIA, "blob": "PHA+YQ==" }));
        assert_eq!(packed.unwrap().html, "<p>a");
        for (content, why) in [
            (json!({ "uri": "ui://a", "text": "a" }), "not HTML"),
            (
                json!({ "uri": "ui://a", "mimeType": MEDIA, "blob": "/w==" }),
                "not text",
            ),
            (
                json!({ "uri": "ui://a", "mimeType": MEDIA, "text": "a".repeat(PAGE_MOST + 1) }),
                "larger",
            ),
        ] {
            assert!(of(content).unwrap_err().contains(why), "{why}");
        }
        assert!(read(&[]).is_err());
        assert!(capability()[EXTENSION]["mimeTypes"][0] == MEDIA);
    }
}
