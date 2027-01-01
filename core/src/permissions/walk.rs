//! Walking a line's syntax tree for everything it runs.
//!
//! What bash does with a line is only partly in its grammar: `eval` reads a word
//! as code, and so does arithmetic. The rule here is that a command is either
//! found or the line is called unreadable. A guess that turns out wrong would let
//! something run that an entry refuses.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use brush_parser::ast::{self, SourceLocation as _};
use brush_parser::{ParserOptions, SourceSpan, Token, parse_tokens, uncached_tokenize_str};
use servo_agent_plugin_sdk::{PermissionAccess, resolve_links};

use super::charset;
use super::line::{LineCommand, LineInput, Places, Reading, Redirect, Span, Text, Word};
use super::links::plain;
use super::old_bash;
use super::reader::Setting;

/// The longest word of a line that a reason quotes, in characters.
const LONGEST_SHOWN: usize = 60;

/// How many times over a line may run text as code, or one command another.
const DEEPEST: usize = 40;
/// How much work one line may ask for. Repeated wrappers and braces can make a
/// short line come to a great many words.
const MOST: usize = 100_000;
/// How deeply `case` may nest.
const MOST_CASES: usize = 8;
/// How many places are kept apart. A relative path from any other is left to the
/// sandbox.
const MOST_PLACES: usize = 8;

/// Everything that depends on where in a line something sits.
#[derive(Clone)]
pub(super) struct Scope {
    pub(super) places: Places,
    /// The text being read, which is the line or something in it that is code.
    pub(super) text: Rc<str>,
    /// Where that starts in the line, when the line has it as written.
    pub(super) base: Option<usize>,
    pub(super) depth: usize,
    /// Something around the command sends its output to a file.
    pub(super) loud: bool,
    /// A `SERVO_` variable is changed or missing for what runs here.
    pub(super) servo_env: bool,
    /// The text is given to `sh`, which may be bash or a smaller shell that has no
    /// `[[` or `((`, and to which `[[ a || b ]]` is two commands. It is read both
    /// ways.
    pub(super) sh: bool,
}

impl Scope {
    /// The same scope for commands whose output is captured.
    pub(super) fn captured(&self) -> Self {
        Self {
            loud: false,
            ..self.clone()
        }
    }

    /// Where something the parser found is in the line.
    pub(super) fn span(&self, loc: Option<&SourceSpan>) -> Option<Span> {
        let (base, loc) = (self.base?, loc?);
        let (start, end) = (loc.start.byte_offset, loc.end.byte_offset);
        self.text.get(start..end)?;
        Some((base + start, base + end))
    }

    pub(super) fn at(&self, places: Places) -> Self {
        Self {
            places,
            ..self.clone()
        }
    }
}

/// Where the shell stands after a command, by how the command ended.
pub(super) struct Flow {
    pub(super) done: Places,
    pub(super) failed: Places,
}

impl Flow {
    pub(super) fn stay(scope: &Scope) -> Self {
        Self {
            done: scope.places.clone(),
            failed: scope.places.clone(),
        }
    }

    fn either(self) -> Places {
        union(self.done, self.failed)
    }
}

/// Add a place that is not there yet. They are plain paths, so comparing their text
/// will do, and comparing long ones part by part is slow.
pub(super) fn add_place(places: &mut Places, place: Option<PathBuf>) {
    fn text(place: &Option<PathBuf>) -> Option<&OsStr> {
        place.as_deref().map(Path::as_os_str)
    }
    if places.iter().all(|other| text(other) != text(&place)) {
        places.push(place);
    }
}

fn union(mut left: Places, right: Places) -> Places {
    for place in right {
        add_place(&mut left, place);
    }
    if left.len() > MOST_PLACES {
        // The first ones are where the shell is when nothing went wrong.
        left.truncate(MOST_PLACES);
        left.push(None);
    }
    left
}

/// What a command reads from its standard input, when the line says.
pub(super) enum Stdin {
    /// Whatever the line was given, or another command's output.
    Inherited,
    Text(Word),
    /// A file or a descriptor.
    Elsewhere,
}

pub(super) struct Walker<'a> {
    pub(super) setting: &'a Setting,
    /// The whole line, which every [`Span`] is a place in.
    line: &'a str,
    pub(super) reading: Reading,
    /// The variables set so far, and whether each was only ever set to a number.
    pub(super) names: HashMap<String, bool>,
    /// The variables that nothing on the line sets to anything but a number.
    pub(super) numbers: HashSet<String>,
    /// Every folder the shell has been in, which `cd -` and `popd` go back to.
    pub(super) visited: Places,
    /// A `SERVO_` variable is changed for the rest of the line.
    pub(super) servo_env: bool,
    /// The redirections of the command being read that do more than look at a
    /// file, by their place in the reading.
    opened: Vec<usize>,
    spent: usize,
    /// How many Servo commands are starting what is read, which keep track of it.
    pub(super) tracked: usize,
    /// How many functions and traps are around what is read. They run later than they
    /// are read.
    pub(super) later: usize,
    /// One of those waits for what runs in the background, or kills it.
    ends_later: bool,
    /// The functions around what is read, by name.
    within: Vec<String>,
}

impl<'a> Walker<'a> {
    pub(super) fn read_line(line: &str, setting: &Setting) -> Reading {
        Self::read(line, setting, |walker, scope| {
            walker.text(line, scope);
        })
    }

    pub(super) fn read_command(argv: &[String], setting: &Setting) -> Reading {
        Self::read("", setting, |walker, scope| {
            let words = argv
                .iter()
                .map(|word| Word::new(Text::Known(word.clone()), None))
                .collect();
            walker.run(words, scope, &Stdin::Inherited);
        })
    }

    /// Reading takes two passes when the line sets a variable to a number: only
    /// at its end is it known that nothing sets it to something else.
    fn read(line: &str, setting: &Setting, walk: impl Fn(&mut Walker<'_>, &Scope)) -> Reading {
        let first = Walker::pass(line, setting, HashSet::new(), &walk);
        let numbers: HashSet<String> = first
            .names
            .into_iter()
            .filter_map(|(name, number)| number.then_some(name))
            .collect();
        if numbers.is_empty() {
            return first.reading;
        }
        Walker::pass(line, setting, numbers, &walk).reading
    }

    fn pass<'b>(
        line: &'b str,
        setting: &'b Setting,
        numbers: HashSet<String>,
        walk: &impl Fn(&mut Walker<'_>, &Scope),
    ) -> Walker<'b> {
        let start = vec![Some(setting.dir.clone())];
        let mut walker = Walker {
            setting,
            line,
            reading: Reading::default(),
            names: HashMap::new(),
            numbers,
            visited: start.clone(),
            servo_env: false,
            opened: Vec::new(),
            spent: 0,
            tracked: 0,
            later: 0,
            ends_later: false,
            within: Vec::new(),
        };
        walk(
            &mut walker,
            &Scope {
                places: start,
                text: Rc::from(""),
                base: Some(0),
                depth: 0,
                loud: false,
                servo_env: false,
                sh: false,
            },
        );
        walker.reading.left_running &= !walker.ends_later;
        if walker.servo_env {
            for command in &mut walker.reading.commands {
                command.servo_env = true;
            }
        }
        walker
    }

    /// Nobody can say everything the line runs. The first reason is kept, and
    /// reading goes on, since what else is found may be refused outright.
    pub(super) fn fail(&mut self, why: &str) {
        self.reading
            .unreadable
            .get_or_insert_with(|| why.to_owned());
    }

    /// The same for the word at `at` after `program`, which leaves open what runs.
    pub(super) fn fail_at(&mut self, program: &str, words: &[Word], at: usize) {
        let why = match words.get(at) {
            Some(word) if word.known().is_some() => {
                let option = self.quoted(word);
                format!("{option} is an option of `{program}` that Servo does not know")
            }
            Some(word) => {
                let word = self.quoted(word);
                format!("{word} after `{program}` is only known when it runs")
            }
            None => format!("`{program}` ends too early"),
        };
        self.fail(&why);
    }

    /// A word as the line has it, where that is short and plain enough to show.
    pub(super) fn quoted(&self, word: &Word) -> String {
        let written = word.at.and_then(|(start, end)| self.line.get(start..end));
        let shown = written.or(word.known()).filter(|text| {
            text.chars().count() <= LONGEST_SHOWN
                && !text.contains(|letter: char| letter == '`' || letter.is_control())
        });
        shown.map_or_else(|| "a word".to_owned(), |text| format!("`{text}`"))
    }

    /// Whether there is room for `amount` more work.
    pub(super) fn spend(&mut self, amount: usize) -> bool {
        self.spent = self.spent.saturating_add(amount);
        if self.spent > MOST {
            self.fail("it comes to too much");
        }
        self.spent <= MOST
    }

    /// The scope one step further in, unless that is too far.
    pub(super) fn deeper(&mut self, scope: &Scope) -> Option<Scope> {
        if scope.depth >= DEEPEST {
            self.fail("it nests too deeply");
            return None;
        }
        Some(Scope {
            depth: scope.depth + 1,
            ..scope.clone()
        })
    }

    /// Read `text` as code.
    pub(super) fn text(&mut self, text: &str, scope: &Scope) -> Flow {
        let Some(mut scope) = self.deeper(scope) else {
            return Flow::stay(scope);
        };
        scope.text = Rc::from(text);
        let (program, comments) = match parsed(text, false) {
            Ok(parsed) => parsed,
            Err(why) => {
                self.fail(why);
                return Flow::stay(&scope);
            }
        };
        if let Some(base) = scope.base {
            let comments = comments
                .into_iter()
                .map(|(at, end)| (base + at, base + end));
            self.reading.comments.extend(comments);
        }
        let from = self.reading.commands.len();
        let flow = self.program(&program, &scope);
        if scope.sh
            && let Ok((program, _)) = parsed(text, true)
        {
            let both = self.reading.commands.len();
            self.program(&program, &scope);
            let again = self.reading.commands.split_off(both);
            let found: HashSet<LineCommand> =
                self.reading.commands[from..].iter().cloned().collect();
            self.reading
                .commands
                .extend(again.into_iter().filter(|command| !found.contains(command)));
        }
        flow
    }

    fn program(&mut self, program: &ast::Program, scope: &Scope) -> Flow {
        let mut flow = Flow::stay(scope);
        let mut places = scope.places.clone();
        for list in &program.complete_commands {
            flow = self.list(list, &scope.at(places));
            places = union(flow.done.clone(), flow.failed.clone());
        }
        flow
    }

    fn list(&mut self, list: &ast::CompoundList, scope: &Scope) -> Flow {
        let mut flow = Flow::stay(scope);
        let mut places = scope.places.clone();
        for ast::CompoundListItem(item, separator) in &list.0 {
            if !self.spend(1) {
                break;
            }
            let after = self.and_or(item, &scope.at(places.clone()));
            // What runs in the background moves only its own shell.
            if matches!(separator, ast::SeparatorOperator::Sequence) {
                places = union(after.done.clone(), after.failed.clone());
                flow = after;
            } else if self.tracked == 0 {
                self.reading.left_running = true;
            }
        }
        flow
    }

    /// Something waits for what runs in the background, or kills it.
    pub(super) fn end_background(&mut self) {
        self.reading.left_running = false;
        self.ends_later |= self.later > 0;
    }

    fn and_or(&mut self, list: &ast::AndOrList, scope: &Scope) -> Flow {
        let mut flow = self.pipeline(&list.first, scope);
        for next in &list.additional {
            flow = match next {
                ast::AndOr::And(pipeline) => {
                    let after = self.pipeline(pipeline, &scope.at(flow.done));
                    Flow {
                        done: after.done,
                        failed: union(flow.failed, after.failed),
                    }
                }
                ast::AndOr::Or(pipeline) => {
                    let after = self.pipeline(pipeline, &scope.at(flow.failed));
                    Flow {
                        done: union(flow.done, after.done),
                        failed: after.failed,
                    }
                }
            };
        }
        flow
    }

    fn pipeline(&mut self, pipeline: &ast::Pipeline, scope: &Scope) -> Flow {
        let mut timed = Self::time_words(pipeline, scope);
        let mut flow = Flow::stay(scope);
        self.note_copies(pipeline);
        for command in &pipeline.seq {
            let after = self.command(command, std::mem::take(&mut timed), scope);
            // Every part of a longer pipeline has a shell of its own.
            if pipeline.seq.len() == 1 {
                flow = after;
            }
        }
        if pipeline.bang {
            std::mem::swap(&mut flow.done, &mut flow.failed);
        }
        flow
    }

    /// Note a function that is on both sides of a pipe in its own body, as in
    /// `:(){ :|:& };:`.
    fn note_copies(&mut self, pipeline: &ast::Pipeline) {
        let copies = |name: &&String| {
            let calls = pipeline.seq.iter().filter(|command| {
                matches!(command, ast::Command::Simple(simple)
                    if simple.word_or_name.as_ref().is_some_and(|word| word.value == **name))
            });
            calls.count() > 1
        };
        if let Some(name) = self.within.iter().find(copies) {
            self.reading.copies_itself = Some(name.clone());
        }
    }

    /// `time` in front of a pipeline is part of the grammar, but an entry can name
    /// it as it can any other wrapper.
    fn time_words(pipeline: &ast::Pipeline, scope: &Scope) -> Vec<Word> {
        let Some(timed) = &pipeline.timed else {
            return Vec::new();
        };
        let at = scope
            .span(timed.location().as_ref())
            .map(|(start, _)| (start, start + "time".len()));
        let mut words = vec![Word::new(Text::Known("time".to_owned()), at)];
        if timed.is_posix_output() {
            words.push(Word::new(Text::Known("-p".to_owned()), at));
        }
        words
    }

    fn command(&mut self, command: &ast::Command, timed: Vec<Word>, scope: &Scope) -> Flow {
        match command {
            ast::Command::Simple(simple) => self.simple(simple, timed, scope),
            ast::Command::Compound(compound, redirects) => {
                if !timed.is_empty() {
                    self.record(timed, scope, &Stdin::Inherited);
                }
                let mut scope = scope.clone();
                let around = std::mem::take(&mut self.opened);
                for redirect in redirects.iter().flat_map(|list| &list.0) {
                    self.redirect(redirect, &mut scope);
                }
                let opened = std::mem::replace(&mut self.opened, around);
                let from = self.reading.commands.len();
                let flow = self.compound(compound, &scope);
                if self.reading.commands.len() == from {
                    self.leave_bare(&opened);
                }
                flow
            }
            ast::Command::Function(function) => {
                self.function(function, scope);
                Flow::stay(scope)
            }
        }
    }

    fn function(&mut self, function: &ast::FunctionDefinition, scope: &Scope) {
        let name = &function.fname.value;
        if name.contains(['$', '`', '\'', '"', '\\', '*', '?', '[', '{']) {
            self.fail("a function's name is not plain");
        }
        self.reading.functions.push(name.clone());
        let ast::FunctionBody(body, redirects) = &function.body;
        let mut scope = scope.captured();
        // They are the function's, and not those of the command it stands in.
        let around = std::mem::take(&mut self.opened);
        for redirect in redirects.iter().flat_map(|list| &list.0) {
            self.redirect(redirect, &mut scope);
        }
        let opened = std::mem::replace(&mut self.opened, around);
        let from = self.reading.commands.len();
        self.later += 1;
        self.within.push(name.clone());
        self.compound(body, &scope);
        if self.reading.commands.len() == from {
            self.leave_bare(&opened);
        }
        self.within.pop();
        self.later -= 1;
    }

    fn compound(&mut self, compound: &ast::CompoundCommand, scope: &Scope) -> Flow {
        match compound {
            ast::CompoundCommand::Arithmetic(command) => {
                self.arithmetic(&command.expr.value, scope);
            }
            ast::CompoundCommand::ArithmeticForClause(clause) => {
                for expr in [&clause.initializer, &clause.condition, &clause.updater]
                    .into_iter()
                    .flatten()
                {
                    self.arithmetic(&expr.value, scope);
                }
                return self.repeated(&clause.body.list, scope);
            }
            ast::CompoundCommand::BraceGroup(group) => return self.list(&group.list, scope),
            ast::CompoundCommand::Subshell(shell) => {
                self.list(&shell.list, scope);
            }
            ast::CompoundCommand::ForClause(clause) => {
                let mut numbers = clause.values.is_some();
                for value in clause.values.iter().flatten() {
                    let words = self.words(value, scope);
                    numbers &= is_number_sequence(&value.value)
                        || words.iter().all(|word| is_number(&word.text));
                }
                let servo = self.set_loop_variable(&clause.variable_name, numbers, None);
                self.servo_env |= servo;
                return self.repeated(&clause.body.list, scope);
            }
            ast::CompoundCommand::CaseClause(clause) => {
                self.words(&clause.value, scope);
                let mut flow = Flow::stay(scope);
                for case in &clause.cases {
                    for pattern in &case.patterns {
                        self.words(pattern, scope);
                    }
                    if let Some(list) = &case.cmd {
                        // `;&` goes on into the next case.
                        let start = union(scope.places.clone(), flow.done.clone());
                        let after = self.list(list, &scope.at(start));
                        flow = merged(flow, after);
                    }
                }
                return flow;
            }
            ast::CompoundCommand::IfClause(clause) => return self.if_clause(clause, scope),
            ast::CompoundCommand::WhileClause(ast::WhileOrUntilClauseCommand(test, body, _))
            | ast::CompoundCommand::UntilClause(ast::WhileOrUntilClauseCommand(test, body, _)) => {
                let started = self.list(test, scope).either();
                return self.repeated(&body.list, &scope.at(union(scope.places.clone(), started)));
            }
            ast::CompoundCommand::Coprocess(coprocess) => {
                let name = coprocess
                    .name
                    .as_ref()
                    .map_or("COPROC", |name| name.value.as_str());
                self.set(name, false);
                self.command(&coprocess.body, Vec::new(), scope);
            }
            ast::CompoundCommand::ExtendedTest(test) => self.extended_test(&test.expr, scope),
        }
        Flow::stay(scope)
    }

    fn if_clause(&mut self, clause: &ast::IfClauseCommand, scope: &Scope) -> Flow {
        let tested = self.list(&clause.condition, scope);
        let mut flow = self.list(&clause.then, &scope.at(tested.done));
        let mut otherwise = tested.failed;
        for part in clause.elses.iter().flatten() {
            let start = match &part.condition {
                Some(condition) => {
                    let tested = self.list(condition, &scope.at(otherwise.clone()));
                    otherwise = tested.failed;
                    tested.done
                }
                None => std::mem::take(&mut otherwise),
            };
            let after = self.list(&part.body, &scope.at(start));
            flow = merged(flow, after);
        }
        Flow {
            done: union(flow.done, otherwise.clone()),
            failed: union(flow.failed, otherwise),
        }
    }

    /// A loop's body starts where its last round ended, so one that moves is read
    /// again from there.
    fn repeated(&mut self, body: &ast::CompoundList, scope: &Scope) -> Flow {
        let found = self.reading.commands.len();
        let redirected = self.reading.redirects.len();
        let after = self.list(body, scope).either();
        let every = union(scope.places.clone(), after);
        if every == scope.places {
            return Flow::stay(scope);
        }
        self.reading.commands.truncate(found);
        self.reading.redirects.truncate(redirected);
        self.opened.retain(|at| *at < redirected);
        let scope = scope.at(every);
        let after = self.list(body, &scope).either();
        Flow::stay(&scope.at(union(scope.places.clone(), after)))
    }

    fn extended_test(&mut self, expr: &ast::ExtendedTestExpr, scope: &Scope) {
        match expr {
            ast::ExtendedTestExpr::And(left, right) | ast::ExtendedTestExpr::Or(left, right) => {
                self.extended_test(left, scope);
                self.extended_test(right, scope);
            }
            ast::ExtendedTestExpr::Not(inner) | ast::ExtendedTestExpr::Parenthesized(inner) => {
                self.extended_test(inner, scope);
            }
            ast::ExtendedTestExpr::UnaryTest(predicate, word) => {
                let words = self.words(word, scope);
                if matches!(
                    predicate,
                    ast::UnaryPredicate::ShellVariableIsSetAndAssigned
                        | ast::UnaryPredicate::ShellVariableIsSetAndNameRef
                ) {
                    self.expect_names(&words);
                }
            }
            ast::ExtendedTestExpr::BinaryTest(predicate, left, right) => {
                let compares_numbers = matches!(
                    predicate,
                    ast::BinaryPredicate::ArithmeticEqualTo
                        | ast::BinaryPredicate::ArithmeticNotEqualTo
                        | ast::BinaryPredicate::ArithmeticLessThan
                        | ast::BinaryPredicate::ArithmeticLessThanOrEqualTo
                        | ast::BinaryPredicate::ArithmeticGreaterThan
                        | ast::BinaryPredicate::ArithmeticGreaterThanOrEqualTo
                );
                for side in [left, right] {
                    let words = self.words(side, scope);
                    if compares_numbers {
                        self.evaluated(&words, scope);
                    }
                }
            }
        }
    }

    /// Note that no command stands for these redirections.
    fn leave_bare(&mut self, opened: &[usize]) {
        for at in opened {
            self.reading.redirects[*at].bare = true;
        }
    }

    fn simple(&mut self, command: &ast::SimpleCommand, timed: Vec<Word>, scope: &Scope) -> Flow {
        let around = std::mem::take(&mut self.opened);
        let mut scope = scope.clone();
        let mut stdin = Stdin::Inherited;
        let alone = command.word_or_name.is_none();
        for item in command.prefix.iter().flat_map(|prefix| &prefix.0) {
            match item {
                ast::CommandPrefixOrSuffixItem::AssignmentWord(assignment, _) => {
                    if self.assignment(assignment, &scope) {
                        if alone {
                            self.servo_env = true;
                        } else {
                            scope.servo_env = true;
                        }
                    }
                }
                ast::CommandPrefixOrSuffixItem::IoRedirect(redirect) => {
                    if let Some(input) = self.redirect(redirect, &mut scope) {
                        stdin = input;
                    }
                }
                _ => {}
            }
        }
        let mut words = timed;
        let mut previous = "";
        if let Some(name) = &command.word_or_name {
            if hides_assignment(&name.value) {
                self.fail("it may set a variable where a command seems to be");
            }
            words.extend(self.words(name, &scope));
            previous = &name.value;
        }
        for item in command.suffix.iter().flat_map(|suffix| &suffix.0) {
            match item {
                ast::CommandPrefixOrSuffixItem::Word(word) => {
                    words.extend(self.words(word, &scope));
                    previous = &word.value;
                }
                ast::CommandPrefixOrSuffixItem::AssignmentWord(assignment, word) => {
                    let declares = words
                        .first()
                        .and_then(Word::known)
                        .is_some_and(is_declaration);
                    words.extend(self.assignment_argument(assignment, word, declares, &scope));
                    previous = &word.value;
                }
                ast::CommandPrefixOrSuffixItem::ProcessSubstitution(_, shell) => {
                    self.process(shell, &scope);
                    // The parser leaves out the `<` in front.
                    let (start, end) = (shell.loc.start.byte_offset - 1, shell.loc.end.byte_offset);
                    let apart = |beside: Option<char>| {
                        beside.is_none_or(|beside| " \t\n;&|<>()".contains(beside))
                    };
                    let before = scope.text.get(..start).and_then(|text| text.chars().last());
                    let after = scope.text.get(end..).and_then(|text| text.chars().next());
                    // In `--file=<(a)` it is only part of a word.
                    match words.last_mut() {
                        _ if !apart(after) => self.fail("a process is substituted inside a word"),
                        Some(word) if !apart(before) && !previous.is_empty() => {
                            word.text = Text::One(word.lead().to_owned());
                        }
                        _ if !apart(before) => self.fail("a process is substituted inside a word"),
                        _ => {
                            let at = scope.base.map(|base| (base + start, base + end));
                            words.push(Word::new(Text::One("/dev/fd/".to_owned()), at));
                        }
                    }
                    previous = "";
                }
                ast::CommandPrefixOrSuffixItem::IoRedirect(redirect) => {
                    // `{name}>file` puts the descriptor in a variable, and is no
                    // argument, except to a bash too old to know it.
                    if names_descriptor(previous) {
                        self.fail("it names a descriptor with a variable");
                    }
                    if let Some(input) = self.redirect(redirect, &mut scope) {
                        stdin = input;
                    }
                    previous = "";
                }
            }
        }
        let opened = std::mem::replace(&mut self.opened, around);
        if words.is_empty() {
            self.leave_bare(&opened);
            return Flow::stay(&scope);
        }
        self.run(words, &scope, &stdin)
    }

    /// Set what an assignment sets, and say whether it was one of Servo's own.
    fn assignment(&mut self, assignment: &ast::Assignment, scope: &Scope) -> bool {
        let mut known = None;
        let number = match &assignment.value {
            ast::AssignmentValue::Scalar(_) => {
                let value = self.assigned_value(assignment, scope);
                let number = is_number(&value);
                if let Text::Known(value) = value
                    && !assignment.append
                {
                    known = Some(value);
                }
                number
            }
            ast::AssignmentValue::Array(elements) => {
                for (key, value) in elements {
                    if let Some(key) = key {
                        self.arithmetic(&key.value, scope);
                    }
                    self.words(value, scope);
                }
                false
            }
        };
        if let ast::AssignmentName::ArrayElementName(_, index) = &assignment.name {
            self.arithmetic(index, scope);
        }
        self.set_to(assignment.name.base_name(), number, known.as_deref())
    }

    /// An argument that looks like an assignment, as `declare` takes. What the
    /// command makes of it is decided with the rest of its words.
    fn assignment_argument(
        &mut self,
        assignment: &ast::Assignment,
        word: &ast::Word,
        declares: bool,
        scope: &Scope,
    ) -> Vec<Word> {
        let lead = match (&assignment.name, assignment.append) {
            (ast::AssignmentName::VariableName(name), false) => format!("{name}="),
            (ast::AssignmentName::VariableName(name), true) => format!("{name}+="),
            (ast::AssignmentName::ArrayElementName(name, _), _) => format!("{name}["),
        };
        let at = scope.span(assignment.location().as_ref());
        match &assignment.value {
            ast::AssignmentValue::Scalar(value) if !declares && !value.value.starts_with('~') => {
                self.words(word, scope)
            }
            // Bash does not split what `declare` and its like are given.
            ast::AssignmentValue::Scalar(value) => {
                let tilde = value.value.starts_with('~');
                let text = match self.assigned_value(assignment, scope) {
                    Text::Known(value) if !tilde => Text::Known(format!("{lead}{value}")),
                    _ => Text::One(lead),
                };
                vec![Word::new(text, at)]
            }
            ast::AssignmentValue::Array(elements) => {
                for (key, value) in elements {
                    if let Some(key) = key {
                        self.arithmetic(&key.value, scope);
                    }
                    self.words(value, scope);
                }
                vec![Word::new(Text::One(lead), at)]
            }
        }
    }

    /// Take in a redirection. Says what the standard input becomes, when it is
    /// that one.
    fn redirect(&mut self, redirect: &ast::IoRedirect, scope: &mut Scope) -> Option<Stdin> {
        match redirect {
            ast::IoRedirect::File(number, kind, target) => {
                self.file_redirect(*number, kind, target, scope)
            }
            ast::IoRedirect::OutputAndError(target, _) => {
                let words = self.words(target, scope);
                self.sent(words, PermissionAccess::Write, scope);
                None
            }
            ast::IoRedirect::HereString(number, word) => {
                let text = self.unsplit(word, scope);
                (number.unwrap_or(0) == 0).then(|| Stdin::Text(Word::new(text, None)))
            }
            ast::IoRedirect::HereDocument(number, document) => {
                if !is_plain_tag(&document.here_end.value) {
                    self.fail("a here-document's end is not plain");
                }
                let text = if document.requires_expansion {
                    self.here_document(document, scope)
                } else {
                    Text::Known(document.doc.value.clone())
                };
                (number.unwrap_or(0) == 0).then(|| Stdin::Text(Word::new(text, None)))
            }
        }
    }

    fn file_redirect(
        &mut self,
        number: Option<ast::IoFd>,
        kind: &ast::IoFileRedirectKind,
        target: &ast::IoFileRedirectTarget,
        scope: &mut Scope,
    ) -> Option<Stdin> {
        let input = matches!(
            kind,
            ast::IoFileRedirectKind::Read
                | ast::IoFileRedirectKind::ReadAndWrite
                | ast::IoFileRedirectKind::DuplicateInput
        );
        match target {
            ast::IoFileRedirectTarget::Fd(_) => {}
            ast::IoFileRedirectTarget::ProcessSubstitution(_, shell) => self.process(shell, scope),
            ast::IoFileRedirectTarget::Filename(word) => {
                let words = self.words(word, scope);
                if input {
                    self.sent(words.clone(), PermissionAccess::Read, scope);
                }
                if !matches!(kind, ast::IoFileRedirectKind::Read) {
                    self.sent(words, PermissionAccess::Write, scope);
                }
            }
            // `>&word` is a file unless the word is a descriptor.
            ast::IoFileRedirectTarget::Duplicate(word) => {
                let words = self.words(word, scope);
                let descriptor = |word: &Word| {
                    word.known().is_some_and(|text| {
                        text.trim_end_matches('-')
                            .chars()
                            .all(|digit| digit.is_ascii_digit())
                    })
                };
                if !words.iter().all(descriptor) {
                    let access = if input {
                        PermissionAccess::Read
                    } else {
                        PermissionAccess::Write
                    };
                    self.sent(words, access, scope);
                }
            }
        }
        (input && number.unwrap_or(0) == 0).then_some(Stdin::Elsewhere)
    }

    /// Read what a process substitution runs.
    fn process(&mut self, shell: &ast::SubshellCommand, scope: &Scope) {
        let written = scope
            .text
            .get(shell.loc.start.byte_offset..shell.loc.end.byte_offset)
            .unwrap_or(&scope.text);
        if !old_bash::agrees_on_process(written) {
            self.fail("bash 3.2 makes several substitutions of one with braces in it");
        }
        self.list(&shell.list, &scope.captured());
    }

    /// Note the files a redirection opens.
    fn sent(&mut self, words: Vec<Word>, access: PermissionAccess, scope: &mut Scope) {
        for target in words {
            // Bash makes a network connection of these names.
            let connects = |path: &str, whole: bool| {
                ["/dev/tcp/", "/dev/udp/"]
                    .iter()
                    .any(|name| path.starts_with(name) || !whole && name.starts_with(path))
            };
            let harmless = match (access, target.known()) {
                (PermissionAccess::Read, Some(path)) => !connects(path, true),
                (_, Some(path)) => path == "/dev/null",
                (PermissionAccess::Read, None) => !connects(target.lead(), false),
                _ => false,
            };
            scope.loud |= !harmless;
            if !harmless {
                self.opened.push(self.reading.redirects.len());
            }
            self.reading.redirects.push(Redirect {
                target,
                access,
                places: scope.places.clone(),
                bare: false,
            });
        }
    }

    pub(super) fn record(&mut self, words: Vec<Word>, scope: &Scope, stdin: &Stdin) {
        let input = match stdin {
            Stdin::Inherited | Stdin::Elsewhere => LineInput::Unwritten,
            Stdin::Text(word) => word.known().map_or(LineInput::Unknown, |text| {
                LineInput::Written(text.to_owned())
            }),
        };
        self.reading.commands.push(LineCommand {
            words,
            places: scope.places.clone(),
            quiet: !scope.loud,
            servo_env: scope.servo_env,
            input,
        });
    }

    /// Note that a variable is set, and say whether it was one of Servo's own.
    pub(super) fn set(&mut self, name: &str, number: bool) -> bool {
        self.set_to(name, number, None)
    }

    /// The same for a variable that is certainly set to `value`, if that is known.
    pub(super) fn set_to(&mut self, name: &str, number: bool, value: Option<&str>) -> bool {
        self.reading.assigns = true;
        self.set_loop_variable(name, number, value)
    }

    /// The variable of a loop is set without an assignment. It only counts as one
    /// when its name is one a program might look at, which are all in capitals.
    fn set_loop_variable(&mut self, name: &str, number: bool, value: Option<&str>) -> bool {
        if !is_name(name) {
            self.fail("a variable's name is not plain");
        }
        if runs_its_value(name) {
            self.fail("it sets a variable that bash runs as code");
        }
        if charset::changes(name, value) {
            self.fail("it can change the character set that bash reads by");
        }
        if !number && is_evaluated(name) {
            self.fail("it sets a variable that bash evaluates");
        }
        self.reading.assigns |= !name.contains(|letter: char| letter.is_ascii_lowercase());
        let number = number && !is_set_by_bash(name);
        self.names
            .entry(name.to_owned())
            .and_modify(|numbers| *numbers &= number)
            .or_insert(number);
        name.starts_with("SERVO_")
    }
}

/// Where `cd to` leads from each place.
pub(super) fn moved(places: &Places, to: Option<&str>) -> Places {
    let Some(to) = to else {
        return vec![None];
    };
    let mut moved: Places = Vec::new();
    for place in places {
        let place = match place {
            // The shell goes up from a link by its name.
            Some(place) => Some(plain(&place.join(to))),
            None => to.starts_with('/').then(|| PathBuf::from(to)),
        };
        add_place(&mut moved, place);
    }
    // With `-P` or `set -P`, and for what calls `chdir` itself, `..` goes up from
    // where a link leads. Both folders are tried, after those found by name.
    if Path::new(to)
        .components()
        .any(|part| part == Component::ParentDir)
    {
        for place in places.iter().flatten() {
            let joined = place.join(to);
            let real = resolve_links(&joined);
            if real != resolve_links(&plain(&joined)) {
                add_place(&mut moved, Some(real));
            }
        }
    }
    moved
}

/// Parse `text`, as a shell without bash's additions would when `plain`, and say where
/// its comments are.
fn parsed(text: &str, plain: bool) -> Result<(ast::Program, Vec<Span>), &'static str> {
    const WHY: &str = "it is not valid bash";
    let options = parser_options(plain);
    let tokens = uncached_tokenize_str(text, &options.tokenizer_options()).map_err(|_| WHY)?;
    if nested_cases(&tokens) > MOST_CASES {
        return Err("it nests too deeply");
    }
    if hides_here_document(&tokens) {
        return Err("it has a here-document where arithmetic seems to be");
    }
    let program = parse_tokens(&tokens, &options).map_err(|_| WHY)?;
    Ok((program, comments(text, &tokens)))
}

/// Where the comments of `text` are: a `#` that no token holds, to the end of its line.
fn comments(text: &str, tokens: &[Token]) -> Vec<Span> {
    let mut comments = Vec::new();
    let mut from = 0;
    let ends = tokens
        .iter()
        .map(|token| {
            let at = token.location();
            let end = at.end.byte_offset;
            // The end of a line is one token with the comment before it.
            let start = match token.to_str() {
                "\n" => end.saturating_sub(1),
                _ => at.start.byte_offset,
            };
            (start, end)
        })
        .chain([(text.len(), text.len())]);
    for (start, end) in ends {
        let mut at = from;
        while let Some(found) = text
            .get(at..start)
            .and_then(|between| between.find('#'))
            .map(|found| at + found)
        {
            at = text[found..]
                .find('\n')
                .map_or(text.len(), |end| found + end);
            comments.push((found, at));
        }
        from = from.max(end);
    }
    comments
}

/// Whether a `<<` was taken for a shift in something that turns out not to be
/// arithmetic, as in `((a <<END`. What follows was then read as commands.
///
/// One in a substitution there counts too. Bash writes what it took for arithmetic out again
/// before it reads it as commands, which loses the quotes of a tag.
fn hides_here_document(tokens: &[Token]) -> bool {
    let operator = |at: usize| match tokens.get(at) {
        Some(Token::Operator(text, loc)) => Some((text.as_str(), loc)),
        _ => None,
    };
    let touches = |at: usize, text: &str| {
        matches!(
            (operator(at), operator(at + 1)),
            (Some((left, one)), Some((right, other)))
                if left == text
                    && right == text
                    && one.end.byte_offset == other.start.byte_offset
        )
    };
    let mut at = 0;
    while at < tokens.len() {
        if !touches(at, "(") {
            at += 1;
            continue;
        }
        let mut open = 0_usize;
        let mut shifts = false;
        while let Some(token) = tokens.get(at) {
            match token {
                Token::Word(text, _) => shifts |= text.contains("<<"),
                Token::Operator(text, _) => match text.as_str() {
                    "(" => open += 1,
                    ")" if open == 2 && touches(at, ")") => {
                        // The two that end arithmetic.
                        shifts = false;
                        open = 1;
                    }
                    ")" => open = open.saturating_sub(1),
                    "<<" | "<<-" => shifts = true,
                    _ => {}
                },
            }
            at += 1;
            if open == 0 {
                break;
            }
        }
        if shifts {
            return true;
        }
    }
    false
}

/// How deeply `case` nests. The parser tries the last branch of each one twice,
/// so a few dozen of them would keep it busy for good.
fn nested_cases(tokens: &[Token]) -> usize {
    let mut deepest = 0;
    let mut depth = 0_usize;
    let mut before: Option<&Token> = None;
    for token in tokens {
        if let Token::Word(word, _) = token {
            // As an argument, `esac` ends nothing.
            let ends = match before {
                Some(Token::Operator(operator, _)) => !operator.starts_with(['<', '>']),
                Some(Token::Word(word, _)) => word == "in",
                None => false,
            };
            match word.as_str() {
                "case" => depth += 1,
                "esac" if ends => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        deepest = deepest.max(depth);
        before = Some(token);
    }
    deepest
}

/// Bash reads a line with extended patterns off, so `!(rm x)` is a command.
pub(super) fn parser_options(plain: bool) -> ParserOptions {
    ParserOptions {
        enable_extended_globbing: false,
        sh_mode: plain,
        ..ParserOptions::default()
    }
}

fn merged(left: Flow, right: Flow) -> Flow {
    Flow {
        done: union(left.done, right.done),
        failed: union(left.failed, right.failed),
    }
}

pub(super) fn is_number(text: &Text) -> bool {
    match text {
        Text::Number => true,
        Text::Known(text) => {
            let digits = text.strip_prefix('-').unwrap_or(text);
            !digits.is_empty() && digits.bytes().all(|digit| digit.is_ascii_digit())
        }
        _ => false,
    }
}

/// Whether `raw` is a sequence such as `{1..5}`. A bash that does not know it
/// leaves it as it is, which is no arithmetic either.
fn is_number_sequence(raw: &str) -> bool {
    raw.strip_prefix('{')
        .and_then(|rest| rest.strip_suffix('}'))
        .is_some_and(|rest| {
            rest.contains("..")
                && rest
                    .split("..")
                    .all(|bound| is_number(&Text::Known(bound.to_owned())))
        })
}

/// Whether bash gives this variable a value of its own as it goes, whatever the
/// line gave it.
fn is_set_by_bash(name: &str) -> bool {
    name == "_"
        || name.starts_with("BASH")
        || matches!(
            name,
            "COPROC"
                | "DIRSTACK"
                | "FUNCNAME"
                | "GROUPS"
                | "HOSTNAME"
                | "MAPFILE"
                | "OLDPWD"
                | "OPTARG"
                | "PIPESTATUS"
                | "PWD"
                | "REPLY"
        )
}

/// Whether `name` is one bash can give a variable, without a subscript.
pub(super) fn is_name(name: &str) -> bool {
    !name.starts_with(|first: char| first.is_ascii_digit())
        && !name.is_empty()
        && name
            .bytes()
            .all(|letter| letter == b'_' || letter.is_ascii_alphanumeric())
}

/// Whether a command takes assignments for arguments.
fn is_declaration(name: &str) -> bool {
    matches!(
        name,
        "declare" | "typeset" | "local" | "export" | "readonly"
    )
}

/// Whether bash runs what this variable holds, or lets it change how a line is
/// read.
fn runs_its_value(name: &str) -> bool {
    name.starts_with("BASH_FUNC_")
        || matches!(
            name,
            "BASH_ENV"
                | "ENV"
                | "PS4"
                | "PROMPT_COMMAND"
                | "SHELLOPTS"
                | "BASHOPTS"
                | "POSIXLY_CORRECT"
                | "BASH_ALIASES"
                | "BASH_CMDS"
                | "BASH_COMPAT"
        )
}

/// Whether bash works out what it is given for this variable, as it does
/// arithmetic, which can run a command in it.
fn is_evaluated(name: &str) -> bool {
    matches!(
        name,
        "BASHPID"
            | "BASH_MONOSECONDS"
            | "EPOCHREALTIME"
            | "EPOCHSECONDS"
            | "HISTCMD"
            | "LINENO"
            | "OPTIND"
            | "RANDOM"
            | "SECONDS"
            | "SRANDOM"
    )
}

/// Whether a command's name could be an assignment to bash, with the command after
/// it. Whether a letter outside ASCII may be in a variable's name depends on the
/// system, and a subscript goes on past spaces: `a[1 + 1]=2 b` runs `b`.
fn hides_assignment(raw: &str) -> bool {
    raw.split_once('=')
        .is_some_and(|(name, _)| !name.is_ascii())
        || raw.split_once('[').is_some_and(|(name, _)| is_name(name))
}

/// Whether `raw` before a redirection is `{name}` or `{name[subscript]}`.
fn names_descriptor(raw: &str) -> bool {
    raw.strip_prefix('{')
        .and_then(|rest| rest.strip_suffix('}'))
        .is_some_and(|rest| is_name(rest.split('[').next().unwrap_or(rest)))
}

/// Whether every shell agrees on which line ends the here-document.
fn is_plain_tag(raw: &str) -> bool {
    let bare = [('\'', '\''), ('"', '"')]
        .into_iter()
        .find_map(|(open, close)| raw.strip_prefix(open)?.strip_suffix(close))
        .or_else(|| raw.strip_prefix('\\'))
        .unwrap_or(raw);
    !bare.is_empty()
        && bare
            .bytes()
            .all(|letter| letter.is_ascii_alphanumeric() || b"_-.+!%@:,".contains(&letter))
}
