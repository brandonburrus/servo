//! Finding every command in a line, wherever it sits, and its words.

use super::{check_commands, check_unreadable, commands};

#[test]
fn a_command_is_found_wherever_it_sits() {
    check_commands(&[
        ("", &[]),
        ("# rm x", &[]),
        ("  rm   x  ", &["rm x"]),
        ("cd a && git push", &["cd a", "git push"]),
        ("a; b | c & d || e", &["a", "b", "c", "d", "e"]),
        ("a |& b", &["a", "b"]),
        ("a\nb # c\nd", &["a", "b", "d"]),
        ("! rm x", &["rm x"]),
        ("(rm x)", &["rm x"]),
        ("( (rm x) )", &["rm x"]),
        ("((rm x) )", &["rm x"]),
        ("!(rm x)", &["rm x"]),
        ("{ rm x; }", &["rm x"]),
        (
            "if a; then b; elif c; then d; else e; fi",
            &["a", "b", "c", "d", "e"],
        ),
        ("while a; do b; done", &["a", "b"]),
        ("until a; do b; done", &["a", "b"]),
        ("for f in a b; do rm $f; done", &["rm ?"]),
        ("for f in $(ls); do rm x; done", &["ls", "rm x"]),
        ("for ((i=0; i<3; i++)); do rm x; done", &["rm x"]),
        ("case $x in a|b) c;; (*) d;; esac", &["c", "d"]),
        ("case $(a) in $(b)) c;& *) d;; esac", &["a", "b", "c", "d"]),
        ("f() { rm x; }", &["rm x"]),
        ("function f { rm x; } > out", &["rm x"]),
        ("f() ( rm x )", &["rm x"]),
        ("coproc rm x", &["rm x"]),
        ("coproc NAME { rm x; }", &["rm x"]),
        ("FOO=1 rm x", &["rm x"]),
        (">out rm x 2>&1 <in", &["rm x"]),
        (
            "[[ -n $(rm x) && ( a == $(b) || ! -f $(c) ) ]]",
            &["b", "c", "rm x"],
        ),
        ("[ -f x ] && rm x", &["[ -f x ]", "rm x"]),
    ]);
}

#[test]
fn a_command_is_found_inside_a_word() {
    check_commands(&[
        ("echo $(rm x)", &["echo ?", "rm x"]),
        ("echo `rm x`", &["echo ?", "rm x"]),
        (r"echo `echo \`rm x\``", &["echo ?", "echo ?", "rm x"]),
        ("echo \"a $(rm x) b\"", &["echo ?", "rm x"]),
        ("echo \"$(b \"$(rm x)\")\"", &["b ?", "echo ?", "rm x"]),
        ("echo '$(rm x)'", &["echo $(rm x)"]),
        ("cat <(rm x) > >(b)", &["b", "cat ?", "rm x"]),
        ("cat < <(rm x)", &["cat", "rm x"]),
        (
            "diff --from-file=<(rm x) a=<(b)",
            &["b", "diff ? ?", "rm x"],
        ),
        ("cat <<EOF\na $(rm x)\n`b`\nEOF", &["b", "cat", "rm x"]),
        ("cat <<'EOF'\na $(rm x)\nEOF", &["cat"]),
        ("cat <<-EOF\n\t$(rm x)\n\tEOF\nb", &["b", "cat", "rm x"]),
        ("cat <<A <<B\n$(a)\nA\n$(b)\nB", &["a", "b", "cat"]),
        ("cat <<< $(rm x)", &["cat", "rm x"]),
        ("cat > $(rm x)", &["cat", "rm x"]),
        ("a=$(rm x)", &["rm x"]),
        ("a=$(rm x) b", &["b", "rm x"]),
        ("a=(1 $(rm x) \"$(b)\")", &["b", "rm x"]),
        ("a[0]=$(rm x)", &["rm x"]),
        ("a+=$(rm x)", &["rm x"]),
        ("export a=$(rm x)", &["export ?", "rm x"]),
        ("a b=~/x c+=~ d=(1 $(rm x))", &["a ? ? ?", "rm x"]),
        ("declare -a a=([0]=$(rm x) y)", &["declare -a ?", "rm x"]),
        ("a \"$X\"*.b", &["a ?"]),
        ("echo ${x:-$(rm x)}", &["echo ?", "rm x"]),
        ("echo \"${x:-$(rm x)}\"", &["echo ?", "rm x"]),
        ("echo \"${x:-\"$(rm x)\"}\"", &["echo ?", "rm x"]),
        ("echo ${x=$(rm x)}", &["echo ?", "rm x"]),
        ("echo ${x:?$(rm x)}", &["echo ?", "rm x"]),
        ("echo ${x+$(rm x)}", &["echo ?", "rm x"]),
        ("echo ${x#$(rm x)}", &["echo ?", "rm x"]),
        ("echo ${x%%`rm x`}", &["echo ?", "rm x"]),
        ("echo ${x/$(a)/$(b)}", &["a", "b", "echo ?"]),
        ("echo ${x//a/$(b)}", &["b", "echo ?"]),
        ("echo ${x^^$(a)}", &["a", "echo ?"]),
        ("echo ${x:-${y:-$(rm x)}}", &["echo ?", "rm x"]),
        ("echo {a,$(rm x)}", &["echo a ?", "rm x"]),
        ("echo ~$(rm x)", &["echo ?", "rm x"]),
    ]);
}

#[test]
fn quotes_and_escapes_are_removed_before_a_command_is_matched() {
    check_commands(&[
        ("g\"i\"t pu'sh'", &["git push"]),
        (r"\git push", &["git push"]),
        (r"g\it p\u\s\h", &["git push"]),
        ("gi\\\nt pu\\\nsh", &["git push"]),
        (r"$'\x67\151t' $'push\n'", &["git push\n"]),
        (r"$'it\'s' a", &["it's a"]),
        (
            r#"rm $'\a\b\e\E\f\r\t\v\\\"\'\101'"#,
            &["rm \u{7}\u{8}\u{1b}\u{1b}\u{c}\r\t\u{b}\\\"'A"],
        ),
        (r"rm $'\xff' $'\400' $'\q'", &["rm ? ? ?"]),
        ("rm ''", &["rm "]),
        ("rm \"a b\" 'c d'", &["rm a b c d"]),
        (r#"echo "\$x \` \" \\ \a""#, &[r#"echo $x ` " \ \a"#]),
        ("rm \"*.txt\" \\* '[a]'", &["rm *.txt * [a]"]),
        ("echo ~/a ~ \"~\" a~", &["echo /home/me/a /home/me ~ a~"]),
        ("echo a#b", &["echo a#b"]),
    ]);
    // `\$(` is a dollar sign and then a subshell where none can be.
    check_unreadable(&[r"echo \$(rm x)"]);
}

#[test]
fn a_word_known_only_when_it_runs_is_left_open() {
    check_commands(&[
        ("git $X", &["git ?"]),
        ("git \"$X\" push", &["git ? push"]),
        ("git pu$X", &["git ?"]),
        ("rm *.txt a?b [ab]c", &["rm ? ? ?"]),
        ("rm a[b", &["rm a[b"]),
        ("rm ~other/x ~+ ~- ~}/x", &["rm ? ? ? ?"]),
        ("echo $? $# $$ $! $1 $@ ${#x}", &["echo ? ? ? ? ? ? ?"]),
        ("echo $\"hi\"", &["echo ?"]),
        ("echo $", &["echo $"]),
        (r#"echo "$" $'\u0041' $'a\0b'"#, &["echo $ ? ?"]),
    ]);
}

#[test]
fn braces_are_expanded_where_they_only_list_words() {
    check_commands(&[
        ("{git,push,-f}", &["git push -f"]),
        ("git pu{sh,ll} {,a}b", &["git push pull b ab"]),
        ("{,rm} x", &["rm x"]),
        ("rm {,}", &["rm"]),
        ("rm {a,{b,c}d}", &["rm a bd cd"]),
        ("rm {a} \"{a,b}\" \\{a,b}", &["rm {a} {a,b} {a,b}"]),
        // The parser and bash do not pair these alike.
        ("rm {a,b {a,{b}} {a},} {,{}", &["rm ? ? ? ?"]),
        ("rm {a,\"b c\"}", &["rm a b c"]),
        ("rm {1..3} {a..c}", &["rm ? ?"]),
    ]);
}

/// A loop is read again from where its body ends, and what the first reading noted about a
/// function in it must not be taken for something of the second.
#[test]
fn a_loop_read_twice_keeps_nothing_of_the_first_time() {
    let list = "{0,1,2,3,4,5,6,7,8,9}".repeat(3);
    for length in [10, 30, 45, 60, 75, 90] {
        let long = "P".repeat(length);
        let line = format!("y=$(while true; do echo {long}{list}; f() {{ :; }} > a; cd x; done)");
        if let Err(why) = commands(&line) {
            assert_ne!(why, "reading it failed", "{length}");
        }
    }
}

#[test]
fn a_line_that_does_not_parse_is_unreadable() {
    check_unreadable(&[
        "rm 'x",
        "rm \"x",
        "rm $(x",
        "rm `x",
        "rm ${x",
        "if a; then b",
        "a) b",
        "a && ",
        "( rm x",
        "cat <<EOF\nx",
        "select x in a; do rm x; done",
        "rm x\0",
        "rm x\u{1}",
    ]);
}
