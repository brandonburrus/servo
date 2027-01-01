//! Holding what is read from a line to what `bash` runs of it.
//!
//! The lines are made here, from a few programs that only note how they were
//! called. `bash` runs them in an empty folder with nothing else on its `PATH`.
//! It is never given text from anywhere else.

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use proptest::prelude::*;

use super::{around, commands_in, guarding};
use crate::permissions::examine;

/// The programs a line may name. The last one fails.
const PROGRAMS: [&str; 4] = ["aa", "bb", "cc", "ff"];

/// Notes its name and its arguments in a file of its own, so two running at once
/// do not mix.
const RECORDER: &str = "#!/bin/sh\n\
    said=${0##*/}\n\
    for word; do said=\"$said\u{1f}$word\"; done\n\
    printf '%s' \"$said\" > \"$RECORD/$$\"\n\
    [ \"${0##*/}\" != ff ]\n";

/// Ends a shell whose functions call each other more than 32 deep. A function
/// that is made here can call itself, and would do so for good. `FUNCNEST` says
/// the same, but the `bash` of macOS is older than it.
const NESTING_ENDS: &str = "set -T; trap '((${#FUNCNAME[@]} > 32)) && { wait; exit; }' DEBUG";

struct Bench {
    folder: tempfile::TempDir,
}

fn bench() -> &'static Bench {
    static BENCH: OnceLock<Bench> = OnceLock::new();
    BENCH.get_or_init(|| {
        use std::os::unix::fs::PermissionsExt as _;
        let folder = tempfile::tempdir().expect("a directory");
        let bin = folder.path().join("bin");
        std::fs::create_dir(&bin).expect("bin");
        for name in PROGRAMS {
            let program = bin.join(name);
            std::fs::write(&program, RECORDER).expect("a program");
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
                .expect("runnable");
        }
        Bench { folder }
    })
}

/// Every program `bash` runs for `line`, each as its words.
fn ran(line: &str) -> Vec<Vec<String>> {
    let work = tempfile::tempdir().expect("a directory");
    let record = work.path().join("record");
    let folder = work.path().join("work");
    for folder in [&record, &folder] {
        std::fs::create_dir(folder).expect("a folder");
    }
    for name in ["x1", "y1"] {
        std::fs::write(folder.join(name), "").expect("a file");
    }
    let mut child = Command::new("/bin/bash")
        .arg("-c")
        .arg(format!("{NESTING_ENDS}\n{line}\nwait"))
        .current_dir(&folder)
        .env_clear()
        .env("PATH", bench().folder.path().join("bin"))
        .env("RECORD", &record)
        .env("HOME", "/home/me")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("bash");
    let started = Instant::now();
    while child.try_wait().expect("bash is waited for").is_none() {
        if started.elapsed() > Duration::from_secs(60) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("bash did not end: {line:?}");
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    read_record(&record)
}

fn read_record(record: &Path) -> Vec<Vec<String>> {
    std::fs::read_dir(record)
        .expect("the record")
        .map(|call| std::fs::read(call.expect("a call").path()).expect("what was called"))
        // Bash does not wait for a process it substituted, so one may have only
        // begun to say what it is.
        .filter(|call| !call.is_empty())
        .map(|call| {
            String::from_utf8_lossy(&call)
                .split('\u{1f}')
                .map(str::to_owned)
                .collect()
        })
        .collect()
}

/// Whether what was read of a command may come to `words`. An unknown word may be
/// any number of them.
fn may_be(read: &[Option<String>], words: &[String]) -> bool {
    match (read, words) {
        ([], []) => true,
        ([None, rest @ ..], _) => {
            may_be(rest, words) || !words.is_empty() && may_be(read, &words[1..])
        }
        ([Some(known), rest @ ..], [word, words @ ..]) => known == word && may_be(rest, words),
        _ => false,
    }
}

/// Fail when `bash` runs something of `line` that reading it did not find.
fn hold(line: &str) {
    let policy = guarding(&[("never-run", servo_agent_plugin_sdk::PermissionVerdict::Ask)]);
    let examined = examine(line, &policy, &around());
    if examined.unreadable.is_some() {
        return;
    }
    for words in ran(line) {
        assert!(
            examined
                .commands
                .iter()
                .any(|command| may_be(command, &words)),
            "bash ran {words:?}, which is not in {:?}\nline: {line:?}",
            commands_in(&examined)
        );
    }
}

/// `text` in single quotes, which is how code is put inside code.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// A program's name, in one of the ways a shell lets it be written.
fn name() -> impl Strategy<Value = String> {
    (0..PROGRAMS.len(), 0..9_usize).prop_map(|(program, way)| {
        let name = PROGRAMS[program];
        let (first, last) = name.split_at(1);
        match way {
            0 => format!("'{first}'{last}"),
            1 => format!("{first}\"{last}\""),
            2 => format!("\\{name}"),
            3 => format!("{first}\\\n{last}"),
            4 => format!("$'\\x{:x}'{last}", first.as_bytes()[0]),
            5 => format!("{first}''{last}"),
            _ => name.to_owned(),
        }
    })
}

fn plain_word() -> impl Strategy<Value = String> {
    prop::sample::select(vec![
        "x",
        "-f",
        "x1",
        "'a b'",
        "\"a  b\"",
        "a\\ b",
        "''",
        "*",
        "?1",
        "[xy]1",
        "'*'",
        "$U",
        "\"$U\"",
        "$HOME/x",
        "\"${HOME}\"",
        "$((1 + 2))",
        "~",
        "'~'",
        "~/x",
        "{x,y}",
        "{x,'y z'}",
        "x{1,{2,3}}y",
        "{x}",
        "{x,y",
        "x}",
        "$'a\\nb'",
        "$'\\'x'",
        "a#b",
        "a=b",
        "$?",
        "$",
        "\"$\"",
        "\\\\",
        "\"\\x\"",
        "%",
        "!",
        "}",
        "if",
        "esac",
        "x\"y\"'z'",
        "{1..3}",
        "${U:-x}",
        "\"${U:-a b}\"",
        "${#U}",
        "\\#",
        "-",
        "--",
        "\"\"",
        "{,x}",
        "'{x,y}'",
        "\"{x,y}\"",
        "x\\\ny",
    ])
    .prop_map(str::to_owned)
}

/// A word, with `list` run inside it when it can be.
fn word(list: BoxedStrategy<String>) -> impl Strategy<Value = String> {
    prop_oneof![
        8 => plain_word(),
        1 => (list, 0..12_usize).prop_map(|(list, way)| {
            let plain = !list.contains(['`', '\\', '"', '\'']);
            match way {
                0 => format!("\"$({list}\n)\""),
                1 if plain => format!("`{list}`"),
                2 if plain => format!("\"`{list}`\""),
                3 => format!("${{U:-$({list}\n)}}"),
                4 => format!("\"${{U:-$({list}\n)}}\""),
                5 => format!("x$({list}\n)y"),
                6 => format!("{{x,$({list}\n)}}"),
                7 => format!("<({list}\n)"),
                8 => format!("${{U#$({list}\n)}}"),
                9 => format!("\"$({list} # it is\n)\""),
                _ => format!("$({list}\n)"),
            }
        }),
    ]
}

fn simple(list: BoxedStrategy<String>) -> impl Strategy<Value = String> {
    let assignment = prop::option::weighted(
        0.1,
        word(list.clone()).prop_map(|value| format!("V={value} ")),
    );
    let redirect = prop::option::weighted(
        0.2,
        prop::sample::select(vec![
            " >out",
            " 2>&1",
            " </dev/null",
            " >>out 2>&1",
            " 2> out",
        ]),
    );
    (
        assignment,
        name(),
        prop::collection::vec(word(list), 0..3),
        redirect,
    )
        .prop_map(|(assignment, name, words, redirect)| {
            let mut line = format!("{}{name}", assignment.unwrap_or_default());
            for word in words {
                line.push(' ');
                line.push_str(&word);
            }
            line.push_str(redirect.unwrap_or_default());
            line
        })
}

/// A command that holds lists, or starts one some other way.
fn compound(list: BoxedStrategy<String>) -> impl Strategy<Value = String> {
    (list.clone(), list, 0..38_usize).prop_map(|(one, two, way)| match way {
        0 => format!("( {one}\n)"),
        1 => format!("{{ {one}\n}}"),
        2 => format!("if {one}\nthen {two}\nfi"),
        3 => format!("if {one}\nthen :; else {two}\nfi"),
        4 => format!("while ff; do {one}\ndone"),
        5 => format!("until {one}\naa; do {two}\ndone"),
        6 => format!("for v in {{x,y}} z; do {one}\ndone"),
        7 => format!("for ((i=0; i<2; i++)); do {one}\ndone"),
        8 => format!("case x in y) {one}\n;; x|z) {two}\n;; esac"),
        9 => format!("case x in (*) {one}\nesac"),
        10 => format!("fn() {{ {one}\n}}; fn"),
        11 => format!("eval {}", quoted(&one)),
        12 => format!("/bin/bash -c {}", quoted(&one)),
        13 => format!("trap {} EXIT", quoted(&one)),
        14 => format!("[[ -n $({one}\n) || x == x ]]"),
        15 => format!("cc <<END\n$({one}\n) it's\nEND\n:"),
        16 => format!("cc <<'END'\n$({one}\n)\nEND\n:"),
        17 => format!("/bin/bash <<'END'\n{one}\nEND\n:"),
        18 => format!("! {{ {one}\n}}"),
        19 => format!("time {{ {one}\n}}"),
        20 => format!("command {one}"),
        21 => format!("(exec {one}\n)"),
        22 => format!("!({one}\n)"),
        23 => format!("v=$({one}\n) w=x"),
        24 => format!("v=(x $({one}\n) y)"),
        25 => format!("v[1 + 1]=x {one}"),
        26 => format!("v=(x) {one}"),
        27 => format!(">out {one}"),
        28 => format!("cc \"$(cc <<'END'\n\"({one})\" it\nEND\n)\""),
        29 => format!("cc $(cc <<END\n$({one}\n)\nEND\n)"),
        30 => format!("(( 1 + $({one}\n) ))"),
        31 => format!("(({one}\n) )"),
        32 => format!("fn() {{ {one}\n}} >out; {two}\nfn"),
        33 => format!("case x in x) {one}\n;& y) {two}\n;; esac"),
        34 => format!("eval {} | {two}", quoted(&quoted(&one))),
        35 => format!("coproc {one}"),
        // In a shell of its own: a loop around it that counts with `i` too would start
        // over each time, and never end.
        36 => format!("(i=0; while [ $i -lt 2 ]; do {one}\ni=$((i+1)); done)"),
        _ => format!("cc <<< \"$({one}\n)\""),
    })
}

fn list() -> BoxedStrategy<String> {
    let leaf = simple(Just("aa x".to_owned()).boxed()).boxed();
    leaf.prop_recursive(3, 12, 3, |inner| {
        let part = prop_oneof![3 => simple(inner.clone()), 2 => compound(inner)];
        let joint = prop::sample::select(vec!["; ", " && ", " || ", " | ", " & ", "\n", " # x\n"]);
        (part.clone(), prop::collection::vec((joint, part), 0..2)).prop_map(|(first, rest)| {
            rest.into_iter().fold(first, |line, (joint, part)| {
                // A here-document ends with its line.
                format!("{line}{joint}{part}")
            })
        })
    })
    .boxed()
}

/// A simple line with one character that means something put in it somewhere.
fn damaged() -> impl Strategy<Value = String> {
    let line = (
        simple(Just("bb".to_owned()).boxed()),
        simple(Just("cc x".to_owned()).boxed()),
        prop::sample::select(vec!["; ", " && ", " | ", "\n"]),
    )
        .prop_map(|(one, two, joint)| format!("{one}{joint}{two}"));
    let marks = prop::sample::select(vec![
        '\'', '"', '\\', '`', '$', '(', ')', '{', '}', ';', '|', '#', '\n', '<', ' ', '=', '[',
        ']', ',', '!',
    ]);
    let edit = (any::<prop::sample::Index>(), marks, any::<bool>());
    (line, prop::collection::vec(edit, 1..3)).prop_map(|(line, edits)| {
        let mut characters: Vec<char> = line.chars().collect();
        for (at, mark, replaces) in edits {
            let at = at.index(characters.len());
            if replaces {
                characters[at] = mark;
            } else {
                characters.insert(at, mark);
            }
        }
        characters.into_iter().collect()
    })
}

/// `PROPTEST_CASES` asks for a longer run than a test should take.
fn cases(few: u32) -> ProptestConfig {
    let mut config = ProptestConfig::default();
    if std::env::var_os("PROPTEST_CASES").is_none() {
        config.cases = few;
    }
    config.failure_persistence = None;
    config
}

proptest! {
    #![proptest_config(cases(40))]

    #[test]
    fn everything_bash_runs_of_a_line_was_found_in_it(line in list()) {
        hold(&line);
    }
}

#[test]
fn a_function_that_calls_itself_ends_and_is_read_like_any_other() {
    hold(
        "fn() { aa x1 $(\\aa esac\n) || fn() { 'f'f x '*' </dev/null\n}; fn\n} >out; ff\nfn & bb %",
    );
}

proptest! {
    #![proptest_config(cases(60))]

    #[test]
    fn everything_bash_runs_of_a_damaged_line_was_found_in_it(line in damaged()) {
        hold(&line);
    }
}

proptest! {
    #![proptest_config(cases(60))]

    /// Braces are where the parser's rules are its own.
    #[test]
    fn braces_come_to_the_words_bash_makes_of_them(word in "[{},ab.\\\\'\" ]{1,9}") {
        hold(&format!("aa {word}"));
        // A dot alone would run a program's text in the shell itself.
        if !word.contains('.') {
            hold(&format!("{word}a x"));
        }
    }
}

/// Ways of running a program that are easy to miss. Each runs at least one.
const WAYS: [&str; 146] = [
    "a[0]=1 aa",
    "a[1+1]=x aa",
    "a[$((1))]=x aa",
    "a=(1) aa",
    "a=(\naa\n); bb",
    "a=([0]=x [1]=$(aa))",
    "a+=x aa",
    ">x1 >y1 aa",
    "<<<x aa",
    "aa <<<x bb",
    "> x1 aa > y1",
    "if ! aa; then :; else bb; fi",
    "for ((;;)); do aa; break; done",
    "for ((i=0; i<1; i++)) { aa; }",
    "for i in x y\ndo aa $i\ndone",
    "for i in; do aa; done; bb",
    "for i in $(aa); do bb; done",
    "{ aa; } 2>&1 | { bb; }",
    "( aa; bb ) & wait",
    "aa&&bb||cc&bb",
    "aa;#c\nbb",
    ":|aa",
    "aa && { bb || cc; }",
    "if aa; then bb; fi | cc",
    "aa \\\n&& bb",
    "a\\\na \\\n x",
    "aa <<A <<B\n1\nA\n$(bb)\nB\ncc",
    "aa <<-'E'\n\tx\n\tE\nbb",
    "aa <<E | bb\nx\nE",
    "aa <<E;bb\nx\nE\ncc",
    "aa << E\nx\nE\nbb",
    "aa <<\"E\"\n$(bb)\nE\ncc",
    "aa <<E\n\"'`bb`\nE",
    "aa <<E\n\\$(bb)\nE",
    "aa <<E\n\\\\$(bb)\nE",
    "aa <<E\n\\`bb\\`\nE",
    "aa <<E\nx\\\nE\nE\nbb",
    "aa <<E\nE",
    "for i in 1 2; do aa <<E\n$i $(bb)\nE\ndone",
    "aa \"$(bb \"$(cc \"x y\")\")\"",
    "aa `bb \\`cc\\``",
    "aa \"`bb x`\"",
    "aa x$(bb)$(cc)",
    "aa \"$x\"$(bb)",
    "aa $( (bb) )",
    "aa $((bb) )",
    "aa $( (bb); (cc) )",
    "aa \"$( (bb) )\"",
    "aa $(case x in (x) bb;; esac)",
    "aa $(for i in 1; do bb; done)",
    "aa \"$(bb # it is\n)\"",
    "aa ${x:-\"$(bb)\"}",
    "aa ${x:-'$(bb)'}",
    "aa \"${x:-\\$(bb)}\"",
    "aa ${x:-\\$(bb)}",
    "aa ${x:-`bb`} \"${x:-`cc`}\"",
    "aa ${x:+$(bb)} ${HOME:+$(cc)}",
    "aa ${x:=y} \"$x\"; : ${y:=$(bb)}",
    "aa ${HOME//a/$(bb)} ${HOME/%a/$(cc)}",
    "aa ${HOME#$(bb)} \"${HOME%$(cc)}\"",
    "aa \"\\`bb\\`\" \"\\$(bb)\"",
    "aa '\\' bb",
    "aa $'\\'' bb $'\\''",
    "aa \"$'\" bb \"'\"",
    "aa 'a'\\''b'",
    "aa \"a\\\"b\\\\\"",
    "a'a' x",
    "\"\"aa",
    "aa\"\"",
    "aa\tx",
    "aa # bb\ncc",
    "aa x#bb \\# cc",
    "aa !",
    "! aa",
    "aa } then fi",
    "aa {x,y}{1,2}",
    "{aa,x}",
    "{a,b}{a,b}",
    "a{a,b} x",
    "aa {x,{y,z}} \"{x,y}\" {x} {x,y",
    "aa ~ ~/x ~+ ~- ~nobody a~",
    "aa ?1 [x]1 x[!a] x[ *z",
    "aa $'x\\ty' $\"z\"",
    "set -- x y; aa \"$@\" $*",
    "IFS=a; aa bab",
    "x=bab; IFS=a; aa $x",
    "aa $((1)) $((0x1f)) $((2**3)) $[1+1]",
    "aa $- $0 $_ $$ $? $#",
    "shopt -s dotglob; aa *.zz x",
    "set -f; aa *",
    "exec >x1; aa",
    "exec 3<x1; aa <&3",
    "aa 3>&1 4>&3 bb",
    "aa >& x1 bb",
    "aa &> x1 bb",
    "((1)) && aa",
    "((0)) || aa",
    "((aa) )",
    "[[ a < b ]] && aa",
    "[[ a =~ ^(a|b)$ ]] && aa",
    "[[ -f x1 && -f y1 ]] && aa",
    "[ -n \"$(aa)\" ] && bb",
    "case x in \"x\") aa;; esac",
    "case x in x) ;; esac; aa",
    "case $(aa) in *) bb;; esac",
    "f() { aa; }; g() { f; bb; }; g",
    "f() (aa); f",
    "function f() { aa; }; f",
    "f() for i in 1; do aa; done; f",
    "f() [[ -n $(aa) ]]; f",
    "f() { aa; } >x1; f",
    "eval \"aa \\\"x y\\\"\"",
    "eval 'eval \"aa x\"'",
    "eval aa\\;bb",
    "eval \"a\"\"a\" x",
    "command eval aa",
    "builtin eval aa",
    "command command aa",
    "(exec -a zz aa)",
    "time -p aa",
    "time ! aa",
    "trap aa EXIT",
    "trap 'aa x' 0; bb",
    "trap 'aa' DEBUG; :",
    "echo x | while read l; do aa $l; done",
    "export X=$(aa)",
    "declare X=$(aa) Y=\"$(bb)\"",
    "printf '%s' \"$(aa)\"",
    "x=$(aa) y=`bb`",
    "aa --a=<(bb) x",
    ". ./x1; aa",
    "/bin/bash -c 'aa $0 $1' bb cc",
    "/bin/bash -c aa\\ x",
    "/bin/bash -ec -- aa",
    "/bin/bash +x -c 'aa; bb'",
    "/bin/bash -s x <<< 'aa $1'",
    "/bin/bash - <<< aa",
    "/bin/sh -c 'aa || bb'",
    "/bin/sh -c '[[ x || aa ]]'; bb",
    "/usr/bin/env aa",
    "/usr/bin/env -u X Y=1 aa",
    "/usr/bin/env -i PATH=\"$PATH\" RECORD=\"$RECORD\" aa",
    "/usr/bin/nice -n 1 aa",
    "/usr/bin/xargs -n1 aa <<< 'x y'",
    "/usr/bin/find . -name x1 -exec aa {} \\;",
    "/usr/bin/find . -name '*1' -exec aa {} +",
];

#[test]
fn every_way_of_running_a_program_is_found() {
    for line in WAYS {
        assert!(super::commands(line).is_ok(), "{line:?} is read");
        assert!(!ran(line).is_empty(), "{line:?} runs something");
        hold(line);
    }
}

/// Each of these ran a program that reading once missed. The `bash` of macOS runs all
/// of them; a newer one has closed some.
#[test]
fn a_program_a_line_hides_is_why_nobody_can_read_it() {
    for line in [
        "OPTIND='a[$(aa)]'",
        "read OPTIND <<< 'a[$(aa)]'",
        "for OPTIND in 'a[$(aa)]'; do :; done",
        "printf -v OPTIND %s 'a[$(aa)]'",
        "RANDOM+='a[$(aa)]'",
        "LINENO+='a[$(aa)]'",
        "x=1; OPTIND=1; o='a[$(aa)]'; getopts -- o x -o; echo $((x))",
        "shopt -s nullglob; /bin/bash zz* -c aa",
        "/bin/bash -O nullglob -c '/bin/bash zz* -c aa'",
        "/bin/bash //dev/stdin <<< aa",
        "/bin/bash /./dev/stdin <<< aa",
        ". //dev/stdin <<< aa",
    ] {
        assert!(super::commands(line).is_err(), "{line:?} is unreadable");
        if cfg!(target_os = "macos") {
            assert!(!ran(line).is_empty(), "{line:?} runs something");
        }
    }
}

#[test]
fn a_program_that_was_missed_would_be_noticed() {
    let words = |line: &str| -> Vec<Option<String>> {
        line.split(' ')
            .map(|word| (word != "?").then(|| word.to_owned()))
            .collect()
    };
    let ran = ["aa", "x", "y"].map(str::to_owned);
    for (read, matches) in [
        ("aa x y", true),
        ("aa ?", true),
        ("aa ? y ?", true),
        ("aa x", false),
        ("aa ? z", false),
        ("bb ?", false),
    ] {
        assert_eq!(may_be(&words(read), &ran), matches, "{read}");
    }
}
