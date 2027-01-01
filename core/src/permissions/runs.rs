//! What a command runs besides itself.
//!
//! A wrapper is looked through by reading its own options, because the command it
//! starts is wherever those end. When that cannot be told, neither can what runs.

use std::path::{Path, PathBuf};

use servo_agent_plugin_sdk::folded_name;

use super::find::{FindWord, read_find};
use super::line::{Text, Word};
use super::links::{hops, plain};
use super::options::{Given, Grammar, leading, unclear_at};
use super::walk::{Flow, Scope, Stdin, Walker, add_place, is_name, is_number, moved};

const INPUT: &str = "a shell takes its script from its input";

const EXEC: Grammar = Grammar {
    flags: "cl",
    valued: "a",
    ..Grammar::NONE
};
const COMMAND: Grammar = Grammar {
    flags: "pvV",
    ..Grammar::NONE
};
const TIME: Grammar = Grammar {
    flags: "aphlvq",
    valued: "fo",
    long: "append portability verbose quiet format= output=",
    ..Grammar::NONE
};
const NICE: Grammar = Grammar {
    valued: "n",
    long: "adjustment=",
    digits: true,
    ..Grammar::NONE
};
const TIMEOUT: Grammar = Grammar {
    flags: "fpv",
    valued: "ks",
    long: "kill-after= signal= foreground preserve-status verbose",
    ..Grammar::NONE
};
const ENV: Grammar = Grammar {
    flags: "i0v",
    valued: "uCPSa",
    long: "ignore-environment null debug unset= chdir= split-string= argv0= block-signal? \
           default-signal? ignore-signal? list-signal-handling",
    ..Grammar::NONE
};
const SUDO: Grammar = Grammar {
    flags: "ABbEeHiKklNnPSsVv",
    valued: "CDgpRrTtUu",
    long: "askpass background bell close-from= chdir= preserve-env? edit group= set-home login \
           remove-timestamp reset-timestamp list non-interactive preserve-groups prompt= chroot= \
           role= stdin shell type= command-timeout= other-user= user= validate version no-update",
    ..Grammar::NONE
};
const XARGS: Grammar = Grammar {
    flags: "0oprtx",
    valued: "adEIJLnPRSs",
    attached: "eil",
    long: "null arg-file= delimiter= eof? replace? max-lines? max-args= max-procs= max-chars= \
           no-run-if-empty verbose interactive exit open-tty show-limits process-slot-var=",
    ..Grammar::NONE
};
/// The options of `servo` that stand before its command and leave it that command.
const SERVO: Grammar = Grammar {
    valued: "c",
    long: "cwd=",
    ..Grammar::NONE
};

/// Settings of `set` that change nothing about how a line is read, by letter and
/// by name. The rest turn on aliases, history, or another shell's rules.
const SET_LETTERS: &str = "abefhmnptuvxCEPT";
const SET_NAMES: [&str; 12] = [
    "allexport",
    "errexit",
    "errtrace",
    "functrace",
    "monitor",
    "noclobber",
    "noexec",
    "noglob",
    "notify",
    "nounset",
    "pipefail",
    "verbose",
];
/// The same for `shopt`. `nullglob` is not one, since it takes away a word that
/// was read as an argument, and neither is `lastpipe`, with which the last part of a
/// pipeline can move the shell itself.
const SHOPT_NAMES: [&str; 8] = [
    "dotglob",
    "failglob",
    "globstar",
    "huponexit",
    "inherit_errexit",
    "nocaseglob",
    "nocasematch",
    "sourcepath",
];

/// The program a command's name runs: its last part, in the letters files are
/// compared in.
pub(super) fn program(name: &str) -> String {
    let last = match name.rsplit('/').next() {
        Some(last) if !last.is_empty() => last,
        _ => name,
    };
    folded_name(last)
}

/// Whether `name` is a setting that leaves reading a line as it is.
pub(super) fn is_plain_setting(name: &str) -> bool {
    name == "xtrace" || SET_NAMES.contains(&name)
}

pub(super) fn is_plain_shopt(name: &str) -> bool {
    SHOPT_NAMES.contains(&name)
}

pub(super) fn are_plain_letters(letters: &str) -> bool {
    letters.chars().all(|letter| SET_LETTERS.contains(letter))
}

impl Walker<'_> {
    /// Take in a command, and everything it starts.
    pub(super) fn run(&mut self, words: Vec<Word>, scope: &Scope, stdin: &Stdin) -> Flow {
        let Some(name) = words.first().and_then(Word::known).map(str::to_owned) else {
            let why = match words.first().map(|word| self.quoted(word)) {
                Some(name) if name.starts_with('`') => {
                    format!("the command name {name} is only known when it runs")
                }
                _ => "a command's name is only known when it runs".to_owned(),
            };
            self.fail(&why);
            return Flow::stay(scope);
        };
        // `time -- rm x` runs `rm` in some shells, and no program has such a name.
        if name.starts_with('-') {
            self.fail("a command's name looks like an option");
        }
        if !self.spend(words.len()) {
            return Flow::stay(scope);
        }
        self.record(words.clone(), scope, stdin);
        let program = program(&name);
        let rest = &words[1..];
        let Some(inner) = self.deeper(scope) else {
            return Flow::stay(scope);
        };
        match program.as_str() {
            "cd" | "pushd" | "popd" if name == program => {
                return self.change_folder(&program, rest, scope);
            }
            // These two run what follows in the shell itself.
            "command" => return self.command_builtin(rest, &inner, stdin),
            "builtin" => return self.after(rest, 0, &inner, stdin),
            "eval" => return self.eval(rest, &inner),
            "exec" => self.exec(rest, inner, stdin),
            "nohup" => {
                self.reading.nohup |= self.tracked == 0 && !rest.is_empty();
                self.simple_wrapper(&program, rest, &Grammar::NONE, &inner, stdin);
            }
            "wait" | "pkill" | "killall" => {
                self.end_background();
                self.check_builtin(&program, rest, scope);
            }
            "kill" => {
                // Signal 0 only asks whether a process is there, and `-l` lists signals.
                let first = rest.first().and_then(Word::known);
                if !matches!(first, Some("-0" | "-l" | "-L")) {
                    self.end_background();
                }
                self.check_builtin(&program, rest, scope);
            }
            "time" => self.simple_wrapper(&program, rest, &TIME, &inner, stdin),
            "nice" => self.simple_wrapper(&program, rest, &NICE, &inner, stdin),
            "timeout" => self.timeout(rest, &inner, stdin),
            "env" => self.env(rest.to_vec(), inner, stdin),
            "sudo" => self.sudo(rest, inner, stdin),
            "xargs" => self.xargs(rest, &inner),
            "find" => self.find(rest, &inner, stdin),
            "trap" => self.trap(rest, &inner),
            "bash" | "sh" | "dash" => self.shell(&program, rest, &inner, stdin),
            "zsh" | "ksh" | "mksh" | "ash" | "rbash" | "fish" | "csh" | "tcsh" | "yash" => {
                self.other_shell(rest, scope);
            }
            "servo" => self.servo_elsewhere(&words, inner, stdin),
            _ => self.check_builtin(&program, rest, scope),
        }
        self.start_hosted(&program, rest, scope);
        Flow::stay(scope)
    }

    /// Run what is left of `rest` from `at` on, past a `--`.
    fn after(&mut self, rest: &[Word], at: usize, scope: &Scope, stdin: &Stdin) -> Flow {
        let mut rest = rest.get(at..).unwrap_or_default();
        if at == 0 && rest.first().and_then(Word::known) == Some("--") {
            rest = &rest[1..];
        }
        if rest.is_empty() {
            return Flow::stay(scope);
        }
        self.run(rest.to_vec(), scope, stdin)
    }

    /// The options in front of what a wrapper starts, and where that is.
    fn wrapped(
        &mut self,
        program: &str,
        rest: &[Word],
        grammar: &Grammar,
    ) -> Option<(Vec<Given>, usize)> {
        let read = leading(rest, grammar);
        if read.is_none() {
            self.fail_at(program, rest, unclear_at(rest, grammar));
        }
        read
    }

    fn simple_wrapper(
        &mut self,
        program: &str,
        rest: &[Word],
        grammar: &Grammar,
        scope: &Scope,
        stdin: &Stdin,
    ) {
        if let Some((_, at)) = self.wrapped(program, rest, grammar)
            && at < rest.len()
        {
            self.run(rest[at..].to_vec(), scope, stdin);
        }
    }

    fn command_builtin(&mut self, rest: &[Word], scope: &Scope, stdin: &Stdin) -> Flow {
        match self.wrapped("command", rest, &COMMAND) {
            // `-v` only says what the name is.
            Some((options, at)) if at < rest.len() && !has(&options, &["v", "V"]) => {
                self.run(rest[at..].to_vec(), scope, stdin)
            }
            _ => Flow::stay(scope),
        }
    }

    fn exec(&mut self, rest: &[Word], mut scope: Scope, stdin: &Stdin) {
        let Some((options, at)) = self.wrapped("exec", rest, &EXEC) else {
            return;
        };
        scope.servo_env |= has(&options, &["c"]);
        if at < rest.len() {
            self.run(rest[at..].to_vec(), &scope, stdin);
        }
    }

    fn timeout(&mut self, rest: &[Word], scope: &Scope, stdin: &Stdin) {
        let Some((_, at)) = self.wrapped("timeout", rest, &TIMEOUT) else {
            return;
        };
        match rest.get(at) {
            Some(duration) if duration.text == Text::Number || duration.is_operand() => {
                self.after(rest, at + 1, scope, stdin);
            }
            Some(_) => self.fail_at("timeout", rest, at),
            None => {}
        }
    }

    fn env(&mut self, mut rest: Vec<Word>, mut scope: Scope, stdin: &Stdin) {
        // `-S` puts more words in front, options among them.
        loop {
            if !self.spend(rest.len() + 1) {
                return;
            }
            let Some((options, mut at)) = self.wrapped("env", &rest, &ENV) else {
                return;
            };
            let mut split = None;
            for given in &options {
                let value = given.value.as_ref();
                match given.name.as_str() {
                    "i" | "ignore-environment" => scope.servo_env = true,
                    "u" | "unset" => {
                        let name = value.map(Word::lead).unwrap_or_default();
                        scope.servo_env |= name.starts_with("SERVO_");
                    }
                    "C" | "chdir" => {
                        scope.places = moved(&scope.places, value.and_then(Word::known));
                    }
                    "S" | "split-string" => {
                        let Some(words) = value.and_then(Word::known).and_then(split_string) else {
                            self.fail("`env -S` is given text that Servo does not split");
                            return;
                        };
                        split = Some(words);
                    }
                    _ => {}
                }
            }
            if let Some(words) = split {
                let words = words
                    .into_iter()
                    .map(|word| Word::new(Text::Known(word), None));
                rest = words.chain(rest.drain(at..)).collect();
                continue;
            }
            while let Some(word) = rest.get(at) {
                if word.known() == Some("-") {
                    scope.servo_env = true;
                } else if let Some((name, value)) = word.lead().split_once('=') {
                    let value = word.known().map(|_| value);
                    scope.servo_env |= self.set_to(name, false, value);
                } else {
                    break;
                }
                at += 1;
            }
            if at < rest.len() {
                self.run(rest[at..].to_vec(), &scope, stdin);
            }
            return;
        }
    }

    /// `servo --cwd dir run x` is `servo run x` in another folder, as `env -C` is, so
    /// what an entry says about `servo run` is about it too.
    fn servo_elsewhere(&mut self, words: &[Word], mut scope: Scope, stdin: &Stdin) {
        let rest = &words[1..];
        let Some((options, at)) = leading(rest, &SERVO) else {
            // Another option Servo has comes first, which hides nothing unless the
            // folder follows it.
            let mut options = rest.iter().take_while(|word| !word.is_operand());
            if options.any(|word| word.lead().starts_with("--cwd")) {
                self.fail_at("servo", rest, unclear_at(rest, &SERVO));
            }
            return;
        };
        let Some(folder) = options.iter().find(|given| given.name == "cwd") else {
            return;
        };
        scope.places = moved(&scope.places, folder.value.as_ref().and_then(Word::known));
        if at < rest.len() {
            let mut inner = vec![words[0].clone()];
            inner.extend_from_slice(&rest[at..]);
            self.run(inner, &scope, stdin);
        }
    }

    fn sudo(&mut self, rest: &[Word], mut scope: Scope, stdin: &Stdin) {
        let Some((options, mut at)) = self.wrapped("sudo", rest, &SUDO) else {
            return;
        };
        // It starts a command with an environment of its own.
        scope.servo_env = true;
        while let Some((name, _)) = rest.get(at).and_then(|word| word.lead().split_once('=')) {
            self.set(name, false);
            at += 1;
        }
        if has(&options, &["e", "edit", "l", "list"]) {
            return;
        }
        if at < rest.len() {
            self.run(rest[at..].to_vec(), &scope, stdin);
        } else if has(&options, &["i", "s", "login", "shell"]) {
            self.fail(INPUT);
        }
    }

    fn xargs(&mut self, rest: &[Word], scope: &Scope) {
        let Some((options, at)) = self.wrapped("xargs", rest, &XARGS) else {
            return;
        };
        if at >= rest.len() {
            return;
        }
        let mut replaced = None;
        let mut appends = true;
        for given in &options {
            let value = given.value.as_ref().map_or("{}", |value| value.lead());
            match given.name.as_str() {
                "I" | "i" | "replace" => {
                    replaced = Some((value.to_owned(), false));
                    appends = false;
                }
                "J" => replaced = Some((value.to_owned(), true)),
                _ => {}
            }
        }
        let mut words = rest[at..].to_vec();
        if let Some((mark, many)) = replaced {
            for word in &mut words {
                replace(word, &mark, many);
            }
        }
        if appends {
            words.push(Word::new(Text::Many, None));
        }
        self.run(words, scope, &Stdin::Elsewhere);
    }

    fn find(&mut self, rest: &[Word], scope: &Scope, stdin: &Stdin) {
        let read = match read_find(rest) {
            Ok(read) => read,
            Err(at) => {
                self.fail_at("find", rest, at);
                return;
            }
        };
        for word in read {
            let FindWord::Starts {
                mut command,
                together,
                in_folder,
            } = word
            else {
                continue;
            };
            for word in &mut command {
                replace(word, "{}", together);
            }
            let scope = if in_folder {
                scope.at(vec![None])
            } else {
                scope.clone()
            };
            self.run(command, &scope, stdin);
        }
    }

    fn eval(&mut self, rest: &[Word], scope: &Scope) -> Flow {
        let rest = match rest.first().and_then(Word::known) {
            Some("--") => &rest[1..],
            _ => rest,
        };
        let texts: Option<Vec<&str>> = rest.iter().map(Word::known).collect();
        let Some(texts) = texts else {
            let at = rest.iter().position(|word| word.known().is_none());
            self.fail_at("eval", rest, at.unwrap_or_default());
            return Flow::stay(scope);
        };
        self.code(&texts.join(" "), scope)
    }

    /// Read text that is not in the line as written.
    fn code(&mut self, text: &str, scope: &Scope) -> Flow {
        let scope = Scope {
            base: None,
            ..scope.clone()
        };
        self.text(text, &scope)
    }

    fn trap(&mut self, rest: &[Word], scope: &Scope) {
        let rest = match rest.first().and_then(Word::known) {
            Some("--") => &rest[1..],
            Some(option) if option.starts_with('-') && option != "-" => return,
            _ => rest,
        };
        // With one word it only names a signal.
        let [text, _, ..] = rest else {
            return;
        };
        match text.known() {
            Some("-") => {}
            Some(text) => {
                self.later += 1;
                self.code(text, scope);
                self.later -= 1;
            }
            None => self.fail_at("trap", rest, 0),
        }
    }

    /// A shell that reads as bash does, or nearly.
    fn shell(&mut self, program: &str, rest: &[Word], scope: &Scope, stdin: &Stdin) {
        let mut runs_text = false;
        let mut from_input = false;
        let mut at = 0;
        while let Some(word) = rest.get(at) {
            let Some(option) = word.known() else {
                if word.is_operand() {
                    break;
                }
                self.fail_at(program, rest, at);
                return;
            };
            if !option.starts_with(['-', '+']) {
                break;
            }
            at += 1;
            match option {
                "-" | "--" => break,
                "--version" | "--help" => return,
                "--norc" | "--noprofile" | "--login" | "--verbose" | "--noediting" => continue,
                _ if option.starts_with("--") => {
                    self.fail_at(program, rest, at - 1);
                    return;
                }
                _ => {}
            }
            for letter in option[1..].chars() {
                let named = match letter {
                    'c' => {
                        runs_text = true;
                        true
                    }
                    's' => {
                        from_input = true;
                        true
                    }
                    'l' => true,
                    'o' | 'O' => {
                        let name = rest.get(at).and_then(Word::known).unwrap_or_default();
                        at += 1;
                        if letter == 'o' {
                            is_plain_setting(name)
                        } else {
                            is_plain_shopt(name)
                        }
                    }
                    letter => SET_LETTERS.contains(letter),
                };
                if !named {
                    self.fail("a shell is started with settings that change how it reads");
                    return;
                }
            }
        }
        let scope = &Scope {
            sh: program != "bash",
            ..scope.clone()
        };
        let operand = rest.get(at);
        if runs_text {
            match operand.map(Word::known) {
                Some(Some(text)) => {
                    self.code(text, scope);
                }
                Some(None) => self.fail_at(program, rest, at),
                None => {}
            }
        } else if let Some(script) = operand.filter(|_| !from_input) {
            self.expect_script(script, scope);
        } else {
            match stdin {
                Stdin::Text(script) if script.known().is_some() => {
                    let text = script.known().unwrap_or_default().to_owned();
                    self.code(&text, scope);
                }
                _ => self.fail(INPUT),
            }
        }
    }

    /// A shell whose text the parser would misread.
    fn other_shell(&mut self, rest: &[Word], scope: &Scope) {
        match rest.first() {
            Some(word) if matches!(word.known(), Some("--version" | "--help")) => {}
            Some(script) if script.is_operand() && script.known() != Some("-") => {
                self.expect_script(script, scope);
            }
            _ => self.fail("it runs text in a shell that is not read here"),
        }
    }

    /// A script is a program like any other, unless it comes from the line. The
    /// file that stands for the input has more than one spelling.
    pub(super) fn expect_script(&mut self, script: &Word, scope: &Scope) {
        let whole = script.known().is_some();
        let lead = script.lead();
        // A pattern only comes to files that are there, and never goes up. Any
        // other unknown part could lead to any file.
        let certain = whole || matches!(script.text, Text::Pattern(_));
        let is_input = |place: &Option<PathBuf>| {
            let path = match place {
                Some(place) => place.join(lead),
                // From somewhere nobody knows, it may go up to the top.
                None => Path::new("/").join(lead),
            };
            // Going up from a link leads somewhere else than its name says.
            let mut paths = hops(&path);
            paths.push(plain(&path));
            paths.iter().any(|path| {
                let path = path.to_string_lossy().to_lowercase();
                ["/dev/", "/proc/"].iter().any(|folder| {
                    path.starts_with(folder)
                        || !whole && (path == "/" || folder.starts_with(path.as_str()))
                })
            })
        };
        if lead.is_empty() || !certain || scope.places.iter().any(is_input) {
            self.fail(INPUT);
        }
    }

    /// Take in the command a Servo command starts, by its own word for where that
    /// is.
    fn start_hosted(&mut self, program: &str, rest: &[Word], scope: &Scope) {
        let Some(command) = self.setting.hosted.get(program).cloned() else {
            return;
        };
        // A word nobody knows yet still has a place, and is no divider.
        let argv: Vec<String> = rest
            .iter()
            .map(|word| word.known().unwrap_or("\u{fffd}").to_owned())
            .collect();
        match command.starts(&argv) {
            Some(at) => {
                // Several words in place of one would move where it starts.
                if let Some(several) = rest.iter().take(at).position(|word| !word.is_one()) {
                    self.fail_at(program, rest, several);
                }
                if at < rest.len()
                    && let Some(scope) = self.deeper(scope)
                {
                    self.tracked += 1;
                    self.run(rest[at..].to_vec(), &scope, &Stdin::Inherited);
                    self.tracked -= 1;
                }
            }
            None => {
                // It starts nothing as it reads now. The unknown words may still be
                // options with a command after them, or name another verb.
                let known = rest.iter().filter_map(Word::known).map(str::to_owned);
                let probe: Vec<String> = known
                    .take_while(|word| word != "--")
                    .chain(["--".to_owned(), "x".to_owned()])
                    .collect();
                let hides = rest.first().is_some_and(|verb| verb.known().is_none())
                    || rest.iter().any(|word| word.known().is_none())
                        && command.starts(&probe).is_some();
                if hides {
                    let at = rest.iter().position(|word| word.known().is_none());
                    self.fail_at(program, rest, at.unwrap_or_default());
                }
            }
        }
    }

    fn change_folder(&mut self, program: &str, rest: &[Word], scope: &Scope) -> Flow {
        // Nothing after `--` is an option, and `pushd +1` is none either.
        let is_option = |word: &&Word| {
            word.known()
                .is_some_and(|text| text.starts_with('-') && text != "-" && text != "--")
        };
        let options = rest.iter().take_while(is_option).count();
        let (options, after) = rest.split_at(options);
        let ended = usize::from(after.first().and_then(Word::known) == Some("--"));
        let operand = after.get(ended);
        // With `-n` these change only the list of folders.
        if program != "cd" && options.iter().any(|word| word.known() == Some("-n")) {
            if program == "pushd" {
                for folder in moved(&scope.places, operand.and_then(Word::known)) {
                    add_place(&mut self.visited, folder);
                }
            }
            return Flow::stay(scope);
        }
        // These go back to a folder the shell was in before.
        let named = operand.and_then(Word::known).unwrap_or_default();
        let back = named == "-"
            || match program {
                "popd" => true,
                "pushd" => operand.is_none() || named.starts_with('+'),
                _ => false,
            };
        let to = match operand {
            None => self.setting.home.clone(),
            Some(word) => word.known().map(str::to_owned),
        };
        // `CDPATH` can send a name that does not start with a dot somewhere else.
        let to = to.filter(|to| !self.names.contains_key("CDPATH") || to.starts_with(['/', '.']));
        let done = if back {
            self.visited.clone()
        } else {
            moved(&scope.places, to.as_deref())
        };
        for place in &done {
            add_place(&mut self.visited, place.clone());
        }
        Flow {
            done,
            failed: scope.places.clone(),
        }
    }

    /// Set the variables an argument of `export` or `declare` names, and say
    /// whether one was Servo's own.
    pub(super) fn declared(&mut self, word: &Word) -> bool {
        const WHY: &str = "it names a variable that is not plain";
        let text = word.lead();
        let mut adds = false;
        let (name, value) = match text.split_once('=') {
            Some((name, value)) => {
                adds = name.ends_with('+');
                (name.strip_suffix('+').unwrap_or(name), Some(value))
            }
            None if word.known().is_some() => (text, None),
            None => {
                self.fail(WHY);
                return false;
            }
        };
        if !is_name(name) {
            self.fail(WHY);
            return false;
        }
        match value {
            // Bash reads a quoted list as code.
            Some(value) if value.starts_with('(') => {
                self.fail("it declares a list from text");
                false
            }
            Some(value) => {
                let number = word.known().is_some() && is_number(&Text::Known(value.to_owned()));
                let known = word.known().is_some() && !adds;
                self.set_to(name, number, known.then_some(value))
            }
            None => name.starts_with("SERVO_"),
        }
    }
}

fn has(options: &[Given], names: &[&str]) -> bool {
    options
        .iter()
        .any(|given| names.contains(&given.name.as_str()))
}

/// Put what a wrapper fills in where `mark` stands. `many` is whether that can be
/// several words.
fn replace(word: &mut Word, mark: &str, many: bool) {
    let Some(at) = word.known().and_then(|text| text.find(mark)) else {
        return;
    };
    let lead = word.lead()[..at].to_owned();
    word.text = if many { Text::Many } else { Text::One(lead) };
}

/// The words `env -S` makes of a string, when it holds nothing that `env` would
/// expand or unquote.
fn split_string(text: &str) -> Option<Vec<String>> {
    text.chars()
        .all(|letter| letter.is_ascii_alphanumeric() || " \t-_./=:,@%+".contains(letter))
        .then(|| text.split_whitespace().map(str::to_owned).collect())
}
