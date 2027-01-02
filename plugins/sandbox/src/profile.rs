//! Renders a layout and a network policy as a seatbelt (SBPL) profile.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use servo_agent_plugin_sdk::{Capabilities, NetworkGrant, NetworkMode, NetworkPolicy};

use crate::grant::DNS_SOCKET;
use crate::layout::{
    Layout, Only, git_write_patterns, is_shared_temp, project_file_pattern, regex_escape,
    ssh_patterns,
};

/// The devices of terminals.
const TERMINALS: &str = "^/dev/(tty|pty|cu\\.)";

/// What every spawn's seatbelt profile of one executor is rendered from.
#[derive(Debug)]
pub(crate) struct Profile {
    pub(crate) layout: Layout,
    pub(crate) policy: NetworkPolicy,
    pub(crate) broker_port: Option<u16>,
}

/// The launchd services ordinary commands and toolchains look up: logging,
/// notifications, preferences, and user lookup. The pasteboard and keychain
/// services stay out so a command cannot read or change them.
pub(crate) const MACH_SERVICES: &[&str] = &[
    "com.apple.system.logger",
    "com.apple.system.notification_center",
    "com.apple.cfprefsd.agent",
    "com.apple.distributed_notifications@1v3",
    "com.apple.bsd.dirhelper",
    "com.apple.system.opendirectoryd.libinfo",
    "com.apple.system.opendirectoryd.membership",
];

/// The ones that a program with a [`ReadScope`](servo_agent_plugin_sdk::ReadScope) can look up.
const CLOSED_MACH_SERVICES: &[&str] = &[
    "com.apple.system.logger",
    "com.apple.system.notification_center",
    "com.apple.system.opendirectoryd.libinfo",
];

/// Whom Apple's own builds ask whether a certificate is good. They read no file of roots.
const APPLE_TRUST: &str = "com.apple.TrustEvaluationAgent";

/// Whom programs that keep no roots of their own ask whether a certificate is good. It can
/// fetch what it needs for that, so only a command that has the whole network may ask it.
pub(crate) const TRUST_SERVICES: [&str; 2] = ["com.apple.trustd.agent", APPLE_TRUST];

/// Where those are, besides in an Xcode.
const APPLE_TOOLS: &[&str] = &["/Library/Developer/CommandLineTools"];

/// What of the system no program starts without, or tells the time without. The libraries of
/// the system come from a cache that takes no permission.
pub(crate) const CLOSED_SYSTEM: &str = "\
(allow file-read* (literal \"/\"))
(allow file-read* (literal \"/dev/null\") (literal \"/dev/random\") (literal \"/dev/urandom\"))
(allow file-write* (literal \"/dev/null\"))
(allow file-read* (literal \"/private/etc/localtime\") (subpath \"/private/var/db/timezone\"))
(allow file-read* (subpath \"/usr/share/zoneinfo\") (subpath \"/usr/share/zoneinfo.default\"))
(allow file-read-metadata (literal \"/etc\") (literal \"/var\") (literal \"/tmp\"))
(allow file-read-metadata (literal \"/usr\") (literal \"/usr/share\"))
(allow file-read-metadata (literal \"/private\") (literal \"/private/etc\"))
(allow file-read-metadata (literal \"/private/var\") (literal \"/private/var/db\"))
";

/// What a shell opens besides, such as for the output of one command as a file of another.
const CLOSED_STREAMS: &str = "\
(allow file-read* (literal \"/dev\") (subpath \"/dev/fd\") (literal \"/dev/zero\"))
(allow file-read* (literal \"/dev/stdin\") (literal \"/dev/stdout\") (literal \"/dev/stderr\"))
";

pub(crate) fn quote(value: &str) -> String {
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

/// Say `verb` of `operation` on what `filter` makes of `path`, in a profile. A refusal is logged
/// as `tagged` says.
fn rule(out: &mut String, tagged: &str, verb: &str, operation: &str, filter: &str, path: &Path) {
    if let Some(text) = path.to_str() {
        let tagged = match verb {
            "deny" => format!(" {tagged}"),
            _ => String::new(),
        };
        let text = quote(text);
        out.push_str(&format!("({verb} {operation} ({filter} {text}){tagged})\n"));
    }
}

/// Every folder above `paths`, once each, since each rule adds to what a spawn
/// costs. The root is left out: it can be neither moved nor cloned.
fn folders_above<'a, P: AsRef<Path> + ?Sized + 'a>(
    paths: impl Iterator<Item = &'a P>,
) -> BTreeSet<&'a Path> {
    paths
        .map(AsRef::as_ref)
        .flat_map(|path| path.ancestors().skip(1))
        .filter(|folder| folder.parent().is_some())
        .collect()
}

/// What of a profile is one spawn's own, besides its grant.
#[derive(Clone, Copy, Default)]
pub(crate) struct Own<'a> {
    /// The folder of a plugin's state that it may write.
    pub(crate) state: Option<&'a Path>,
    /// The ports that it may listen on.
    pub(crate) listen: &'a [u16],
    /// The ports of the web interface, which nobody in the sandbox may be at.
    pub(crate) web: &'a [u16],
    /// Whether it gets no network, whatever was granted, and no cache.
    pub(crate) offline: bool,
}

/// Let the shell make and remove its own files for here-documents in `project`, and nothing else.
///
/// The `bash` of macOS goes by no `TMPDIR` for them. With the folders of the system closed it
/// makes them where it runs, under this name, and removes each before the command starts.
fn here_documents(project: &Path) -> String {
    let Some(project) = project.to_str().map(regex_escape) else {
        return String::new();
    };
    let file = quote(&format!("^{project}/(.*/)?sh-thd-[0-9]+$"));
    let git = quote(&format!("^{project}/(.*/)?\\.[gG][iI][tT]/"));
    format!(
        "(allow file-write-create file-write-data file-write-unlink\n\
         \x20 (require-all (regex {file}) (require-not (regex {git}))))\n"
    )
}

/// The way to the session's `socket`, for the commands that it brings.
fn to_session(socket: &str, tagged: &str) -> String {
    let mut out = String::new();
    let path = socket.trim();
    out.push_str(&format!(
        "(deny file-write* (literal {}) {tagged})\n",
        quote(path)
    ));
    if let Some(parent) = Path::new(path).parent()
        && parent != Path::new("/")
        && is_shared_temp(parent)
        && let Some(parent) = parent.to_str()
    {
        out.push_str(&format!(
            "(deny file-write* (subpath {}) {tagged})\n",
            quote(parent)
        ));
        out.push_str(&format!(
            "(deny file-write* (literal {}) {tagged})\n",
            quote(parent)
        ));
    }
    out.push_str(&format!(
        "(allow network-outbound (remote unix-socket (path {})))\n",
        quote(path)
    ));
    out
}

impl Profile {
    /// The profile of one spawn: every refusal is logged with `tag`, and
    /// `grant` adds to what the policy allows without lifting a protection.
    pub(crate) fn render(
        &self,
        socket: Option<&str>,
        tag: &str,
        grant: Option<&Capabilities>,
        own: Own<'_>,
    ) -> String {
        let Own {
            state: own_state,
            listen,
            web,
            offline,
        } = own;
        let tagged = format!("(with message {})", quote(tag));
        if let Some(only) = &self.layout.only {
            return self.closed(only, socket, &tagged, offline);
        }
        let open = !offline
            && matches!(
                grant.and_then(|grant| grant.network.as_ref()),
                Some(NetworkGrant::Open)
            )
            && self.policy.deny.is_empty();
        debug_assert!(
            self.policy.mode != NetworkMode::Open || self.policy.deny.is_empty(),
            "open network mode cannot enforce deny rules"
        );
        let mut out = format!(
            "(version 1)\n\
             (deny default {tagged})\n\
             (allow process*)\n\
             (allow signal (target same-sandbox))\n\
             (allow sysctl-read)\n"
        );
        // Another process's arguments and environment hold keys Servo keeps out
        // of a command's own. The kernel answers for them when either rule
        // allows and `(deny default)` covers neither, so both are refused by
        // name. `lsof` and the like then see only the command's own processes.
        out.push_str(&format!(
            "(deny sysctl-read (sysctl-name-prefix \"kern.procargs\") {tagged})\n\
             (deny process-info-pidinfo {tagged})\n\
             (allow process-info-pidinfo (target same-sandbox))\n"
        ));
        out.push_str("(allow mach-lookup\n");
        for service in MACH_SERVICES {
            out.push_str(&format!("  (global-name {})\n", quote(service)));
        }
        out.push_str(")\n(allow file-read*)\n");
        // What is typed in a terminal is not the command's to read, in this one or another.
        out.push_str(&format!(
            "(deny file-read-data (regex {}) {tagged})\n",
            quote(TERMINALS)
        ));
        let own_cache = self.layout.caches.own.as_deref();
        for path in &self.layout.writable {
            // It comes later, past what closes Servo's home.
            if Some(path.as_path()) == own_cache {
                continue;
            }
            if let Some(text) = path.to_str() {
                out.push_str(&format!("(allow file-write* (subpath {}))\n", quote(text)));
            }
        }
        // Refused without the tag, so that a build that fails for a reason of its own is not
        // asked about.
        for path in self.layout.caches.unsaid() {
            if let Some(text) = path.to_str() {
                out.push_str(&format!("(deny file-write* (literal {}))\n", quote(text)));
            }
        }
        for path in self.layout.caches.marked() {
            if let Some(text) = path.to_str() {
                out.push_str(&format!(
                    "(deny file-write-xattr (literal {}))\n",
                    quote(text)
                ));
            }
        }
        // Before the protections, so that the later rule wins over a grant.
        for path in grant.iter().flat_map(|grant| &grant.write) {
            out.push_str(&format!("(allow file-write* (subpath {}))\n", quote(path)));
        }
        out.push_str("(allow file-write* (literal \"/dev/null\"))\n");
        out.push_str("(allow file-read* (literal \"/dev/random\") (literal \"/dev/urandom\"))\n");
        for path in &self.layout.protected {
            if let Some(text) = path.to_str() {
                out.push_str(&format!(
                    "(deny file-read* (subpath {}) {tagged})\n",
                    quote(text)
                ));
                out.push_str(&format!(
                    "(deny file-write* (subpath {}) {tagged})\n",
                    quote(text)
                ));
            }
        }
        // `ssh` and git read these before they ask for a key. The folder itself can be looked
        // up, and neither listed nor cloned.
        if let Some(ssh) = &self.layout.ssh
            && let Some(text) = ssh.to_str()
            && let Some(patterns) = ssh_patterns(ssh)
        {
            out.push_str(&format!(
                "(allow file-read-metadata (literal {}))\n",
                quote(text)
            ));
            for pattern in patterns {
                out.push_str(&format!("(allow file-read* (regex {}))\n", quote(&pattern)));
            }
        }
        // Before what opens the session's own directory, where a command may keep lock files.
        for pattern in &self.layout.readable_locks {
            out.push_str(&format!(
                "(deny file-read* (regex {}) {tagged})\n",
                quote(pattern)
            ));
        }
        // The session's own directory stays readable (its notes and logs are the
        // session's work), though not writable outside its private scratch.
        if let Some(path) = &self.layout.own_session
            && let Some(text) = path.to_str()
        {
            out.push_str(&format!("(allow file-read* (subpath {}))\n", quote(text)));
        }
        // Git and `mkdir -p` look up each folder above the one they are given, and stop at one
        // they may not. That such a folder is there says nothing of what it holds.
        for folder in folders_above(own_state.into_iter()) {
            let hidden = |path: &PathBuf| folder.starts_with(path);
            if self.layout.protected.iter().any(hidden)
                && let Some(text) = folder.to_str()
            {
                out.push_str(&format!(
                    "(allow file-read-metadata (literal {}))\n",
                    quote(text)
                ));
            }
        }
        self.deny_writes(&mut out, &tagged);
        let own_cache = own_cache.filter(|_| !offline);
        // The session's private scratch, and what a plugin's own process may write of its
        // state, are carved out of the whole-home and coarse parent protections.
        for path in self
            .layout
            .scratch
            .iter()
            .map(PathBuf::as_path)
            .chain(own_state)
            .chain(own_cache)
        {
            if let Some(text) = path.to_str() {
                // Links too, which the deny of what holds this closed.
                out.push_str(&format!(
                    "(allow file-write* file-link (subpath {}))\n",
                    quote(text)
                ));
            }
        }
        if let Some(project) = &self.layout.here_documents {
            out.push_str(&here_documents(project));
        }
        // Not to be moved, or swapped for a link that the plugin or the next session would then
        // follow.
        for text in own_state
            .iter()
            .chain(&own_cache)
            .filter_map(|path| path.to_str())
        {
            out.push_str(&format!(
                "(deny file-write* (literal {}) {tagged})\n",
                quote(text)
            ));
        }
        for pattern in &self.layout.write_denied_patterns {
            out.push_str(&format!(
                "(deny file-write* (regex {}) {tagged})\n",
                quote(pattern)
            ));
        }
        // A lock is taken on a file that is only open for reading, so a command that could
        // read one of these could have Servo wait for it. After what opens the session's own
        // directory, which holds one.
        for pattern in &self.layout.locks {
            let pattern = quote(pattern);
            out.push_str(&format!("(deny file-read* (regex {pattern}) {tagged})\n"));
            out.push_str(&format!("(deny file-write* (regex {pattern}) {tagged})\n"));
        }
        // Every granted root gets the same git and project-file protections as the
        // workspace: a grant is for ordinary files, never host-run configuration.
        for path in grant.iter().flat_map(|grant| &grant.write) {
            let root = Path::new(path);
            for pattern in git_write_patterns(root)
                .into_iter()
                .chain(project_file_pattern(root))
            {
                out.push_str(&format!(
                    "(deny file-write* (regex {}) {tagged})\n",
                    quote(&pattern)
                ));
            }
        }
        for path in &self.layout.read_deny {
            if let Some(text) = path.to_str() {
                let path = quote(text);
                out.push_str(&format!("(deny file-read* (subpath {path}) {tagged})\n"));
                // A rule names a path, so what it covers must keep that path.
                out.push_str(&format!(
                    "(deny file-write-unlink (subpath {path}) {tagged})\n"
                ));
            }
        }
        for folder in folders_above(self.layout.read_deny.iter()) {
            if let Some(text) = folder.to_str() {
                out.push_str(&format!(
                    "(deny file-write-unlink (literal {}) {tagged})\n",
                    quote(text)
                ));
            }
        }
        // The kernel asks about the folder being cloned and not about what it
        // holds, so a clone would take that along to a name no rule matches.
        // Cloning an unreadable path itself is refused as a read of it.
        let unreadable = self.layout.protected.iter().chain(&self.layout.read_deny);
        for folder in folders_above(unreadable) {
            if let Some(text) = folder.to_str() {
                out.push_str(&format!(
                    "(deny file-clone (literal {}) {tagged})\n",
                    quote(text)
                ));
            }
        }
        if let Some(socket) = socket {
            out.push_str(&to_session(socket, &tagged));
        }
        if open || (!offline && self.policy.mode == NetworkMode::Open) {
            out.push_str(&format!(
                "(allow network-outbound (remote ip))\n\
                 (allow network-inbound (local ip))\n\
                 (allow network-outbound (remote unix-socket (path-literal {})))\n",
                quote(DNS_SOCKET)
            ));
            for socket in self.layout.passages.sockets() {
                if let Some(text) = socket.to_str() {
                    out.push_str(&format!(
                        "(allow network-outbound (remote unix-socket (path-literal {})))\n",
                        quote(text)
                    ));
                }
            }
            for service in TRUST_SERVICES {
                let service = quote(service);
                out.push_str(&format!("(allow mach-lookup (global-name {service}))\n"));
            }
            // For every address, since a rule for `localhost` lets `::ffff:127.0.0.1` through.
            // Without the tag, because no answer of the owner's opens them.
            for port in web {
                out.push_str(&format!(
                    "(deny network-outbound (remote ip \"*:{port}\"))\n\
                     (deny network-bind (local ip \"*:{port}\"))\n\
                     (deny network-inbound (local ip \"*:{port}\"))\n"
                ));
            }
        } else {
            // TCP alone, because that is what `listen` looks at.
            for port in listen.iter().filter(|port| !web.contains(port)) {
                out.push_str(&format!(
                    "(allow network-bind (local tcp \"localhost:{port}\"))\n\
                     (allow network-inbound (local tcp \"localhost:{port}\"))\n"
                ));
            }
            let connect = self.policy.connect_ports().into_iter();
            for port in connect.filter(|port| !offline && !web.contains(port)) {
                out.push_str(&format!(
                    "(allow network-outbound (remote ip \"localhost:{port}\"))\n"
                ));
            }
        }
        if !offline {
            out.push_str(&self.to_broker());
        }
        out
    }

    /// Refuse writes to what no command may write, whatever was opened before.
    fn deny_writes(&self, out: &mut String, tagged: &str) {
        for path in &self.layout.write_denied {
            if let Some(text) = path.to_str() {
                let mut filter = format!("(subpath {})", quote(text));
                // An exception in the deny itself, not a later allow, which would
                // also lift every other rule about what the worktree holds.
                let held = self.layout.own_folder.iter().chain(&self.layout.opened);
                let held: String = held
                    .filter(|folder| folder.starts_with(path))
                    .filter_map(|folder| folder.to_str())
                    .map(|folder| format!(" (require-not (subpath {}))", quote(folder)))
                    .collect();
                if !held.is_empty() {
                    filter = format!("(require-all {filter}{held})");
                }
                // A hard link would be a name of the same file that no rule here matches.
                out.push_str(&format!("(deny file-write* file-link {filter} {tagged})\n"));
            }
        }
        for path in &self.layout.write_denied_entries {
            if let Some(text) = path.to_str() {
                out.push_str(&format!(
                    "(deny file-write* (literal {}) {tagged})\n",
                    quote(text)
                ));
            }
        }
    }

    /// The way to the broker, when the policy has one.
    fn to_broker(&self) -> String {
        let port = self.broker_port;
        let port = port.filter(|_| self.policy.mode == NetworkMode::Allowlist);
        port.map_or_else(String::new, |port| {
            format!("(allow network-outbound (remote ip \"localhost:{port}\"))\n")
        })
    }

    /// The profile of a spawn that can read `only` that, and write its temporary files and, when
    /// that is where it works, the workspace. Nothing is granted to one, and it reaches no host
    /// but through the broker.
    fn closed(&self, only: &Only, socket: Option<&str>, tagged: &str, offline: bool) -> String {
        let mut out = format!(
            "(version 1)\n\
             (deny default {tagged})\n\
             (allow process-fork)\n\
             (allow process-exec)\n\
             (allow signal (target same-sandbox))\n\
             (allow sysctl-read)\n\
             (deny sysctl-read (sysctl-name-prefix \"kern.procargs\") {tagged})\n\
             (deny process-info-pidinfo {tagged})\n\
             (allow process-info-pidinfo (target same-sandbox))\n"
        );
        let apple = |path: &PathBuf| {
            APPLE_TOOLS.iter().any(|folder| path.starts_with(folder))
                || path.to_string_lossy().contains(".app/Contents/Developer/")
        };
        let trust = self.broker_port.is_some() && only.paths.iter().any(apple);
        for service in CLOSED_MACH_SERVICES
            .iter()
            .chain(trust.then_some(&APPLE_TRUST))
        {
            out.push_str(&format!(
                "(allow mach-lookup (global-name {}))\n",
                quote(service)
            ));
        }
        out.push_str(CLOSED_SYSTEM);
        if only.in_workspace {
            out.push_str(CLOSED_STREAMS);
        }
        let own_folder = self.layout.own_folder.iter();
        let opened: Vec<&PathBuf> = own_folder.filter(|_| only.in_workspace).collect();
        let works_in = self.layout.writable.iter().filter(|_| only.in_workspace);
        let works_in: Vec<&PathBuf> = works_in.collect();
        for path in &only.paths {
            rule(&mut out, tagged, "allow", "file-read*", "subpath", path);
        }
        for link in &only.links {
            rule(&mut out, tagged, "allow", "file-read*", "literal", link);
        }
        for path in &works_in {
            rule(&mut out, tagged, "allow", "file-write*", "subpath", path);
        }
        let kept = self.layout.protected.iter().chain(&self.layout.readable);
        for path in kept.chain(&self.layout.read_deny) {
            rule(&mut out, tagged, "deny", "file-read*", "subpath", path);
            if only.in_workspace {
                rule(&mut out, tagged, "deny", "file-write*", "subpath", path);
            }
        }
        if only.in_workspace {
            self.deny_writes(&mut out, tagged);
        }
        for path in &opened {
            rule(&mut out, tagged, "allow", "file-read*", "subpath", path);
            rule(
                &mut out,
                tagged,
                "allow",
                "file-write* file-link",
                "subpath",
                path,
            );
        }
        for path in &only.of_session {
            rule(&mut out, tagged, "allow", "file-read*", "subpath", path);
        }
        for path in &self.layout.scratch {
            rule(&mut out, tagged, "allow", "file-read*", "subpath", path);
            rule(&mut out, tagged, "allow", "file-write*", "subpath", path);
            // Not to be moved, or swapped for a link that the next spawn would follow.
            rule(&mut out, tagged, "deny", "file-write*", "literal", path);
        }
        if only.in_workspace {
            for path in &opened {
                rule(&mut out, tagged, "deny", "file-write*", "literal", path);
            }
            for pattern in &self.layout.write_denied_patterns {
                let pattern = quote(pattern);
                out.push_str(&format!("(deny file-write* (regex {pattern}) {tagged})\n"));
            }
        }
        // A program looks up each folder above the file that it opens. That one is there says
        // nothing of what it holds.
        let named = only.paths.iter().chain(&only.links);
        let named = named.chain(&only.of_session).chain(opened);
        for folder in folders_above(named.chain(&self.layout.scratch)) {
            rule(
                &mut out,
                tagged,
                "allow",
                "file-read-metadata",
                "literal",
                folder,
            );
        }
        for pattern in &self.layout.locks {
            let pattern = quote(pattern);
            out.push_str(&format!("(deny file-read* (regex {pattern}) {tagged})\n"));
            if only.in_workspace {
                out.push_str(&format!("(deny file-write* (regex {pattern}) {tagged})\n"));
            }
        }
        if let Some(socket) = socket.filter(|_| only.in_workspace) {
            out.push_str(&to_session(socket, tagged));
        }
        if !offline || !only.in_workspace {
            out.push_str(&self.to_broker());
        }
        out
    }
}
