//! The built-in commands that run without a question in `manual`.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use servo_agent_plugin_sdk::{PermissionMode, PermissionVerdict};

use super::guarding;
use crate::permissions::read_only::names;
use crate::permissions::{Policy, Surroundings, examine};

/// A project, and a folder of tools it cannot write to. The tools are never run.
struct Place {
    _temp: tempfile::TempDir,
    root: PathBuf,
}

const TOOLS: [&str; 38] = [
    "ls", "cat", "head", "tail", "wc", "stat", "file", "du", "df", "basename", "dirname",
    "realpath", "readlink", "which", "date", "uname", "whoami", "grep", "rg", "find", "sort",
    "uniq", "cut", "tr", "diff", "cmp", "comm", "jq", "git", "sed", "awk", "xargs", "env", "make",
    "echo", "true", "printf", "test",
];

fn program(file: &Path) {
    std::fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
    std::fs::write(file, "#!/bin/sh\n").expect("a program");
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).expect("runnable");
}

fn place() -> Place {
    let temp = tempfile::tempdir().expect("a directory");
    let root = std::fs::canonicalize(temp.path()).expect("canonical");
    for tool in TOOLS {
        program(&root.join("tools").join(tool));
    }
    std::fs::create_dir(root.join("work")).expect("work");
    std::fs::create_dir(root.join("scratch")).expect("scratch");
    Place { _temp: temp, root }
}

impl Place {
    fn around(&self) -> Surroundings {
        Surroundings {
            dir: self.root.join("work"),
            checkout: self.root.join("work"),
            writable: vec![self.root.join("scratch")],
            path: Some(self.root.join("tools").into()),
            confined: true,
            ..Surroundings::default()
        }
    }

    fn runs(&self, line: &str) -> bool {
        runs(line, &manual(), &self.around())
    }
}

fn manual() -> Policy {
    Policy {
        mode: PermissionMode::Manual,
        ..Policy::default()
    }
}

/// Whether a line runs without a question.
fn runs(line: &str, policy: &Policy, around: &Surroundings) -> bool {
    examine(line, policy, around).verdict() == PermissionVerdict::Allow
}

/// Each entry with a line it accepts and one it does not.
const ENTRIES: [(&str, &[&str], &[&str]); 36] = [
    ("cd", &["cd src", "cd -P ..", "cd", "cd -"], &["cd -Z x"]),
    ("pwd", &["pwd", "pwd -P"], &["pwd --what"]),
    (
        "ls",
        &[
            "ls",
            "ls -la src src/*.rs",
            "ls --color=never -- -x",
            "ls -1t --sort=size",
        ],
        &["ls --zap", "ls -J"],
    ),
    ("cat", &["cat a b", "cat -n a", "cat -"], &["cat --what a"]),
    (
        "head",
        &[
            "head a",
            "head -n 5 a",
            "head -5 a",
            "head --lines=5 a",
            "head -qn5 a",
        ],
        &["head --what a", "head -n"],
    ),
    (
        "tail",
        &["tail -f a", "tail -n +3 a", "tail -c5 a"],
        &["tail --what"],
    ),
    ("wc", &["wc -l a", "wc -lw"], &["wc --files0-from=a"]),
    ("stat", &["stat -f %z a", "stat -c %s a"], &["stat --what"]),
    (
        "file",
        &["file -b a", "file --mime-type a"],
        &["file -C -m a", "file -z a", "file -p a"],
    ),
    ("du", &["du -sh .", "du -d1 src"], &["du --files0-from=a"]),
    ("df", &["df -h"], &["df --sync"]),
    (
        "echo",
        &["echo", "echo -n a", "echo \"$X\" $? --what", "echo $X"],
        &["echo a > b"],
    ),
    (
        "printf",
        &[
            "printf '%s\\n' \"$X\"",
            "printf x",
            "printf '100%% %5.1f n' 1",
        ],
        &[
            "printf -v x y",
            "printf --what",
            "printf %n PATH",
            "printf 'a%-5ln' PATH",
            "printf \"a$X\" PATH",
        ],
    ),
    ("true", &["true"], &["true > a"]),
    ("false", &["false || true"], &["false > a"]),
    (
        "test",
        &["test -f a", "test \"$X\" = y && true"],
        &["test -f a > b"],
    ),
    (
        "basename",
        &["basename a/b", "basename -s .rs a.rs"],
        &["basename --what"],
    ),
    ("dirname", &["dirname a/b"], &["dirname --what a"]),
    (
        "realpath",
        &["realpath a", "realpath --relative-to=. a"],
        &["realpath --what a"],
    ),
    ("readlink", &["readlink -f a"], &["readlink --what a"]),
    ("which", &["which -a ls"], &["which --read-alias ls"]),
    ("type", &["type -a ls"], &["type --what"]),
    (
        "date",
        &[
            "date",
            "date +%F",
            "date -u -d yesterday '+%s'",
            "date -r 5",
            "date -v+1d +%F",
        ],
        &[
            "date -s 10:00",
            "date --set=10:00",
            "date 01010000",
            "date -f %F 2026-01-01",
            "date $X",
        ],
    ),
    ("uname", &["uname -a"], &["uname -S x"]),
    ("whoami", &["whoami"], &["whoami --what", "whoami x"]),
    (
        "grep",
        &[
            "grep -rn --include='*.rs' foo src",
            "grep -A3 -e foo -- \"$X\"",
            "grep -5 foo a",
            "ls | grep -v foo",
        ],
        &["grep --what foo a", "grep $X a"],
    ),
    (
        "rg",
        &[
            "rg foo",
            "rg -n -g '*.rs' foo src",
            "rg -tjs --hidden foo",
            "rg --files",
        ],
        &[
            "rg --pre cat foo",
            "rg --pre=cat foo",
            "rg --hostname-bin x foo",
            "rg -z foo",
            "rg --search-zip foo",
        ],
    ),
    (
        "find",
        &[
            "find . -name '*.rs' -type f",
            "find src \\( -name a -o ! -path './b/*' \\) -print0",
            "find -L . -maxdepth 2 -newer a -printf '%p\\n'",
            "find . -name \"$X\" -newermt yesterday",
        ],
        &[
            "find . -delete",
            "find . -exec ls {} \\;",
            "find . -execdir cat {} +",
            "find . -ok ls \\;",
            "find . -fprint a",
            "find . -fprintf a %p",
            "find . -fls a",
            "find -files0-from a",
            "find . -what",
        ],
    ),
    (
        "sort",
        &[
            "sort a",
            "sort -k2 -rn a",
            "sort -t, -k 1,2 a",
            "sort --unique a",
        ],
        &[
            "sort -o a a",
            "sort -oa a",
            "sort -ro a a",
            "sort a -o a",
            "sort --output=a a",
            "sort --out=a a",
            "sort --compress-program=x a",
            "sort -S1 a",
            "sort -T . a",
        ],
    ),
    (
        "uniq",
        &["uniq", "uniq -c a", "uniq -f 1 a", "uniq -- \"$X\""],
        &[
            "uniq a b",
            "uniq -c a b",
            "uniq src/*.txt",
            "uniq -- $X",
            "uniq a -c",
            "uniq a --count",
            "uniq -c a -d",
        ],
    ),
    ("cut", &["cut -d: -f1 a", "cut -c 1-3"], &["cut --what a"]),
    ("tr", &["tr a-z A-Z", "tr -d '\\n'"], &["tr --what a b"]),
    (
        "diff",
        &[
            "diff a b",
            "diff -u a b",
            "diff -rq --exclude=x a b",
            "diff -U5 a b",
        ],
        &["diff -l a b", "diff --paginate a b", "diff --to-file=a b"],
    ),
    ("cmp", &["cmp -s a b"], &["cmp --what a b"]),
    ("comm", &["comm -12 a b"], &["comm --what a b"]),
    (
        "jq",
        &[
            "jq . a",
            "jq -r '.a[0]' a",
            "jq --arg x \"$X\" '.a == $x' a",
            "jq -nc '{a: 1}'",
        ],
        &["jq -f a b", "jq --from-file a b", "jq -L . a"],
    ),
];

#[test]
fn an_entry_accepts_the_options_it_names_and_no_others() {
    let place = place();
    let mut wrong = Vec::new();
    for (_, accepted, refused) in ENTRIES {
        for line in accepted {
            if !place.runs(line) {
                wrong.push(format!("{line} asks"));
            }
        }
        for line in refused {
            if place.runs(line) {
                wrong.push(format!("{line} runs"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_list_names_each_entry_once() {
    let names = names();
    for (name, ..) in ENTRIES {
        assert!(names.iter().any(|listed| listed == name), "{name}");
    }
    for command in [
        "status",
        "diff",
        "log",
        "show",
        "blame",
        "rev-parse",
        "ls-files",
    ] {
        assert!(names.contains(&format!("git {command}")), "{command}");
    }
    assert_eq!(names.len(), ENTRIES.len() + 7);
}

#[test]
fn a_command_that_is_not_on_the_list_asks() {
    let place = place();
    for line in [
        "make",
        "sed p a",
        "awk 1 a",
        "ls | xargs cat",
        "env",
        "[ -f a ]",
        "LS",
    ] {
        assert!(!place.runs(line), "{line}");
    }
}

#[test]
fn a_redirection_takes_a_command_off_the_list_unless_it_goes_nowhere() {
    let place = place();
    for line in [
        "ls > /dev/null",
        "ls 2>/dev/null >&2",
        "ls &> /dev/null",
        "ls >/dev/null 2>&1",
        "cat < a",
        "cat <<EOF\nx\nEOF",
        "cat <<< x",
        "echo \"$(ls)\"",
        "{ ls; } 2>&1",
    ] {
        assert!(place.runs(line), "{line}");
    }
    for line in [
        "ls > a",
        "ls >> a",
        "ls >| a",
        "ls 2> a",
        "ls &> a",
        "ls >& a",
        "ls <> a",
        "ls > \"$X\"",
        "ls > /dev/tcp/x/80",
        "cat < /dev/tcp/x/80",
        "cat < /dev/tcp/x/$((80))",
        "cat < \"/dev/$X\"",
        "cat < \"$X\"",
        "{ ls; } > a",
        "( ls ) > a",
        "for x in a; do ls; done > a",
        "ls | cat > a",
    ] {
        assert!(!place.runs(line), "{line}");
    }
}

#[test]
fn an_unknown_word_where_an_option_could_stand_asks() {
    let place = place();
    for line in [
        "cat -- $X",
        "cat -- \"$X\" *",
        "cat \"src/$X\"",
        "cat src/*.rs",
        "head -n \"$X\" a",
        "for f in a b; do cat \"src/$f\"; done",
    ] {
        assert!(place.runs(line), "{line}");
    }
    for line in [
        "cat $X",
        "cat \"$X\"",
        "cat *.rs",
        "cat \"$(ls)\"",
        "cat \"$(ls)/x\"",
        "head -n $X a",
        "ls -$X",
        "cat \"-$X\"",
        "ls {1..3}",
    ] {
        assert!(!place.runs(line), "{line}");
    }
}

#[test]
fn a_line_that_sets_a_variable_asks() {
    let place = place();
    for line in [
        "PATH=./x ls",
        "X=1; ls",
        "ls; X=1",
        "export X=1 && ls",
        "for PATH in ./x; do ls; done",
        "echo $((PATH=1)); ls",
        "echo ${PATH:=x}; ls",
        "env X=1 ls",
    ] {
        let examined = examine(line, &manual(), &place.around());
        assert!(
            examined
                .items
                .iter()
                .any(|item| item.words.first() == Some(&Some("ls".to_owned()))),
            "{line}"
        );
    }
}

#[test]
fn only_the_real_tool_is_on_the_list() {
    let place = place();
    for folder in ["work/bin", "scratch/bin"] {
        program(&place.root.join(folder).join("cat"));
    }
    std::os::unix::fs::symlink(
        place.root.join("work/bin/cat"),
        place.root.join("tools/head"),
    )
    .expect_err("the tool is there");
    std::fs::remove_file(place.root.join("tools/head")).expect("removed");
    std::os::unix::fs::symlink(
        place.root.join("work/bin/cat"),
        place.root.join("tools/head"),
    )
    .expect("a link");
    let path = |folders: &[&str]| {
        let folders = folders.iter().map(|folder| {
            if folder.starts_with("./") || folder.is_empty() {
                PathBuf::from(folder)
            } else {
                place.root.join(folder)
            }
        });
        Surroundings {
            path: Some(std::env::join_paths(folders).expect("a path")),
            ..place.around()
        }
    };
    let manual = manual();
    assert!(runs("cat a", &manual, &path(&["tools", "work/bin"])));
    for folders in [
        &["work/bin", "tools"][..],
        &["scratch/bin", "tools"],
        &["./bin", "tools"],
        &["", "tools"],
        &["nowhere"],
    ] {
        assert!(!runs("cat a", &manual, &path(folders)), "{folders:?}");
    }
    // A link out of the tools leads to something the project holds.
    assert!(!runs("head a", &manual, &place.around()));
    for line in ["./bin/cat a", "bin/cat a", "../tools/cat a"] {
        assert!(!runs(line, &manual, &place.around()), "{line}");
    }
    // One the shell has itself needs no file, but a file of that name is what a
    // wrapper would run.
    assert!(runs("pwd && cd x", &manual, &path(&["nowhere"])));
}

#[test]
fn entries_come_before_the_list_and_config_can_turn_it_off() {
    let place = place();
    let around = place.around();
    for verdict in [PermissionVerdict::Ask, PermissionVerdict::Deny] {
        let policy = Policy {
            mode: PermissionMode::Manual,
            ..guarding(&[("cat", verdict)])
        };
        assert_eq!(examine("ls; cat a", &policy, &around).verdict(), verdict);
        assert!(runs("ls", &policy, &around));
    }
    let off = Policy {
        read_only_commands: false,
        ..manual()
    };
    for line in ["ls", "pwd", "echo a"] {
        assert!(!runs(line, &off, &around), "{line}");
    }
}

#[test]
fn a_ripgrep_config_the_line_could_have_written_takes_rg_off_the_list() {
    use crate::permissions::links::Links;
    use crate::permissions::read_only::trusts_ripgrep_config;
    use crate::permissions::tools::Tools;

    let place = place();
    let around = place.around();
    let links = Links::default();
    let tools = Tools::new(&around, &links);
    let named = |file: &str| Some(place.root.join(file).into_os_string());
    assert!(trusts_ripgrep_config(None, &tools));
    assert!(trusts_ripgrep_config(named("home/ripgreprc"), &tools));
    assert!(!trusts_ripgrep_config(named("work/ripgreprc"), &tools));
    assert!(!trusts_ripgrep_config(Some("ripgreprc".into()), &tools));
}
