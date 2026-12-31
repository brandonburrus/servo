use super::*;
use crate::run::Given;
use crate::template::Template;

fn checked(line: &str) -> Result<(), String> {
    check(&Template::read(line).expect("a template").pieces)
}

fn filled(line: &str, value: Value) -> Result<String, String> {
    let pieces = Template::read(line).expect("a template").pieces;
    let pieces = pieces.into_iter().map(|piece| {
        let seen = !matches!(piece, Piece::Text(_));
        let given = Given {
            value: value.clone(),
            from_step: true,
        };
        (piece, seen.then_some(Seen::One(Some(given))))
    });
    fill(&pieces.collect::<Vec<_>>())
}

fn text(text: &str) -> Value {
    Value::Text(text.to_owned())
}

#[test]
fn a_value_can_be_an_argument() {
    for line in [
        "cargo test",
        "cargo test --package {{name}}",
        "grep -n {{name}} src | head -3",
        "FAST=1 npm test {{name}} && echo 'done' # it's fine",
        "python3 scripts/check.py --file={{name}}",
        "(cd app; npm test -- {{name}}) 2>&1",
        "if test -f {{name}}; then echo yes; fi",
        "git diff \"$(git merge-base main HEAD)\" -- {{name}}",
        "sed -n 's/a/b/p' {{name}} > out.txt",
        "awk '{print $1}' {{name}}",
        "awk -F , -v n=1 '{print $n}' {{name}}",
        "awk -F, -f count.awk {{name}}",
        "sed -n -e 1p -e 2p {{name}}",
        "sed -i.bak 's/a/b/' {{name}}",
        "jq -r --arg name {{name}} '.[$name]' all.json",
        "jq -f pick.jq {{name}}",
        "ls 2>&1 {{name}}",
        "sort {{name}} > out.txt",
        "find src -name {{name}}",
        "timeout 60 cargo test {{name}}",
        "find src -exec grep {{name}} {} +",
        "grep 'end$' {{name}}",
        "echo ${HOME} \"${a:-b}\" {{name}}",
        "cargo make {{name}}",
        "test -n {{name}}",
        "printf %s {{name}}",
        "for file in {{name}}; do wc \"$file\"; done",
    ] {
        assert_eq!(checked(line), Ok(()), "{line}");
    }
}

#[test]
fn a_value_is_refused_where_it_could_run() {
    for (line, why) in [
        ("echo \"{{name}}\"", "inside quotes"),
        ("echo '{{name}}'", "inside quotes"),
        ("{{name}} --version", "the name of the command"),
        ("true && {{name}}", "the name of the command"),
        ("if {{name}}; then ls; fi", "the name of the command"),
        ("A={{name}} make", "assigned to a variable"),
        ("env PATH={{name}} make", "assigned to a variable"),
        ("xargs {{name}}", "the name of the command"),
        ("sudo -u bob {{name}}", "the name of the command"),
        ("timeout 5 {{name}}", "the name of the command"),
        ("find . -exec {{name}} {} +", "the name of the command"),
        ("[[ {{name}} = a ]]", "`[[ ]]`"),
        ("echo $(({{name}} + 1))", "arithmetic"),
        ("cat <<E\n{{name}}\nE", "a here-document"),
        ("cat <<< {{name}}", "a here-document"),
        ("echo `ls {{name}}`", "backquotes"),
        ("eval ls {{name}}", "`eval`"),
        ("bash -c {{name}}", "`bash`"),
        ("bash -ec 'x' {{name}}", "`bash`"),
        ("env -i /bin/sh -c {{name}}", "the name of the command"),
        ("find . -exec sh -c {{name}} {} +", "`sh`"),
        ("xargs python3.12 -c {{name}}", "`python3.12`"),
        ("node --eval={{name}} --eval x", "`node`"),
        ("ssh host ls {{name}}", "`ssh`"),
        ("awk {{name}} file", "`awk`"),
        ("sed -n {{name}} file", "`sed`"),
        ("sed --expression={{name}} file", "`sed`"),
        ("sed -e 's/a/b/' -e {{name}} file", "`sed`"),
        ("sed -ne {{name}} file", "`sed`"),
        ("sed -i '' {{name}} file", "`sed`"),
        ("sed -f {{name}} file", "`sed`"),
        ("awk -F , {{name}} file", "`awk`"),
        ("awk -v n=1 {{name}}", "`awk`"),
        ("awk -v {{name}} '{print}' file", "`awk`"),
        ("jq -r {{name}} file", "`jq`"),
        ("jq --arg {{name}} x . file", "`jq`"),
        ("jq --arg n x {{name}}", "`jq`"),
        ("jq --indent 2 {{name}}", "`jq`"),
        ("echo \\{{name}}", "follow `\\`"),
        ("echo ${{name}}", "follow `$`"),
        ("ls # {{name}}", "in a comment"),
        ("ls > {{name}}", "`<` and `>`"),
        ("ls >>{{name}}", "`<` and `>`"),
        ("ls > out/{{name}}", "`<` and `>`"),
        ("cat < \"$HOME\"/{{name}}.txt", "`<` and `>`"),
        ("make {{name}}", "`make`"),
        ("env A=1 make -C app {{name}}", "`make`"),
        ("make NAME={{name}}", "`make`"),
        ("let {{name}}", "`let`"),
        ("unset {{name}}", "`unset`"),
        ("builtin unset {{name}}", "`unset`"),
        ("test -v {{name}}", "`test`"),
        ("[ ! -v {{name}} ]", "`[`"),
        ("export {{name}}", "`export`"),
        ("read -r {{name}}", "`read`"),
        ("printf -v {{name}} x", "`printf`"),
        ("echo ${a[{{name}}]}", "inside `${ }`"),
        ("echo $'it\\'s' {{name}}", "`$'...'`"),
        ("ls 2>&1 {{name}} 'a", "never closed"),
    ] {
        let refused = checked(line).expect_err(line);
        assert!(refused.contains(why), "{line}: {refused}");
    }
}

#[test]
fn each_value_is_quoted_and_a_list_is_one_argument_for_each_entry() {
    let hostile = "a'; rm -rf / #\n$(id) `id`";
    assert_eq!(
        filled("echo {{name}}", text(hostile)),
        Ok("echo 'a'\\''; rm -rf / #\n$(id) `id`'".to_owned())
    );
    let list = Value::List(vec!["a b".to_owned(), "c".to_owned()]);
    assert_eq!(
        filled("ls {{name}} | wc", list.clone()),
        Ok("ls 'a b' 'c' | wc".to_owned())
    );
    let refused = filled("ls --file={{name}}", list).expect_err("a part of an argument");
    assert!(refused.contains("an argument by itself"), "{refused}");
}

#[test]
fn a_text_that_looks_like_an_option_is_refused_and_a_number_is_not() {
    for value in ["-inf", "-nan", "-infinity", "-1 -rf", "-e1"] {
        filled("rm {{name}}", text(value)).expect_err(value);
    }
    let refused = filled("rm {{name}}", text("-rf")).expect_err("an option");
    assert!(
        refused.contains("{{name}} begins with `-`") && refused.contains("option"),
        "{refused}"
    );
    assert_eq!(
        filled("run --at={{name}}", text("-rf")),
        Ok("run --at='-rf'".to_owned())
    );
    assert_eq!(
        filled("run {{name}}", Value::Number(-2.0)),
        Ok("run '-2'".to_owned())
    );
}

#[test]
fn what_is_too_large_or_has_a_zero_byte_is_refused() {
    let large = filled("echo {{name}}", text(&"a".repeat(LINE_MAX))).expect_err("too large");
    assert!(large.contains("256 KiB"), "{large}");
    let zero = filled("echo {{name}}", text("a\0b")).expect_err("a zero byte");
    assert!(zero.contains("zero byte"), "{zero}");
}

/// What the shell makes of a line is the only proof that a value stays one argument.
#[cfg(unix)]
#[test]
fn bash_reads_each_value_as_one_argument() {
    for hostile in [
        "$(echo no)",
        "a'b\"c",
        "a; echo no",
        "*",
        "a\\",
        "`echo no`",
        "a\nb",
        "~",
        "{a,b}",
    ] {
        let line = filled("printf '[%s]' {{name}}", text(hostile)).expect("a line");
        let ran = std::process::Command::new("bash")
            .args(["-c", &line])
            .output();
        let ran = ran.expect("bash runs");
        assert_eq!(String::from_utf8_lossy(&ran.stdout), format!("[{hostile}]"));
    }
}
