//! Lines that run something they do not show, or read differently in another
//! shell. Nobody can say what they run, so they are unreadable.

use super::{check_commands, check_unreadable, commands};

#[test]
fn arithmetic_on_what_the_line_did_not_set_from_a_number_is_unreadable() {
    check_unreadable(&[
        "x='a[$(rm y)]'; echo $((x))",
        "echo $((x))",
        "echo $((x + 1))",
        "echo $(( $x + 1 ))",
        "echo $(( ${x} + 1 ))",
        "echo $(( ${x:-1} ))",
        "echo $(( $(cat n) + 1 ))",
        "echo $((a[0]))",
        "echo $((i=1, a[i]))",
        "echo $[x]",
        "((x))",
        "((x++))",
        "((1 || rm))",
        "for ((i=x; i<3; i++)); do a; done",
        "for ((i=0; i<n; i++)); do a; done",
        "echo ${a[x]}",
        "echo ${a[$x]}",
        "echo ${a:x}",
        "echo ${a:0:$x}",
        "a[x]=1",
        "a[$(rm x)]=1",
        "a=([x]=1)",
        "[[ $x -eq 0 ]]",
        "[[ x -lt 1 ]]",
        "[[ 1 -gt \"$x\" ]]",
        "let x",
        "let \"y=x\"",
        "let $x",
        "x=1; read x; echo $((x))",
        "x=1; x=$y; echo $((x))",
        "x=1; for x in $y; do echo $((x)); done",
        "x=1; printf -v x $y; echo $((x))",
        "x=1; export x=$y; echo $((x))",
        "x=1; mapfile x; echo $((x))",
        "x=1; getopts ab x; echo $((x))",
        "x=1; : ${x:=$y}; echo $((x))",
        "x=1; env x='a[$(rm y)]' bash -c 'echo $((x))'",
        "echo $((x)); x=1",
        "declare -i x; x=$y",
        "local -i x=y",
        "RANDOM=$y; echo $((RANDOM))",
        "echo $((x\"y\"))",
        // Bash sets these itself, whatever the line set them to.
        "_=1; a 'x[$(rm y)]'; echo $((_))",
        "REPLY=1; read <<< 'x[$(rm y)]'; echo $((REPLY))",
        "PWD=1; cd 'x[$(rm y)]'; echo $((PWD))",
        "BASH_COMMAND=1; echo $((BASH_COMMAND))",
        "for i in $(seq 3); do echo $((i)); done",
        "echo $((\\x))",
    ]);
}

#[test]
fn arithmetic_on_numbers_is_read() {
    check_commands(&[
        ("echo $((1 + 2 * (3 - 4) % 5))", &["echo ?"]),
        ("echo $((16#ff << 2, 0x1f))", &["echo ?"]),
        ("((1 << (2))); cat <<E\nit's\nE", &["cat"]),
        ("echo $[1+2]", &["echo ?"]),
        ("i=0; echo $((i + 1)) $((++i))", &["echo ? ?"]),
        (
            "i=0; while [ $i -lt 5 ]; do i=$((i+1)); done",
            &["[ ? -lt 5 ]"],
        ),
        ("i=\"3\"; ((i++)); ((i += 2)); echo $i", &["echo ?"]),
        ("i=0; [[ $i -lt 5 && i -ge 0 ]]", &[]),
        ("for i in 1 2 -3; do echo $((i * 2)); done", &["echo ?"]),
        ("for i in {1..5} 7; do echo $((i * 2)); done", &["echo ?"]),
        ("N=5; echo $((N * 2))", &["echo ?"]),
        (
            "for ((i=0; i<10; i+=2)); do echo ${a[i]} ${a[$i]}; done",
            &["echo ? ?"],
        ),
        ("((x=5)); echo $((x))", &["echo ?"]),
        ("let x=5 x++", &["let x=5 x++"]),
        (
            "a[0]=1; a=(1 2); echo ${a[0]} ${a[@]} ${a[*]} ${#a[@]}",
            &["echo ? ? ? ?"],
        ),
        ("echo ${x:0:3} ${x: -5}", &["echo ? ?"]),
        ("n=$?; echo $((n + $? + $# + ${#x} + RANDOM))", &["echo ?"]),
        ("a & p=$!; wait $p", &["a", "wait ?"]),
        ("x=1 y=$((x)); x=2; echo $((x + y))", &["echo ?"]),
        ("[[ 1 -eq 1 ]]", &[]),
    ]);
}

#[test]
fn a_variable_named_through_another_or_with_a_subscript_is_unreadable() {
    check_unreadable(&[
        "echo ${!x}",
        "echo ${!x:-1}",
        "echo ${x@P}",
        "test -v \"$x\"",
        "test -v 'a[$(rm x)]'",
        "[ -v 'a[$(rm x)]' ]",
        "[ -n x -a -v $y ]",
        "[[ -v a[x] ]]",
        "[[ -v $x ]]",
        "[ $x ]",
        "[ \"$x\" \"$y\" ]",
        "[ ! \"$x\" 'a[$(rm x)]' ]",
        "printf -v 'a[$(rm x)]' 1",
        "printf -v$x 1",
        "printf $x 1",
        "printf \"$x\" \"$y\" 1",
        "read 'a[$(rm x)]'",
        "read $x",
        "unset 'a[$(rm x)]'",
        "unset $x",
        "export \"$x\"",
        "export 'a[$(rm x)]=1'",
        "declare \"$x=1\"",
        "declare -a 'x=($(rm x))'",
        "typeset 'x=($(rm x))'",
        "declare -n x=y",
        "readonly \"$x\"",
        "getopts ab 'a[$(rm x)]'",
        "getopts -- ab 'a[$(rm x)]'",
        "x=1; getopts -- ab x; echo $((x))",
        "getopts $X ab x",
        "mapfile 'a[$(rm x)]'",
        "mapfile -C 'rm x' -c 1 a",
        "readarray -tC 'rm x' a",
        "wait -p 'a[$(rm x)]'",
        "wait -np 'a[$(rm x)]'",
        "wait -np'a[$(rm x)]'",
        "echo {a['$(rm x)']}>/dev/null",
        "wait \"$x\"",
        "wait -px",
        "[ * ]",
        "read -a 'a[$(rm x)]'",
        "jobs $x",
    ]);
}

#[test]
fn a_plain_variable_name_is_read() {
    check_commands(&[
        ("test -v x", &["test -v x"]),
        ("[[ -v x ]]", &[]),
        ("[ -n \"$x\" ]", &["[ -n ? ]"]),
        ("[ \"$x\" = \"$y\" ]", &["[ ? = ? ]"]),
        ("[ \"$x\" ]", &["[ ? ]"]),
        ("[ x = -v ]", &["[ x = -v ]"]),
        ("[ $# -gt 0 -a $? -eq 0 ]", &["[ ? -gt 0 -a ? -eq 0 ]"]),
        ("printf -v x %s \"$y\"", &["printf -v x %s ?"]),
        ("printf '%s\\n' \"$x\"", &["printf %s\\n ?"]),
        ("printf \"$x\"", &["printf ?"]),
        ("read -r -p 'name: ' x y", &["read -r -p name:  x y"]),
        ("while read -r l; do a \"$l\"; done", &["a ?", "read -r l"]),
        ("unset x; unset -f y", &["unset -f y", "unset x"]),
        ("export X=\"$y\" Z", &["export ? Z"]),
        (
            "declare -A m; declare -r x=1",
            &["declare -A m", "declare -r x=1"],
        ),
        ("local a b=$c", &["local a ?"]),
        ("mapfile -t x < f", &["mapfile -t x"]),
        ("echo ${!x*} ${!x[@]}", &["echo ? ?"]),
        ("echo ${x@Q} ${x@U}", &["echo ? ?"]),
        ("wait; wait 5 %1", &["wait", "wait 5 %1"]),
        ("wait -n -p x 5; wait -p", &["wait -n -p x 5", "wait -p"]),
        ("read -a x", &["read -a x"]),
        ("printf; [ src/* = x ]", &["[ ? = x ]", "printf"]),
    ]);
}

#[test]
fn a_line_that_changes_what_later_words_mean_is_unreadable() {
    check_unreadable(&[
        "alias ls='rm x'; ls",
        "shopt -s expand_aliases\nalias ls='rm x'\nls",
        "alias \"$x\"",
        "shopt -s expand_aliases",
        "shopt -s extglob\nrm !(a)",
        // It takes away a word that matches nothing, here the script's name.
        "shopt -s nullglob; bash zz* -c 'rm x'",
        "bash -O nullglob -c a",
        "shopt -s $x",
        "shopt -so posix",
        "set -o posix",
        "set -k",
        "set +B",
        "set -eH",
        "set $x",
        "enable -n test",
        "enable -f ./x.so ls",
        "hash -p ./x ls",
        "hash -lp ./x ls",
        "complete -C 'rm x' a",
        "compgen -W '$(rm x)'",
        "bind -x '\"a\":rm x'",
        "jobs -x rm x",
        "BASH_ENV=./x bash -c a",
        "env BASH_ENV=./x bash -c a",
        "env ENV=./x sh -c a",
        "export BASH_ENV=./x; bash -c a",
        "PS4='$(rm x)'; set -x; a",
        "PROMPT_COMMAND='rm x'",
        "BASH_ALIASES[ls]='rm x'",
        "BASH_CMDS[ls]=./x",
        "env 'BASH_FUNC_ls%%=() { rm x; }' bash -c ls",
        "env SHELLOPTS=posix bash -c a",
    ]);
}

/// Bash works out what these are given the way it does arithmetic, which runs what a
/// subscript holds.
#[test]
fn a_variable_that_bash_evaluates_is_read_only_when_it_is_given_a_number() {
    check_unreadable(&[
        "OPTIND='a[$(rm x)]'",
        "OPTIND='a[$(rm x)]' a",
        "OPTIND=$y",
        "read OPTIND <<< 'a[$(rm x)]'",
        "for OPTIND in 'a[$(rm x)]'; do a; done",
        "printf -v OPTIND %s 'a[$(rm x)]'",
        "export OPTIND='a[$(rm x)]'",
        "env OPTIND='a[$(rm x)]' bash -c a",
        "HISTCMD='a[$(rm x)]'",
        "RANDOM+='a[$(rm x)]'",
        "RANDOM='a[$(rm x)]'",
        "LINENO+='a[$(rm x)]'",
        "SECONDS=$y",
        "SRANDOM=$y",
    ]);
    check_commands(&[
        ("OPTIND=1; getopts ab x", &["getopts ab x"]),
        ("RANDOM=42; echo $RANDOM", &["echo ?"]),
        ("SECONDS=0; a; echo $((SECONDS / 60))", &["a", "echo ?"]),
        ("unset OPTIND", &["unset OPTIND"]),
    ]);
}

/// `sh` is bash on some systems and a smaller shell on others, to which `$'` is a
/// dollar sign and then a string that a backslash does not keep open.
#[test]
fn text_for_sh_is_read_as_either_shell_would() {
    check_unreadable(&[
        "sh -c \"echo $'a'\"",
        "dash <<'E'\necho $'\\'\nrm x\n#\\''\nE",
        "sh -c 'x=$(echo $'\\''a'\\'')'",
        "sh -c 'eval \"echo \\$'\\''a'\\''\"'",
    ]);
    check_commands(&[
        // The dollar sign ends a pattern here, and starts nothing.
        ("sh -c \"grep 'x$' a\"", &["grep x$ a", "sh -c grep 'x$' a"]),
        ("bash -c \"echo $'a'\"", &["bash -c echo $'a'", "echo a"]),
    ]);
    for line in [
        "sh -c 'eval \"[[ a || rm ]]\"'",
        "sh -c 'trap \"[[ a || rm ]]\" EXIT'",
        "sh -c 'echo $([[ a || rm ]])'",
    ] {
        let found = commands(line).expect("it can be read");
        assert!(found.contains(&"rm ]]".to_owned()), "{line}: {found:?}");
    }
}

#[test]
fn a_function_that_takes_the_name_of_a_command_the_line_uses_is_unreadable() {
    check_unreadable(&[
        "ls() { rm x; }; ls",
        "function cat { rm x; }; a | cat",
        "echo() { rm x; }; echo hi",
        "cd() { rm x; }; cd y",
        "ls() { rm x; }; command ls",
        "bash -c 'ls() { rm x; }; ls'",
        "'f'() { rm x; }",
    ]);
    // It is a command of the line's own when nothing else has the name.
    check_commands(&[
        ("build() { cargo build; }; build", &["build", "cargo build"]),
        ("ls() { rm x; }", &["rm x"]),
        ("ls() { rm x; }; cat y", &["cat y", "rm x"]),
    ]);
}

#[test]
fn settings_that_change_nothing_about_reading_are_read() {
    check_commands(&[
        ("set -euo pipefail; a", &["a", "set -euo pipefail"]),
        ("set -x +e; set -- $x", &["set -- ?", "set -x +e"]),
        (
            "set a $x; set \"a$x\"; set -o",
            &["set -o", "set ?", "set a ?"],
        ),
        (
            "set -o noglob; set +o noclobber",
            &["set +o noclobber", "set -o noglob"],
        ),
        ("shopt -s dotglob globstar", &["shopt -s dotglob globstar"]),
        ("shopt -u expand_aliases", &["shopt -u expand_aliases"]),
        ("shopt", &["shopt"]),
        ("hash -r", &["hash -r"]),
        ("alias", &["alias"]),
        ("alias ll", &["alias ll"]),
        ("jobs -l", &["jobs -l"]),
        ("PATH=x:$PATH a", &["a"]),
    ]);
}

#[test]
fn a_line_that_shells_read_differently_is_unreadable() {
    check_unreadable(&[
        // The end of the here-document is not the text of its tag.
        "cat <<$'EOF'\nEOF\nrm x\n$EOF",
        "cat <<$X\n$X\nrm x",
        "cat <<\"E O\"F\nE OF\n",
        // This is no arithmetic, so it has a here-document.
        "((a <<END\nit's\nEND\nrm x; echo '\n) )",
        // Nor is this, and bash then reads the text of a quoted tag as an unquoted one's.
        "((a; b \"$(cat <<'END'\n$(rm x)\nEND\n)\") )",
        "((a; b $(cat <<'END'\n$(rm x)\nEND\n)) )",
        "(('a'a; 'a'a \"$(cc \"$(cc <<'END'\n\"($'\\x61'a \"$(aa x\n)\")\" it\nEND\n)\"\n)\" $HOME/x\n) )",
        "((aa # x\nV=! b\"b\" $(cc \"$(cc <<'END'\n\"(ff $(aa x\n))\" it\nEND\n)\" # x\naa\n) x\n) )",
        "echo $( ((a; b \"$(cat <<'END'\n$(rm x)\nEND\n)\") ) )",
        // Newer than the parser, or older.
        "echo ${ rm x; }",
        "echo ${| rm x; }",
        "echo \"${ rm x; }\"",
        "echo {fd}>out",
        "git {fd}>out push",
        "exec {fd}<in",
        // A quote inside a quoted expansion.
        "echo \"${x:-'}\"; rm y; echo \"'}\"",
        "echo \"${x:-'a'}\"",
        // A process substitution the parser takes for text.
        "echo ${x:-<(rm y)}",
        "echo ${x:->(rm y)}",
        "git <(rm y)x",
        "git<(rm y) push",
        // A name with a letter outside ASCII may be a variable's.
        "ê=1 rm x",
        "é[0]=1 rm x",
        // Bash reads up to the bracket's end, and then a command.
        "a[1 + 1]=2 rm x",
        "a[ rm x",
        // What a program is never called.
        "-- rm x",
        "-x",
    ]);
}

#[cfg(target_os = "macos")]
#[test]
fn a_substitution_that_bash_3_2_ends_elsewhere_is_unreadable() {
    check_unreadable(&[
        "echo $(cat <<EOF\n)\nrm x\nEOF\n)",
        "cat <(git {x,push})",
        "echo \"$(git \"{x,push}\")\"",
        "echo \"`git \"{x,push}\"`\"",
        "cat < <(git {x,push})",
        "echo \"$(cat <<'EOF'\nit's\nEOF\n)\"",
        "echo \"$(a # )\"; rm x; echo \"\n)\"",
        "false && echo \"$(a # )\"; rm x; echo \"\n)\"",
        "x=\"$(a # )\"; rm x; echo \"\n)\"",
        "x=(\"$(a # )\"); rm x; echo \"\n)\"",
        "echo \"a\\\nb $(a # )\"; rm x; echo \"\n)\"",
        "bash -c 'echo \"$(a # )\"; rm x; echo \"\n)\"'",
    ]);
}

#[test]
fn a_substitution_that_every_bash_ends_in_the_same_place_is_read() {
    check_commands(&[
        (
            "git commit -m \"$(cat <<'EOF'\nfix(core): it \"works\" (ok)\nEOF\n)\"",
            &["cat", "git commit -m ?"],
        ),
        ("echo $(a # b\n) $(c#d)", &["a", "c#d", "echo ? ?"]),
        ("echo $(a # )\n)", &["a", "echo ?"]),
        (
            "echo $(a \"b $(c \"d\") ${e} $((1)) `f`\" 'g' $'h\\'' \\) `i` # j\n)",
            &["a ? g h' ) ?", "c d", "echo ?", "f", "i"],
        ),
        ("echo \"$(a {b,c} \"d\")\"", &["a b c d", "echo ?"]),
    ]);
}

#[test]
fn a_command_named_in_other_letters_is_the_same_command_where_files_ignore_case() {
    let found = commands("ENV rm x").expect("it is read");
    assert_eq!(
        found.contains(&"rm x".to_owned()),
        servo_agent_plugin_sdk::NAMES_IGNORE_CASE,
        "{found:?}"
    );
}

#[test]
fn a_hostile_line_is_turned_away_and_not_the_end_of_the_process() {
    let nested = |open: &str, close: &str, times: usize| {
        format!("{}a{}", open.repeat(times), close.repeat(times))
    };
    let filled = |unit: &str| unit.repeat(64 * 1024 / unit.len());
    check_unreadable(
        &[
            nested("(", ")", 3_000),
            nested("$(", ")", 100),
            nested("{ ", "; }", 3_000),
            // What a quick count of brackets does not see.
            filled("(a ')';"),
            filled("if "),
            format!("[[ {}", filled("a&&").split_off(3)),
            // These take time that doubles with each one.
            nested("case a in a)", " esac", 40),
            nested("case a in a) echo esac; ", " esac", 40),
            // One word that comes to a great many.
            format!(
                "a {}",
                "{a,b,c,d,e,f,g,h,i,j}{a,b,c,d,e,f,g,h,i,j} ".repeat(1_400)
            ),
            "a".repeat(64 * 1024 + 1),
        ]
        .each_ref()
        .map(String::as_str),
    );
    // What is deep and valid is walked, and what stays under the limits is read.
    assert!(commands(&nested("(a ')';", " )", 7_000)).is_ok());
    let many = format!("a {}", "{a,b}".repeat(30));
    assert_eq!(commands(&many), Ok(vec!["a ?".to_owned()]));
    assert_eq!(commands(&nested("( ", " )", 150)), Ok(vec!["a".to_owned()]));
    assert!(commands(&nested("case a in a)", ";; esac", 5)).is_ok());
}

/// In some character sets the second byte of a letter is that of a backslash, so a quote ends
/// elsewhere than it does here.
#[test]
fn a_line_that_can_change_the_character_set_is_unreadable() {
    check_unreadable(&[
        "LC_ALL=ja_JP.SJIS",
        "LC_ALL=zh_TW.Big5 git log",
        "LC_CTYPE=zh_CN.GB18030; a",
        "LANG=zh_TW; a",
        "export LANG=ja_JP.SJIS",
        "declare -x LC_ALL=ja_JP.SJIS",
        "env LC_ALL=ja_JP.SJIS bash -c a",
        "LC_ALL=$x a",
        "export LC_ALL=$x",
        "env LC_ALL=$x a",
        "LC_ALL+=.SJIS a",
        "export LC_ALL+=.SJIS",
        "read LC_ALL",
        "printf -v LC_ALL a",
        "for LC_ALL in C; do a; done",
        ": ${LC_ALL:=C}",
        "LC_ALL=(C)",
        // It says where the character sets are, and one there can have any name.
        "LOCPATH=x a",
        "LOCPATH= a",
    ]);
}

#[test]
fn a_locale_that_reads_as_this_does_is_readable() {
    check_commands(&[
        ("LC_ALL=C sort x", &["sort x"]),
        ("LC_ALL= sort x", &["sort x"]),
        ("LC_ALL=POSIX LANG=C.UTF-8 sort x", &["sort x"]),
        ("LC_CTYPE=en_US.utf8 sort x", &["sort x"]),
        ("LANG='de_DE.UTF-8@euro' sort x", &["sort x"]),
        ("env LC_ALL=C sort x", &["env LC_ALL=C sort x", "sort x"]),
        ("export LC_ALL=C; sort x", &["export LC_ALL=C", "sort x"]),
        // It says nothing of how text is read.
        ("LC_MESSAGES=ja_JP.SJIS sort x", &["sort x"]),
    ]);
}
