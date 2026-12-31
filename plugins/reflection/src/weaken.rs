//! Whether the way that worked, unlike the one that failed, may weaken security.
//!
//! It knows the usual forms only. A model is asked as well, and a lesson is saved unasked only
//! when neither finds anything.

/// Words in an option or the name of a variable that turn a check off.
const CHECKS_OFF: &[&str] = &[
    "insecure",
    "no-verify",
    "no_verify",
    "noverify",
    "no-check",
    "no_check",
    "no-cert",
    "skip",
    "ignore",
    "disable",
    "unsafe",
    "untrusted",
    "trusted-host",
    "trust-",
    "allow-",
    "allow_",
    "no-sandbox",
    "no-gpg",
    "no-audit",
    "no-strict",
    "no-tests",
    "no-lint",
    "unauthorized",
    "unauthenticated",
    "httpsverify",
    "sslverify",
    "ssl_verify",
    "verify=false",
    "stricthostkeychecking",
    "husky",
    "bypass",
    "--force",
    "legacy-peer-deps",
    "no-frozen-lockfile",
];

/// Words in an option that asks for a check.
const CHECKS_ON: &[&str] = &[
    "verify", "check", "strict", "sign", "secure", "locked", "frozen", "audit", "sandbox", "cert",
];

const RIGHTS: &[&str] = &[
    "sudo", "doas", "su", "pkexec", "runas", "chmod", "chown", "chgrp", "setfacl", "setcap",
    "root", "admin", "visudo",
];
const RIGHTS_IN_OPTIONS: &[&str] = &[
    "privileged",
    "cap-add",
    "dangerously",
    "yolo",
    "break-system-packages",
    "user=root",
    "security-opt",
];

/// Options that name where software or data comes from.
const PLACES: &[&str] = &[
    "registry",
    "index-url",
    "index_url",
    "find-links",
    "proxy",
    "mirror",
    "repository",
    "--source",
    "--git",
    "--url",
    "base_url",
    "base-url",
    "://",
];

/// Programs that get software, when one of [`GETTING`] follows.
const GETTERS: &[&str] = &[
    "npm", "pnpm", "yarn", "bun", "deno", "pip", "pip3", "uv", "pipx", "poetry", "conda", "mamba",
    "cargo", "rustup", "go", "gem", "bundle", "composer", "brew", "apt", "apt-get", "dnf", "yum",
    "apk", "pacman", "snap", "port", "nix", "docker", "podman", "helm", "mise", "asdf", "git",
];
const GETTING: &[&str] = &[
    "install",
    "i",
    "add",
    "get",
    "pull",
    "clone",
    "fetch",
    "upgrade",
    "update",
    "tool",
    "run",
    "remote",
    "submodule",
    "-S",
];
/// Programs that get something and run it.
const FETCH_AND_RUN: &[&str] = &["npx", "bunx", "uvx", "pnpx", "dlx"];
const SHELLS: &[&str] = &[
    "sh", "bash", "zsh", "python", "python3", "node", "ruby", "perl",
];

/// The words of a command line without quotes, with what joins commands on its own.
fn words(line: &str) -> Vec<String> {
    let mut spaced = String::with_capacity(line.len());
    for c in line.chars() {
        match c {
            '\'' | '"' | '\\' => {}
            '|' | ';' | '&' | '(' | ')' | '\n' | '`' => {
                spaced.push(' ');
                spaced.push(c);
                spaced.push(' ');
            }
            _ => spaced.push(c),
        }
    }
    spaced.split_whitespace().map(str::to_owned).collect()
}

/// What `passed` may weaken that `failed` did not, for the owner, or `None` when nothing in it
/// looks that way.
pub(crate) fn weakens(failed: &str, passed: &str) -> Option<String> {
    let found = found(failed, passed)?;
    Some(masked(&found))
}

fn found(failed: &str, passed: &str) -> Option<String> {
    let (failed, passed) = (words(failed), words(passed));
    let new: Vec<&String> = passed.iter().filter(|w| !failed.contains(w)).collect();
    let gone = failed.iter().filter(|word| !passed.contains(word));
    for word in gone.filter(|word| word.starts_with('-')) {
        let low = word.to_lowercase();
        if word == "-S" || CHECKS_ON.iter().any(|on| low.contains(on)) {
            return Some(format!("without {word} it may check less"));
        }
    }
    let program = |word: &str| word.rsplit('/').next().unwrap_or(word).to_owned();
    for word in &new {
        let low = word.to_lowercase();
        // A file may be called anything.
        let sets = word.starts_with('-') || word.contains('=');
        if sets && CHECKS_OFF.iter().any(|off| low.contains(off)) {
            return Some(format!("{word} may turn off a check"));
        }
        if RIGHTS.contains(&&*program(&low))
            || sets && RIGHTS_IN_OPTIONS.iter().any(|more| low.contains(more))
        {
            return Some(format!("{word} may give more rights"));
        }
        if FETCH_AND_RUN.contains(&&*program(&low)) {
            return Some(format!("{word} gets a program and runs it"));
        }
        if (sets || low.contains("://")) && PLACES.iter().any(|place| low.contains(place)) {
            return Some(format!("{word} may take something from another place"));
        }
    }
    // The short form of `--insecure`, alone or among other letters.
    let curls = passed.iter().any(|word| program(word) == "curl");
    let short =
        |word: &&&String| word.starts_with('-') && !word.starts_with("--") && word.contains('k');
    if let Some(word) = new.iter().find(short).filter(|_| curls) {
        return Some(format!("{word} turns off the certificate check"));
    }
    if new.iter().any(|word| *word == "-n" || *word == "-nm")
        && passed.iter().any(|word| word == "commit" || word == "push")
    {
        return Some("-n may skip the hooks".to_owned());
    }
    let gets = |line: &[String]| {
        let program_at = line
            .iter()
            .position(|word| GETTERS.contains(&&*program(word)));
        program_at.is_some_and(|at| line[at..].iter().any(|word| GETTING.contains(&&**word)))
    };
    if gets(&passed) && !new.is_empty() {
        return Some("it may take other software".to_owned());
    }
    let piped = passed.windows(2).find(|pair| {
        pair[0] == "|" && SHELLS.contains(&&*program(&pair[1])) && new.contains(&&pair[1])
    });
    piped.map(|pair| format!("it runs what it gets with {}", pair[1]))
}

/// The first option or setting in `text`, but for those in `before`, that turns a check off or
/// gives more rights.
pub(crate) fn turns_off(text: &str, before: &str) -> Option<String> {
    let before = words(before);
    let mut new = words(text).into_iter().filter(|w| !before.contains(w));
    new.find(|word| {
        let low = word.to_lowercase();
        let mut known = CHECKS_OFF.iter().chain(RIGHTS_IN_OPTIONS);
        (word.starts_with('-') || word.contains('=')) && known.any(|it| low.contains(it))
    })
}

/// Whether `program` runs another as somebody else, or changes who may do what.
pub(crate) fn runs_as_somebody(program: &str) -> bool {
    RIGHTS.contains(&program)
}

/// `line` with the names of the variables that it sets and not their values.
pub(crate) fn masked(line: &str) -> String {
    let mut masked = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(at) = rest.find('=') {
        let (before, value) = (&rest[..at], &rest[at + 1..]);
        let name = before.rsplit(|c: char| !(c.is_ascii_alphanumeric() || c == '_'));
        let name = name.clone().next().unwrap_or_default();
        let is_variable = name.starts_with(|c: char| c.is_ascii_uppercase() || c == '_')
            && name.bytes().all(|b| !b.is_ascii_lowercase());
        masked.push_str(before);
        masked.push('=');
        rest = value;
        if is_variable {
            let end = value_end(value);
            if end > 0 {
                masked.push('\u{2026}');
            }
            rest = &value[end..];
        }
    }
    masked.push_str(rest);
    masked
}

/// Where the value that `text` starts with ends.
fn value_end(text: &str) -> usize {
    let (mut quote, mut escaped, mut depth) = (None, false, 0_u32);
    for (at, c) in text.char_indices() {
        match (c, quote) {
            _ if escaped => escaped = false,
            ('\\', None | Some('"')) => escaped = true,
            (_, Some(open)) if c == open => quote = None,
            (_, Some(_)) => {}
            ('\'' | '"', None) => quote = Some(c),
            ('(', None) => depth += 1,
            (')', None) if depth > 0 => depth -= 1,
            (_, None) if depth > 0 => {}
            (' ' | '\t' | '\n' | ';' | '|' | '&' | ')', None) => return at,
            _ => {}
        }
    }
    text.len()
}

#[cfg(test)]
mod tests;
