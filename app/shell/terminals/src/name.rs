//! What a tab calls the program that runs in it.

use std::process::Command;

/// The program `id` and what it was told first, such as `cargo run`. Nothing when it is gone.
pub fn of(id: u32) -> Option<String> {
    let said = Command::new("/bin/ps")
        .args(["-o", "args=", "-p", &id.to_string()])
        .output()
        .ok()?;
    short(&String::from_utf8_lossy(&said.stdout))
}

fn short(line: &str) -> Option<String> {
    let base = |it: &str| it.rsplit('/').next().unwrap_or(it).to_owned();
    let mut words = line.split_whitespace();
    let program = base(words.next()?.trim_start_matches('-'));
    let first = words.next().filter(|it| !it.starts_with('-')).map(base);
    let all = [Some(program), first].into_iter().flatten();
    Some(
        all.filter(|it| !it.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
    )
    .filter(|it| !it.is_empty())
}

#[cfg(test)]
mod tests {
    use super::short;

    #[test]
    fn a_program_is_named_by_itself_and_its_first_word() {
        let is = |line: &str, name: &str| assert_eq!(short(line).as_deref(), Some(name));
        is("/Users/sam/.cargo/bin/cargo run --release", "cargo run");
        is("vim", "vim");
        is("less -R notes.md", "less");
        is("node /x/node_modules/.bin/vite --host", "node vite");
        is("-zsh", "zsh");
        assert_eq!(short("  \n"), None);
    }
}
