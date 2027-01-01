//! Commands that start another, which is decided too.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    Command, CommandIo, CommandSpec, Invocation, PermissionVerdict, Result as SdkResult,
};

use super::{around, check_commands, check_unreadable, guarding, spelled};
use crate::permissions::{Surroundings, examine};

#[test]
fn a_wrapper_and_what_it_runs_are_both_found() {
    check_commands(&[
        ("command rm x", &["command rm x", "rm x"]),
        ("command -p rm x", &["command -p rm x", "rm x"]),
        ("command -- rm x", &["command -- rm x", "rm x"]),
        ("builtin cd x", &["builtin cd x", "cd x"]),
        ("builtin -- cd x", &["builtin -- cd x", "cd x"]),
        (
            "builtin; timeout 5; nice",
            &["builtin", "nice", "timeout 5"],
        ),
        ("exec rm x", &["exec rm x", "rm x"]),
        ("exec -a name -l rm x", &["exec -a name -l rm x", "rm x"]),
        ("exec -cla name rm x", &["exec -cla name rm x", "rm x"]),
        ("exec 3>out", &["exec"]),
        ("nohup rm x &", &["nohup rm x", "rm x"]),
        ("time rm x", &["rm x", "time rm x"]),
        ("time -p rm x", &["rm x", "time -p rm x"]),
        ("time -- rm x", &["rm x", "time -- rm x"]),
        ("! time rm x", &["rm x", "time rm x"]),
        ("time FOO=1 rm x", &["rm x", "time rm x"]),
        ("time (rm x)", &["rm x", "time"]),
        ("time a | b", &["a", "b", "time a"]),
        (r"\time -l rm x", &["rm x", "time -l rm x"]),
        (
            "/usr/bin/time -o log rm x",
            &["/usr/bin/time -o log rm x", "rm x"],
        ),
        ("nice rm x", &["nice rm x", "rm x"]),
        ("nice -n 5 rm x", &["nice -n 5 rm x", "rm x"]),
        ("nice -n5 rm x", &["nice -n5 rm x", "rm x"]),
        ("nice -5 rm x", &["nice -5 rm x", "rm x"]),
        (
            "nice --adjustment=5 rm x",
            &["nice --adjustment=5 rm x", "rm x"],
        ),
        ("timeout 5 rm x", &["rm x", "timeout 5 rm x"]),
        ("timeout -k 5 10 rm x", &["rm x", "timeout -k 5 10 rm x"]),
        (
            "timeout --kill-after 5 -s KILL --foreground 1m rm x",
            &[
                "rm x",
                "timeout --kill-after 5 -s KILL --foreground 1m rm x",
            ],
        ),
        ("timeout $((60*2)) rm x", &["rm x", "timeout ? rm x"]),
    ]);
}

/// `servo --cwd` stands in front of the command, where it would hide `servo run` from
/// an entry about it.
#[test]
fn servo_in_another_folder_is_the_same_command() {
    check_commands(&[
        ("servo run x", &["servo run x"]),
        ("servo run --cwd d x", &["servo run --cwd d x"]),
        (
            "servo --cwd d run x",
            &["servo --cwd d run x", "servo run x"],
        ),
        (
            "servo -c a=1 --cwd=d run x",
            &["servo -c a=1 --cwd=d run x", "servo run x"],
        ),
        (
            "/bin/servo --cwd \"$D\" run x",
            &["/bin/servo --cwd ? run x", "/bin/servo run x"],
        ),
        ("servo --cwd d", &["servo --cwd d"]),
        ("servo --version", &["servo --version"]),
        ("servo run '--cwd is new'", &["servo run --cwd is new"]),
    ]);
    // What follows the folder cannot be told apart from it.
    check_unreadable(&["servo --cwd $D run x", "servo --quiet --cwd d run x"]);

    let policy = guarding(&[("servo run", PermissionVerdict::Deny)]);
    let examined = examine("servo --cwd d run x", &policy, &around());
    assert_eq!(examined.verdict(), PermissionVerdict::Deny);
}

#[test]
fn env_and_sudo_are_looked_through_past_their_options_and_variables() {
    check_commands(&[
        ("env", &["env"]),
        ("env rm x", &["env rm x", "rm x"]),
        ("env A=b C= rm x", &["env A=b C= rm x", "rm x"]),
        ("env A=\"$b\" rm x", &["env ? rm x", "rm x"]),
        ("env -u A B=c rm x", &["env -u A B=c rm x", "rm x"]),
        ("env -uA rm x", &["env -uA rm x", "rm x"]),
        ("env - rm x", &["env - rm x", "rm x"]),
        ("env -i -- A=b rm x", &["env -i -- A=b rm x", "rm x"]),
        ("env -C dir rm x", &["env -C dir rm x", "rm x"]),
        ("env --chdir=dir rm x", &["env --chdir=dir rm x", "rm x"]),
        ("env -S 'rm x'", &["env -S rm x", "rm x"]),
        ("env -S 'A=b rm' x", &["env -S A=b rm x", "rm x"]),
        ("env -S'rm x'", &["env -Srm x", "rm x"]),
        (
            "env --split-string='rm x'",
            &["env --split-string=rm x", "rm x"],
        ),
        ("env -vS '-u A rm x'", &["env -vS -u A rm x", "rm x"]),
        ("/usr/bin/env rm x", &["/usr/bin/env rm x", "rm x"]),
        ("env command", &["command", "env command"]),
        ("sudo rm x", &["rm x", "sudo rm x"]),
        ("sudo -u bob rm x", &["rm x", "sudo -u bob rm x"]),
        ("sudo -ubob -nE rm x", &["rm x", "sudo -ubob -nE rm x"]),
        ("sudo --user=bob rm x", &["rm x", "sudo --user=bob rm x"]),
        ("sudo --user bob rm x", &["rm x", "sudo --user bob rm x"]),
        ("sudo -- A=b rm x", &["rm x", "sudo -- A=b rm x"]),
        ("sudo -s rm x", &["rm x", "sudo -s rm x"]),
        ("sudo -v", &["sudo -v"]),
    ]);
}

#[test]
fn xargs_and_find_are_looked_through() {
    check_commands(&[
        ("a | xargs", &["a", "xargs"]),
        ("a | xargs rm", &["a", "rm ?", "xargs rm"]),
        (
            "a | xargs -0 -n1 rm -f",
            &["a", "rm -f ?", "xargs -0 -n1 rm -f"],
        ),
        ("a | xargs -0rn 1 rm", &["a", "rm ?", "xargs -0rn 1 rm"]),
        (
            "a | xargs -I{} mv {} b/{}",
            &["a", "mv ? ?", "xargs -I{} mv {} b/{}"],
        ),
        (
            "a | xargs -I X mv X y",
            &["a", "mv ? y", "xargs -I X mv X y"],
        ),
        ("a | xargs -i rm {}", &["a", "rm ?", "xargs -i rm {}"]),
        (
            "a | xargs --max-args=1 --null rm",
            &["a", "rm ?", "xargs --max-args=1 --null rm"],
        ),
        (
            "a | xargs --replace=X rm X",
            &["a", "rm ?", "xargs --replace=X rm X"],
        ),
        ("a | xargs git", &["a", "git ?", "xargs git"]),
        (
            "a | xargs -J % mv % b",
            &["a", "mv ? b ?", "xargs -J % mv % b"],
        ),
        ("a | xargs -- rm", &["a", "rm ?", "xargs -- rm"]),
        ("find . -name x", &["find . -name x"]),
        ("find . -exec rm {} \\;", &["find . -exec rm {} ;", "rm ?"]),
        (
            "find . -type f -exec rm -f {} +",
            &["find . -type f -exec rm -f {} +", "rm -f ?"],
        ),
        (
            "find . -ok rm {} + -rf keep ';'",
            &["find . -ok rm {} + -rf keep ;", "rm ? + -rf keep"],
        ),
        (
            "find . -execdir a {} ';' -o -ok b x{} \\; -okdir c \\;",
            &[
                "a ?",
                "b ?",
                "c",
                "find . -execdir a {} ; -o -ok b x{} ; -okdir c ;",
            ],
        ),
        (
            "find . -name -exec -exec rm {} \\;",
            &["find . -name -exec -exec rm {} ;", "rm ?"],
        ),
        (
            "find \"src/$x\" -name \"$y\" -exec rm {} \\;",
            &["find ? -name ? -exec rm {} ;", "rm ?"],
        ),
        (
            "find . -exec sh -c 'rm x' \\;",
            &["find . -exec sh -c rm x ;", "rm x", "sh -c rm x"],
        ),
    ]);
}

#[test]
fn code_in_a_literal_string_is_read() {
    check_commands(&[
        ("eval rm x", &["eval rm x", "rm x"]),
        ("eval 'rm x; b'", &["b", "eval rm x; b", "rm x"]),
        ("eval -- 'rm' 'x'", &["eval -- rm x", "rm x"]),
        ("eval", &["eval"]),
        ("bash -c 'rm x'", &["bash -c rm x", "rm x"]),
        ("sh -c 'a && rm x'", &["a", "rm x", "sh -c a && rm x"]),
        ("bash -lc 'rm x'", &["bash -lc rm x", "rm x"]),
        ("bash -c -e 'rm x' name", &["bash -c -e rm x name", "rm x"]),
        (
            "bash -eo pipefail -c 'rm x'",
            &["bash -eo pipefail -c rm x", "rm x"],
        ),
        (
            "bash --norc -x +e -c 'rm x'",
            &["bash --norc -x +e -c rm x", "rm x"],
        ),
        (
            "bash -c 'bash -c \"rm x\"'",
            &["bash -c bash -c \"rm x\"", "bash -c rm x", "rm x"],
        ),
        ("bash -c 'rm $1' _ x", &["bash -c rm $1 _ x", "rm ?"]),
        ("/bin/bash -c 'rm x'", &["/bin/bash -c rm x", "rm x"]),
        ("dash -c 'rm x'", &["dash -c rm x", "rm x"]),
        (
            "env A=b bash -c 'rm x'",
            &["bash -c rm x", "env A=b bash -c rm x", "rm x"],
        ),
        ("trap 'rm x' EXIT", &["rm x", "trap rm x EXIT"]),
        (
            "trap -- 'rm x' INT TERM",
            &["rm x", "trap -- rm x INT TERM"],
        ),
        ("trap - EXIT", &["trap - EXIT"]),
        ("trap '' INT", &["trap  INT"]),
        ("trap -p", &["trap -p"]),
        ("trap EXIT", &["trap EXIT"]),
        ("bash <<'EOF'\nrm x\nEOF", &["bash", "rm x"]),
        ("bash <<EOF\nrm x\nEOF", &["bash", "rm x"]),
        ("sh -s a <<< 'rm x'", &["rm x", "sh -s a"]),
        ("cat a | bash <<< 'rm x'", &["bash", "cat a", "rm x"]),
        ("bash build.sh -c x", &["bash build.sh -c x"]),
        ("bash -x ./build.sh", &["bash -x ./build.sh"]),
        ("bash --version", &["bash --version"]),
        ("source venv/bin/activate", &["source venv/bin/activate"]),
        (". ./env.sh", &[". ./env.sh"]),
        ("zsh script.zsh", &["zsh script.zsh"]),
    ]);
    // A shell without `[[` runs both sides of these.
    check_commands(&[(
        "sh -c '[[ a || rm ]]'",
        &["[[ a", "rm ]]", "sh -c [[ a || rm ]]"],
    )]);
}

#[test]
fn a_wrapper_that_does_not_run_its_words_is_one_command() {
    check_commands(&[
        ("command -v rm", &["command -v rm"]),
        ("command -pV rm", &["command -pV rm"]),
        ("type rm", &["type rm"]),
        ("which rm", &["which rm"]),
        ("man rm", &["man rm"]),
        ("echo rm x", &["echo rm x"]),
        ("echo 'eval rm x'", &["echo eval rm x"]),
        ("ls -- -exec rm", &["ls -- -exec rm"]),
        ("git env rm", &["git env rm"]),
    ]);
}

#[test]
fn a_wrapper_whose_command_cannot_be_told_is_unreadable() {
    check_unreadable(&[
        "$X rm y",
        "\"$X\"",
        "r$X y",
        "*m y",
        "r[m] y",
        "{r..r}m y",
        "$(echo rm) y",
        "`echo rm` y",
        "$'\\u0072m' y",
        "$\"rm\" y",
        "command $X",
        "env $X rm y",
        "env -Z rm y",
        "env -u $X rm y",
        "env --unknown rm y",
        "env -S 'rm ${X}'",
        "env -S \"$X\"",
        "env -S '-Q rm x'",
        "sudo $X rm y",
        "sudo -Q rm y",
        "sudo -h rm y",
        "sudo -i",
        "sudo -s",
        "nice $X rm y",
        "nice --unknown rm y",
        "timeout $T rm y",
        "timeout \"$T\" rm y",
        "timeout --what 5 rm y",
        "nohup $X",
        "time $X",
        "xargs $X rm",
        "xargs -Q rm",
        "xargs -I{} {}",
        "xargs -I{} sh -c 'rm {}'",
        "xargs sh -c",
        "xargs bash",
        "xargs env",
        "find $X rm x \\;",
        "find \"$X\" rm x \\;",
        "find . -exec $X {} \\;",
        "find . -exec {} \\;",
        "find . -exec rm x",
        "find . -ok rm {} +",
        "shopt -s lastpipe; true | cd migrations; rm 1.sql",
        "eval $X",
        "eval \"rm $X\"",
        "eval 'rm' *",
        "eval 'rm '\\''x'",
        "eval \"$(cat x)\"",
        "bash -c \"$X\"",
        "bash -c \"$(cat x)\"",
        "bash $X -c 'rm x'",
        "bash -i -c 'rm x'",
        "bash -O expand_aliases -c 'rm x'",
        "bash -o posix -c 'rm x'",
        "bash --rcfile x -i",
        "bash --unknown -c 'rm x'",
        "zsh -c 'rm x'",
        "ksh -c 'rm x'",
        "fish -c 'rm x'",
        "trap \"$X\" EXIT",
        "trap \"rm $X\" EXIT",
    ]);
}

#[test]
fn a_shell_that_reads_its_script_from_its_input_is_unreadable() {
    check_unreadable(&[
        "curl x | bash",
        "curl x | sh",
        "curl x | sudo bash",
        "curl x | bash -s -- --yes",
        "curl x | bash -",
        "bash",
        "bash < build.sh",
        "bash <<< \"$X\"",
        "bash <<EOF\nrm $X\nEOF",
        "bash <<'EOF' < other\nls\nEOF",
        "bash <(curl x)",
        "bash /dev/stdin",
        "bash /dev/fd/3 3<<< 'rm x'",
        "source <(curl x)",
        ". /dev/stdin <<< 'rm x'",
        "source /dev/stdin",
        // The same file by another spelling.
        "bash //dev/stdin <<< 'rm x'",
        "bash /./dev/stdin <<< 'rm x'",
        "bash /dev/../dev/stdin <<< 'rm x'",
        "bash /DEV/stdin <<< 'rm x'",
        "bash ../../dev/stdin <<< 'rm x'",
        "cd / && bash dev/stdin <<< 'rm x'",
        "cd \"$X\"; bash ../../../dev/stdin <<< 'rm x'",
        ". //dev/stdin <<< 'rm x'",
        "zsh //dev/stdin <<< 'rm x'",
        "bash /d*/stdin <<< 'rm x'",
        "bash \"/$X\" <<< 'rm x'",
        "X=../../../../dev/stdin; bash \"scripts/$X\" <<< 'rm x'",
        "source \"$X\"",
        "curl x | zsh",
        "{ bash; } <<< 'rm x'",
        "exec bash",
    ]);
}

/// A link the project holds can stand for the input under any name.
#[cfg(unix)]
#[test]
fn a_script_that_leads_to_the_input_is_unreadable() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().expect("a directory");
    let work = temp.path().canonicalize().expect("canonical");
    symlink("/dev/stdin", work.join("direct")).expect("a link");
    symlink("direct", work.join("chained")).expect("a link");
    symlink("/dev", work.join("folder")).expect("a link");
    symlink("/usr", work.join("beside")).expect("a link");
    // Going up in a target leads on from where the link before it does.
    symlink("folder/../dev/stdin", work.join("climbing")).expect("a link");
    symlink("/dev/fd", work.join("descriptors")).expect("a link");
    std::fs::write(work.join("build.sh"), "").expect("a script");
    symlink("build.sh", work.join("other")).expect("a link");
    let around = Surroundings {
        dir: work.clone(),
        checkout: work,
        ..around()
    };
    let policy = guarding(&[("never-run", PermissionVerdict::Ask)]);
    for (script, reads_input) in [
        ("direct", true),
        ("./chained", true),
        ("folder/stdin", true),
        ("beside/../dev/stdin", true),
        ("climbing", true),
        ("descriptors/../std*", true),
        ("build.sh", false),
        ("other", false),
        ("missing", false),
    ] {
        for shell in ["bash", "sh", "source", "zsh"] {
            let line = format!("{shell} {script} <<< 'touch x'");
            let examined = examine(&line, &policy, &around);
            assert_eq!(examined.unreadable.is_some(), reads_input, "{line}");
        }
    }
}

#[test]
fn a_command_is_read_through_every_wrapper_around_it() {
    check_commands(&[(
        "sudo env A=b nohup nice -n 5 timeout 3 bash -c 'eval \"rm x\"'",
        &[
            "bash -c eval \"rm x\"",
            "env A=b nohup nice -n 5 timeout 3 bash -c eval \"rm x\"",
            "eval rm x",
            "nice -n 5 timeout 3 bash -c eval \"rm x\"",
            "nohup nice -n 5 timeout 3 bash -c eval \"rm x\"",
            "rm x",
            "sudo env A=b nohup nice -n 5 timeout 3 bash -c eval \"rm x\"",
            "timeout 3 bash -c eval \"rm x\"",
        ],
    )]);
    let wrappers = "eval ".repeat(5_000);
    check_unreadable(&[&format!("{wrappers} rm x")]);
    let wrappers = "env ".repeat(5_000);
    check_unreadable(&[&format!("{wrappers} rm x")]);
}

/// Stands in for `job`, which starts what follows `--`.
struct Starter;

#[async_trait]
impl Command for Starter {
    fn spec(&self) -> CommandSpec {
        CommandSpec::new("job", "starts things", "")
    }

    fn starts(&self, argv: &[String]) -> Option<usize> {
        (argv.first()? == "start").then_some(())?;
        argv.iter()
            .position(|word| word == "--")
            .map(|divider| divider + 1)
    }

    async fn invoke(&self, _: Invocation, _: CommandIo) -> SdkResult<i32> {
        Ok(0)
    }
}

/// What `line` leaves behind, where `job` is a command.
fn leaves_a_process(line: &str) -> bool {
    let hosted = BTreeMap::from([("job".to_owned(), Arc::new(Starter) as Arc<dyn Command>)]);
    crate::permissions::leaves_a_process(
        line,
        &Surroundings {
            hosted: Arc::new(hosted),
            ..around()
        },
    )
}

#[test]
fn a_line_that_leaves_a_process_behind_is_told_from_one_that_does_not() {
    for line in [
        "nohup server",
        "nohup server > log 2>&1 &",
        "nohup $BIN &",
        "nohup a & wait",
        "server &",
        "cd web && server >log 2>&1 & sleep 1; curl localhost",
        "a & b & wait; c &",
        "(server &)",
        "{ server & } 2>/dev/null",
        "bash -c 'server &'",
        "for i in 1 2; do server $i & done",
        "server & kill -0 $!",
        "server & echo wait",
        "job start -- a; server &",
        "start() { server & }; start",
    ] {
        assert!(leaves_a_process(line), "{line}");
    }
    for line in [
        "echo a && echo b",
        "make 2>&1 | tail",
        "make &> log",
        "echo 'a & b'",
        "grep nohup file",
        "command -v nohup",
        "curl 'http://localhost/?a=1&b=2'",
        "cat <<'EOF'\nserver &\nEOF",
        "a & b & wait",
        "a & wait $!",
        "server & pid=$!; sleep 1; curl localhost; kill $pid",
        "server & sleep 1; pkill server",
        "for i in 1 2; do a $i & done; wait",
        "trap 'kill $(jobs -p)' EXIT; server & curl localhost",
        "stop() { kill $pid; }; trap stop EXIT; server & pid=$!; curl localhost",
        "job start -- server",
        "job start -- bash -c 'a & b'",
        "job start -- nohup server",
        "server & eval \"$STOP\"",
        "if then &",
    ] {
        assert!(!leaves_a_process(line), "{line}");
    }
}

#[test]
fn what_a_servo_command_starts_is_found_too() {
    let hosted: BTreeMap<String, Arc<dyn Command>> =
        BTreeMap::from([("job".to_owned(), Arc::new(Starter) as Arc<dyn Command>)]);
    let around = Surroundings {
        hosted: Arc::new(hosted),
        ..around()
    };
    let policy = guarding(&[("never-run", PermissionVerdict::Ask)]);
    for (line, expected) in [
        (
            "job start -- npm install",
            vec!["job start -- npm install", "npm install"],
        ),
        (
            "job start --name \"$X\" -- git $Y",
            vec!["job start --name ? -- git ?", "git ?"],
        ),
        (
            "job start -- bash -c 'git push'",
            vec![
                "job start -- bash -c git push",
                "bash -c git push",
                "git push",
            ],
        ),
        ("job start --", vec!["job start --"]),
        ("job logs x", vec!["job logs x"]),
    ] {
        let examined = examine(line, &policy, &around);
        assert_eq!(examined.unreadable, None, "{line}");
        let found: Vec<String> = examined
            .commands
            .iter()
            .map(|words| spelled(words))
            .collect();
        assert_eq!(found, expected, "{line}");
    }
    for line in [
        "job start -- $X",
        // An option in place of the word would move what is started.
        "job start $X --name=a -- rm x",
        "job start --name $X -- rm x",
        "job start $X",
        "job $X -- rm x",
        "job $X",
    ] {
        let examined = examine(line, &policy, &around);
        assert!(examined.unreadable.is_some(), "{line}");
    }
}

/// `-fprintf` takes a file and a format, so what follows is not the value of the
/// word before it.
#[test]
fn every_value_of_a_find_word_is_passed_over() {
    let found = super::commands("find . -fprintf /dev/null -name -exec rm x \\;");
    assert!(
        found.is_ok_and(|found| found.contains(&"rm x".to_owned())),
        "GNU find runs it"
    );
}

/// The refusal has to say which word to write out, since the model and the owner see
/// nothing else of how a line is read.
#[test]
fn a_reason_names_the_word_that_leaves_open_what_runs() {
    let long = format!("find \"$A{}\" -name x", "a".repeat(60));
    let wrong: Vec<String> = [
        (
            "find $DIR -name x",
            "`$DIR` after `find` is only known when it runs",
        ),
        (
            "find . -name *.md",
            "`*.md` after `find` is only known when it runs",
        ),
        (
            "find . -maxdepth 1 -exec rm $F \\;",
            "`$F` after `find` is only known when it runs",
        ),
        ("find . -exec rm {}", "`find` ends too early"),
        (
            "ls; x=$(find \"$D\" -name x)",
            "`\"$D\"` after `find` is only known when it runs",
        ),
        (
            "timeout -s $S $T ls",
            "`$S` after `timeout` is only known when it runs",
        ),
        (
            "timeout -s \"$S\" $T ls",
            "`$T` after `timeout` is only known when it runs",
        ),
        (
            "timeout --what 5 ls",
            "`--what` is an option of `timeout` that Servo does not know",
        ),
        ("nice -n", "`nice` ends too early"),
        (
            "env $VARS ls",
            "`$VARS` after `env` is only known when it runs",
        ),
        (
            "$RUN push",
            "the command name `$RUN` is only known when it runs",
        ),
        (
            "eval ls \"$X\"",
            "`\"$X\"` after `eval` is only known when it runs",
        ),
        (
            "trap \"$X\" EXIT",
            "`\"$X\"` after `trap` is only known when it runs",
        ),
        (
            "bash -c \"$X\"",
            "`\"$X\"` after `bash` is only known when it runs",
        ),
        (
            "bash --what x",
            "`--what` is an option of `bash` that Servo does not know",
        ),
        (
            "source $X",
            "`$X` after `source` is only known when it runs",
        ),
        // What the line does not hold as written, or not in a few plain words.
        (
            "bash -c 'find $D -name x'",
            "a word after `find` is only known when it runs",
        ),
        (
            "find `pwd` -name x",
            "a word after `find` is only known when it runs",
        ),
        (&long, "a word after `find` is only known when it runs"),
    ]
    .into_iter()
    .filter_map(|(line, wanted)| {
        let found = super::commands(line);
        (found.as_ref().err().map(String::as_str) != Some(wanted))
            .then(|| format!("{line:?}\n  found {found:?}\n  wanted {wanted:?}"))
    })
    .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
