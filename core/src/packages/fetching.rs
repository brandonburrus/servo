//! Which programs fetch the code they run at the moment they start.

use super::contents::Stdio;

/// Whether `server` starts a program that takes the newest code from a registry each time,
/// so that what runs can change after the owner approved it.
///
/// It knows the usual runners. One that it does not know is not told apart from any other
/// program, so this is a help to the owner and no check.
#[must_use]
pub fn fetches_newest(server: &Stdio) -> bool {
    let program = server.command.rsplit('/').next().unwrap_or_default();
    let mut words = server.args.iter().map(String::as_str);
    let mut subcommand = |expected: &[&str]| words.next().is_some_and(|it| expected.contains(&it));
    let runs = match program {
        "npx" | "bunx" | "pnpx" | "uvx" => true,
        "npm" => subcommand(&["exec", "x"]),
        "bun" => subcommand(&["x"]),
        "pnpm" | "yarn" => subcommand(&["dlx"]),
        "pipx" => subcommand(&["run"]),
        "uv" => subcommand(&["tool"]) && subcommand(&["run"]),
        "docker" | "podman" => subcommand(&["run"]),
        _ => return false,
    };
    if !runs {
        return false;
    }
    if matches!(program, "docker" | "podman") {
        return !server.args.iter().any(|word| word.contains("@sha256:"));
    }
    // The package is the first word that is no option, or what `--package` and its like name.
    // An option whose value is a word of its own can hide it, which then warns once too often.
    let named = words.find(|word| !word.starts_with('-'));
    !named.is_some_and(is_pinned)
}

/// Whether `package`, as a runner takes it, names one version.
fn is_pinned(package: &str) -> bool {
    let version = match package.split_once("==") {
        Some((_, version)) => version,
        // A scope starts with an `@` too.
        None => match package.rfind('@') {
            Some(at) if at > 0 => &package[at + 1..],
            _ => return false,
        },
    };
    let numbers = version.split(['-', '+']).next().unwrap_or_default();
    numbers.split('.').count() >= 3
        && numbers
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_runner_without_one_version_is_told() {
        for (line, newest) in [
            ("npx -y server", true),
            ("npx -y @scope/server@latest", true),
            ("npx -y @scope/server@^1.2.3", true),
            ("npx -y @scope/server@1", true),
            ("npx -y @scope/server@1.2.3", false),
            ("/usr/bin/npx server@1.2.3-beta.1", false),
            ("npm exec server", true),
            ("npm start", false),
            ("bun x server@1.2.3", false),
            ("bun run x", false),
            ("pnpm dlx server", true),
            ("uvx server==1.2.3", false),
            ("uvx server", true),
            ("uv tool run server", true),
            ("uv run server.py", false),
            ("pipx run server", true),
            ("docker run -i image:latest", true),
            ("docker run -i image@sha256:abc", false),
            ("node server.js", false),
        ] {
            let mut words = line.split(' ').map(str::to_owned);
            let server = Stdio {
                command: words.next().unwrap(),
                args: words.collect(),
                ..Stdio::default()
            };
            assert_eq!(fetches_newest(&server), newest, "{line}");
        }
    }
}
