//! The keys of the surface and the actions they run.
//!
//! Every key the surface answers is a row in [`DEFS`]: the action it runs, the
//! place on screen that takes it, and the keys that run it by default. The match
//! arms that used to say this are one lookup now, so a person's overrides
//! (`keybinds.json`, read by [`crate::keymap_file`]) and the hints the status row
//! draws are read from the same table the keys are.
//!
//! A key is resolved against the thing that has the keyboard, never against the
//! whole table: the completion list, a picker, and an approval box each take their
//! own keys, and the field and the transcript share one set. A key may run one
//! action in a set, which is what a conflict is.

use std::collections::HashMap;
use std::fmt;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// The cap the surface draws for the Alt key: a Mac keyboard calls it Option, and a
/// hint that names a key the reader cannot find on theirs teaches nothing.
pub(crate) const ALT: &str = if cfg!(target_os = "macos") {
    "Option"
} else {
    "Alt"
};

/// The modifiers a binding can carry. A keypress can hold more (Super, Hyper, Meta
/// on a terminal that reports them), and those stay part of the key it is: no
/// binding names them, so such a key falls back to a weaker form or to nothing and
/// is never mistaken for the plain key.
const MODIFIERS: KeyModifiers = KeyModifiers::CONTROL
    .union(KeyModifiers::ALT)
    .union(KeyModifiers::SHIFT);

/// What on screen takes a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Context {
    /// The line being written.
    Prompt,
    /// The conversation above it, scrolled while the line is still being written.
    Transcript,
    /// The list of commands the field opens.
    Completion,
    /// A box a command offers rows in, and the question asked before a session.
    Picker,
    /// The request to run a refused command again.
    Approval,
    /// The answer floated over the transcript, which a command asked a question
    /// of the model to put there.
    Aside,
    /// The model's question to the owner, waiting for a typed answer.
    Question,
    /// The pop-up asking whether to stop background jobs when escape is pressed
    /// on an idle session that still has them running.
    ForceStop,
}

impl Context {
    /// The name `keybinds.json` calls it by.
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Prompt => "prompt",
            Self::Transcript => "transcript",
            Self::Completion => "completion",
            Self::Picker => "picker",
            Self::Approval => "approval",
            Self::Aside => "aside",
            Self::Question => "question",
            Self::ForceStop => "force_stop",
        }
    }

    pub(crate) fn from_id(id: &str) -> Option<Self> {
        [
            Self::Prompt,
            Self::Transcript,
            Self::Completion,
            Self::Picker,
            Self::Approval,
            Self::Aside,
            Self::Question,
            Self::ForceStop,
        ]
        .into_iter()
        .find(|context| context.id() == id)
    }

    /// The set of contexts that hand a key to one action between them, named by
    /// the first of them: the transcript is scrolled from the field, so a key
    /// cannot be both.
    pub(crate) fn set(self) -> Self {
        match self {
            Self::Transcript => Self::Prompt,
            other => other,
        }
    }

    /// Whether two contexts share a set.
    pub(crate) fn competes_with(self, other: Self) -> bool {
        self.set() == other.set()
    }

    /// Whether a plain character can be bound here. Everywhere the person types or
    /// answers a line, a letter is text: only a box with nothing to type into can
    /// give one a meaning.
    pub(crate) fn binds_characters(self) -> bool {
        matches!(self, Self::Picker | Self::Aside | Self::ForceStop)
    }
}

/// One thing a key can do.
///
/// Declared once with its context, its name in `keybinds.json`, its default keys,
/// and whether a person may move it: an action cannot exist without a row, and a
/// row cannot name an action that is not here.
macro_rules! actions {
    ($($variant:ident, $context:ident, $id:literal, $label:literal, [$($key:literal),*], $fixed:literal;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub(crate) enum KeyAction {
            $($variant),*
        }

        /// Every action, in the order the status row teaches them.
        pub(crate) const DEFS: &[Def] = &[
            $(Def {
                action: KeyAction::$variant,
                context: Context::$context,
                id: $id,
                label: $label,
                keys: &[$($key),*],
                fixed: $fixed,
            }),*
        ];
    };
}

/// An action's row: where it works, what it is called, and the keys it starts on.
#[derive(Debug)]
pub(crate) struct Def {
    pub(crate) action: KeyAction,
    pub(crate) context: Context,
    pub(crate) id: &'static str,
    /// What the action does, in the words `/keybinds` lists it by.
    pub(crate) label: &'static str,
    pub(crate) keys: &'static [&'static str],
    /// Whether the keys can be changed. What interrupts a turn, cancels, or denies
    /// stays where the person expects it, whatever a file says.
    pub(crate) fixed: bool,
}

actions! {
    Newline, Prompt, "newline", "New line", ["shift+enter"], false;
    SubmitAlternate, Prompt, "submit_alternate", "Alternate submit", ["ctrl+enter", "alt+enter"], false;
    Submit, Prompt, "submit", "Submit", ["enter"], false;
    CursorUp, Prompt, "cursor_up", "Cursor up", ["up"], false;
    CursorDown, Prompt, "cursor_down", "Cursor down", ["down"], false;
    CursorLeft, Prompt, "cursor_left", "Cursor left", ["left"], false;
    CursorRight, Prompt, "cursor_right", "Cursor right", ["right"], false;
    LineStart, Prompt, "line_start", "Start of line", ["home", "ctrl+a"], false;
    LineEnd, Prompt, "line_end", "End of line", ["end"], false;
    DeleteBackward, Prompt, "delete_backward", "Delete backward", ["backspace"], false;
    DeleteForward, Prompt, "delete_forward", "Delete forward", ["delete"], false;
    DeleteWord, Prompt, "delete_word", "Delete word", ["ctrl+w"], false;
    Edit, Prompt, "edit", "Edit in editor", ["ctrl+e"], false;
    Interrupt, Prompt, "interrupt", "Interrupt", ["ctrl+c"], true;
    Cancel, Prompt, "cancel", "Cancel", ["esc"], true;
    ToggleOutput, Transcript, "toggle_output", "Expand output", ["ctrl+o"], false;
    ScrollHalfPageUp, Transcript, "scroll_half_page_up", "Scroll half page up", ["shift+up", "ctrl+u"], false;
    ScrollHalfPageDown, Transcript, "scroll_half_page_down", "Scroll half page down", ["shift+down", "ctrl+d"], false;
    ScrollLineUp, Transcript, "scroll_line_up", "Scroll line up", ["ctrl+shift+up"], false;
    ScrollLineDown, Transcript, "scroll_line_down", "Scroll line down", ["ctrl+shift+down"], false;
    PageUp, Transcript, "page_up", "Page up", ["pageup", "ctrl+b"], false;
    PageDown, Transcript, "page_down", "Page down", ["pagedown", "ctrl+f"], false;
    Top, Transcript, "top", "Jump to top", ["ctrl+home"], false;
    Follow, Transcript, "follow", "Follow newest", ["ctrl+end"], false;
    CompletionPrevious, Completion, "previous", "Previous command", ["up"], false;
    CompletionNext, Completion, "next", "Next command", ["down"], false;
    Complete, Completion, "complete", "Complete command", ["tab", "enter"], false;
    CompletionClose, Completion, "close", "Close list", ["esc"], true;
    PickerPrevious, Picker, "previous", "Previous row", ["up", "k"], false;
    PickerNext, Picker, "next", "Next row", ["down", "j"], false;
    PickerChoose, Picker, "choose", "Choose row", ["enter", "space"], true;
    PickerCancel, Picker, "cancel", "Cancel", ["esc", "ctrl+c"], true;
    ApprovalPrevious, Approval, "previous", "Previous choice", ["up"], false;
    ApprovalNext, Approval, "next", "Next choice", ["down"], false;
    ApprovalPageUp, Approval, "page_up", "Page up", ["pageup"], false;
    ApprovalPageDown, Approval, "page_down", "Page down", ["pagedown"], false;
    ApprovalChoose, Approval, "choose", "Choose", ["enter"], true;
    ApprovalDeny, Approval, "deny", "Deny", ["esc"], true;
    AsideCancel, Aside, "cancel", "Close", ["esc", "ctrl+c"], true;
    AsideClose, Aside, "close", "Alternate close", ["enter", "space"], false;
    AsideScrollUp, Aside, "scroll_up", "Scroll up", ["up", "k"], false;
    AsideScrollDown, Aside, "scroll_down", "Scroll down", ["down", "j"], false;
    AsidePageUp, Aside, "page_up", "Page up", ["pageup"], false;
    AsidePageDown, Aside, "page_down", "Page down", ["pagedown"], false;
    AsideTop, Aside, "top", "Jump to top", ["home"], false;
    AsideBottom, Aside, "bottom", "Jump to bottom", ["end"], false;
    QuestionSubmit, Question, "submit", "Submit answer", ["enter"], true;
    QuestionNewline, Question, "newline", "New line", ["shift+enter"], true;
    QuestionDecline, Question, "decline", "Decline question", ["esc"], true;
    ForceStopConfirm, ForceStop, "confirm", "Force-stop jobs", ["enter"], true;
    ForceStopCancel, ForceStop, "cancel", "Cancel", ["esc", "ctrl+c"], true;
}

impl KeyAction {
    pub(crate) fn def(self) -> &'static Def {
        // `DEFS` is built from the variants in their order, so the discriminant is
        // the row.
        &DEFS[self as usize]
    }

    pub(crate) fn context(self) -> Context {
        self.def().context
    }

    /// The action `keybinds.json` calls `context.id`.
    pub(crate) fn named(context: Context, id: &str) -> Option<Self> {
        DEFS.iter()
            .find(|def| def.context == context && def.id == id)
            .map(|def| def.action)
    }
}

impl fmt::Display for KeyAction {
    /// `context.action`, which is how a warning names one.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let def = self.def();
        write!(f, "{}.{}", def.context.id(), def.id)
    }
}

/// A key and the modifiers held with it, as a binding names it.
///
/// Two things are settled here so the rest never asks. The case of a character is
/// the character itself, so a letter with Ctrl or Alt is the lowercase letter and
/// Shift is not a modifier of a character at all; a terminal that cannot tell
/// `Ctrl+Shift+A` from `Ctrl+A` is then not a terminal a binding can disagree with.
/// And `Shift+Tab` is one key however the terminal spells it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Key {
    code: KeyCode,
    modifiers: KeyModifiers,
}

impl Key {
    /// The key a keypress is.
    pub(crate) fn of(event: &KeyEvent) -> Self {
        let mut modifiers = event.modifiers;
        let code = match event.code {
            KeyCode::BackTab => {
                modifiers |= KeyModifiers::SHIFT;
                KeyCode::Tab
            }
            KeyCode::Char(ch) => {
                modifiers.remove(KeyModifiers::SHIFT);
                match modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) {
                    true => KeyCode::Char(ch.to_lowercase().next().unwrap_or(ch)),
                    false => KeyCode::Char(ch),
                }
            }
            other => other,
        };
        Self { code, modifiers }
    }

    /// The key a binding writes: modifiers and a key joined with `+`, in any order
    /// and any case, such as `ctrl+shift+up`. `plus` and `space` name the keys that
    /// cannot be written as themselves.
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim().to_lowercase();
        if text.is_empty() {
            return Err("a key cannot be empty".to_owned());
        }
        let mut parts: Vec<&str> = text.split('+').collect();
        let name = parts.pop().unwrap_or_default();
        let mut modifiers = KeyModifiers::NONE;
        for part in parts {
            let flag = match part {
                "ctrl" | "control" => KeyModifiers::CONTROL,
                "alt" | "option" => KeyModifiers::ALT,
                "shift" => KeyModifiers::SHIFT,
                "" => return Err(format!("`{text}` has an empty part; write `plus` for +")),
                other => {
                    return Err(format!(
                        "`{other}` is not a modifier; use ctrl, alt, or shift"
                    ));
                }
            };
            if modifiers.contains(flag) {
                return Err(format!("`{text}` names a modifier twice"));
            }
            modifiers |= flag;
        }
        let code = match name {
            "enter" | "return" => KeyCode::Enter,
            "esc" | "escape" => KeyCode::Esc,
            "tab" => KeyCode::Tab,
            "backspace" => KeyCode::Backspace,
            "delete" | "del" => KeyCode::Delete,
            "insert" => KeyCode::Insert,
            "up" => KeyCode::Up,
            "down" => KeyCode::Down,
            "left" => KeyCode::Left,
            "right" => KeyCode::Right,
            "home" => KeyCode::Home,
            "end" => KeyCode::End,
            "pageup" => KeyCode::PageUp,
            "pagedown" => KeyCode::PageDown,
            "space" => KeyCode::Char(' '),
            "plus" => KeyCode::Char('+'),
            "" => return Err(format!("`{text}` has no key; write `plus` for +")),
            _ => match function_key(name) {
                Some(number) => KeyCode::F(number),
                None => {
                    let mut chars = name.chars();
                    match (chars.next(), chars.next()) {
                        (Some(ch), None) => KeyCode::Char(ch),
                        _ => return Err(format!("`{name}` is not a key this surface knows")),
                    }
                }
            },
        };
        if matches!(code, KeyCode::Char(_)) && modifiers.contains(KeyModifiers::SHIFT) {
            return Err(format!(
                "`{text}` holds shift with a character, which is the character's own case; \
                 write the character itself"
            ));
        }
        Ok(Self { code, modifiers })
    }

    /// A character with nothing held that changes it: what typing is made of.
    pub(crate) fn is_typing(self) -> bool {
        matches!(self.code, KeyCode::Char(_))
            && !self
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
    }

    /// The same key with nothing held.
    fn bare(self) -> Option<Self> {
        (!self.modifiers.is_empty()).then_some(Self {
            code: self.code,
            modifiers: KeyModifiers::NONE,
        })
    }

    /// The forms of this key to look for when nothing is bound to it as pressed,
    /// nearest first: without the modifiers a binding cannot carry, then without
    /// Alt, then Shift, then Ctrl. `Alt+Shift+Up` is the `Shift+Up` it holds, and
    /// `Ctrl+Shift+Home` the `Ctrl+Home`; `Alt+Left` is `Left`.
    ///
    /// `strict` is the field's rule: Enter has no weaker form, because each
    /// modifier held with it is a different key, and a character keeps its Ctrl,
    /// because `Ctrl+X` is not `X`.
    fn weaker(self, strict: bool) -> Vec<Self> {
        if strict && self.code == KeyCode::Enter {
            return Vec::new();
        }
        let ctrl_stays = strict && matches!(self.code, KeyCode::Char(_));
        let mut held = self.modifiers;
        let mut forms = Vec::new();
        for dropped in [
            held.difference(MODIFIERS),
            KeyModifiers::ALT,
            KeyModifiers::SHIFT,
            KeyModifiers::CONTROL,
        ] {
            if ctrl_stays && dropped == KeyModifiers::CONTROL {
                break;
            }
            let weaker = held.difference(dropped);
            if weaker != held {
                held = weaker;
                forms.push(Self {
                    code: self.code,
                    modifiers: held,
                });
            }
        }
        forms
    }

    /// Whether `keybinds.json` has a way to write this key and read it back as the
    /// same key: a character, one of the named keys, or `f1` to `f12`, held with
    /// only the modifiers a binding can name. A terminal can report more (media
    /// keys, lock keys, a lone modifier, Super), and a capital letter is not the
    /// letter a binding spells it as; none of those can be bound.
    pub(crate) fn bindable(self) -> bool {
        self.modifiers.difference(MODIFIERS).is_empty()
            && self.names_a_key()
            && Self::parse(&self.to_string()) == Ok(self)
    }

    fn names_a_key(self) -> bool {
        match self.code {
            KeyCode::Char(_)
            | KeyCode::Enter
            | KeyCode::Esc
            | KeyCode::Tab
            | KeyCode::Backspace
            | KeyCode::Delete
            | KeyCode::Insert
            | KeyCode::Up
            | KeyCode::Down
            | KeyCode::Left
            | KeyCode::Right
            | KeyCode::Home
            | KeyCode::End
            | KeyCode::PageUp
            | KeyCode::PageDown => true,
            KeyCode::F(number) => (1..=12).contains(&number),
            _ => false,
        }
    }

    /// The caps joined as a chord is read: `Ctrl+Shift+Up`.
    pub(crate) fn spelled(self) -> String {
        self.caps().join("+")
    }

    /// Whether this is `Esc`, however it is held.
    pub(crate) fn is_escape(self) -> bool {
        self.code == KeyCode::Esc
    }

    /// Whether this is `code` with nothing held.
    pub(crate) fn is_plain(self, code: KeyCode) -> bool {
        self.code == code && self.modifiers.is_empty()
    }

    /// Whether this key can be told apart from another on a terminal that reports
    /// only what it always did. Enter with Ctrl or Shift is the same byte as Enter,
    /// so a hint that taught it would teach a key that does nothing.
    pub(crate) fn reaches_any_terminal(self) -> bool {
        self.code != KeyCode::Enter
            || self.modifiers.contains(KeyModifiers::ALT)
            || self.modifiers.is_empty()
    }

    /// The caps the status row draws, one string each: `["Ctrl", "Shift", "Up"]`.
    pub(crate) fn caps(self) -> Vec<String> {
        let mut caps = Vec::new();
        if self.modifiers.contains(KeyModifiers::CONTROL) {
            caps.push("Ctrl".to_owned());
        }
        if self.modifiers.contains(KeyModifiers::ALT) {
            caps.push(ALT.to_owned());
        }
        if self.modifiers.contains(KeyModifiers::SHIFT) {
            caps.push("Shift".to_owned());
        }
        caps.push(match self.code {
            KeyCode::Enter => "Enter".to_owned(),
            KeyCode::Esc => "Esc".to_owned(),
            KeyCode::Tab => "Tab".to_owned(),
            KeyCode::Backspace => "Backspace".to_owned(),
            KeyCode::Delete => "Delete".to_owned(),
            KeyCode::Insert => "Insert".to_owned(),
            KeyCode::Up => "Up".to_owned(),
            KeyCode::Down => "Down".to_owned(),
            KeyCode::Left => "Left".to_owned(),
            KeyCode::Right => "Right".to_owned(),
            KeyCode::Home => "Home".to_owned(),
            KeyCode::End => "End".to_owned(),
            KeyCode::PageUp => "PageUp".to_owned(),
            KeyCode::PageDown => "PageDown".to_owned(),
            KeyCode::F(number) => format!("F{number}"),
            KeyCode::Char(' ') => "Space".to_owned(),
            // A letter held with a modifier is drawn as a cap, and one pressed alone
            // is drawn as it is typed: `Ctrl+O`, but `j`.
            KeyCode::Char(ch) if self.is_typing() => ch.to_string(),
            KeyCode::Char(ch) => ch.to_uppercase().collect(),
            other => format!("{other:?}"),
        });
        caps
    }
}

/// `f1` to `f12`, as the number.
fn function_key(name: &str) -> Option<u8> {
    let number: u8 = name.strip_prefix('f')?.parse().ok()?;
    (1..=12).contains(&number).then_some(number)
}

impl fmt::Display for Key {
    /// The spelling a binding is written in, and a warning names it by.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.modifiers.contains(KeyModifiers::CONTROL) {
            f.write_str("ctrl+")?;
        }
        if self.modifiers.contains(KeyModifiers::ALT) {
            f.write_str("alt+")?;
        }
        if self.modifiers.contains(KeyModifiers::SHIFT) {
            f.write_str("shift+")?;
        }
        match self.code {
            KeyCode::Enter => f.write_str("enter"),
            KeyCode::Esc => f.write_str("esc"),
            KeyCode::Tab => f.write_str("tab"),
            KeyCode::Backspace => f.write_str("backspace"),
            KeyCode::Delete => f.write_str("delete"),
            KeyCode::Insert => f.write_str("insert"),
            KeyCode::Up => f.write_str("up"),
            KeyCode::Down => f.write_str("down"),
            KeyCode::Left => f.write_str("left"),
            KeyCode::Right => f.write_str("right"),
            KeyCode::Home => f.write_str("home"),
            KeyCode::End => f.write_str("end"),
            KeyCode::PageUp => f.write_str("pageup"),
            KeyCode::PageDown => f.write_str("pagedown"),
            KeyCode::F(number) => write!(f, "f{number}"),
            KeyCode::Char(' ') => f.write_str("space"),
            KeyCode::Char('+') => f.write_str("plus"),
            KeyCode::Char(ch) => write!(f, "{ch}"),
            other => write!(f, "{other:?}"),
        }
    }
}

/// Which action each key runs, in each place that takes keys.
#[derive(Clone, Debug)]
pub(crate) struct Keymap {
    /// The keys of each action, indexed by the action: the order a person wrote
    /// them in, and the first is the one a hint names.
    keys: Vec<Vec<Key>>,
    bound: HashMap<(Context, Key), KeyAction>,
}

impl Default for Keymap {
    fn default() -> Self {
        Self::from_keys(Self::default_keys())
    }
}

impl Keymap {
    /// The keys every action starts on.
    pub(crate) fn default_keys() -> Vec<Vec<Key>> {
        DEFS.iter()
            .map(|def| {
                def.keys
                    .iter()
                    // A default that does not parse is a typo in `DEFS`, which the
                    // table's own test catches before anything ships.
                    .map(|text| Key::parse(text).unwrap_or_else(|error| panic!("{error}")))
                    .collect()
            })
            .collect()
    }

    /// A map of the keys each action has, one list per action in [`DEFS`] order.
    ///
    /// A key given to two actions of one set is the caller's to have settled: the
    /// later action takes it here.
    pub(crate) fn from_keys(keys: Vec<Vec<Key>>) -> Self {
        let mut bound = HashMap::new();
        for (def, keys) in DEFS.iter().zip(&keys) {
            for key in keys {
                bound.insert((def.context, *key), def.action);
            }
        }
        Self { keys, bound }
    }

    /// The keys an action runs on, in the order they were written.
    pub(crate) fn keys(&self, action: KeyAction) -> &[Key] {
        &self.keys[action as usize]
    }

    /// The other action of `action`'s set that already runs `key`, when one does.
    pub(crate) fn holder(&self, action: KeyAction, key: Key) -> Option<KeyAction> {
        DEFS.iter()
            .find(|def| {
                def.action != action
                    && def.context.competes_with(action.context())
                    && self.keys(def.action).contains(&key)
            })
            .map(|def| def.action)
    }

    /// The key a hint names for an action, when it has any.
    pub(crate) fn first(&self, action: KeyAction) -> Option<Key> {
        self.keys(action).first().copied()
    }

    fn find(&self, contexts: &[Context], key: Key) -> Option<KeyAction> {
        contexts
            .iter()
            .find_map(|context| self.bound.get(&(*context, key)).copied())
    }

    /// `key` in `contexts`, or the nearest weaker form of it that is bound there.
    fn find_weaker(&self, contexts: &[Context], key: Key, strict: bool) -> Option<KeyAction> {
        self.find(contexts, key).or_else(|| {
            key.weaker(strict)
                .into_iter()
                .find_map(|form| self.find(contexts, form))
        })
    }

    /// What a key does to the field and the transcript.
    ///
    /// A key is looked up as it was pressed. When nothing is bound to it, the
    /// nearest weaker form of it is (see [`Key::weaker`]): `Alt+Left` moves the
    /// cursor like `Left`, and `Ctrl+Alt+C` interrupts like `Ctrl+C`. Enter does
    /// not fall back, since each modifier held with it is a key of its own.
    pub(crate) fn focus(&self, event: &KeyEvent) -> Option<KeyAction> {
        self.find_weaker(
            &[Context::Prompt, Context::Transcript],
            Key::of(event),
            true,
        )
    }

    /// What a key does to the list of commands: exactly the key, because a list
    /// that took `Shift+Up` would take it from the transcript. `Esc` closes it and
    /// `Tab` takes a row however they are held.
    pub(crate) fn completion(&self, event: &KeyEvent) -> Option<KeyAction> {
        self.exact_or_bare(Context::Completion, event, &[KeyCode::Esc, KeyCode::Tab])
    }

    /// `event` in `context` exactly, or its bare form when that is one of the
    /// `keys` a held modifier does not take away.
    fn exact_or_bare(
        &self,
        context: Context,
        event: &KeyEvent,
        keys: &[KeyCode],
    ) -> Option<KeyAction> {
        let key = Key::of(event);
        let contexts = [context];
        self.find(&contexts, key).or_else(|| {
            let bare = key.bare().filter(|bare| keys.contains(&bare.code))?;
            self.find(&contexts, bare)
        })
    }

    /// What a key does to a box of rows. A box has nothing to type into, so what is
    /// held with a key is ignored when the key itself is bound.
    pub(crate) fn picker(&self, event: &KeyEvent) -> Option<KeyAction> {
        self.find_weaker(&[Context::Picker], Key::of(event), false)
    }

    /// What a key does to a floated answer. It is a box like the picker's, with
    /// nothing to type into, so what is held with a key is ignored when the key
    /// itself is bound.
    pub(crate) fn aside(&self, event: &KeyEvent) -> Option<KeyAction> {
        self.find_weaker(&[Context::Aside], Key::of(event), false)
    }

    /// What a key does to the owner question: `Enter` submits, `Shift+Enter`
    /// writes a new line, the explicit submit chord still answers, and the rest
    /// of the answer field reuses the prompt's editing keys.
    pub(crate) fn question(&self, event: &KeyEvent) -> Option<KeyAction> {
        let key = Key::of(event);
        let submit = self.keys(KeyAction::SubmitAlternate);
        if submit.contains(&key)
            || key
                .weaker(true)
                .into_iter()
                .any(|weaker| submit.contains(&weaker))
        {
            return Some(KeyAction::SubmitAlternate);
        }
        if let Some(action) = self.find_weaker(&[Context::Question], key, false) {
            return Some(action);
        }
        self.find_weaker(&[Context::Prompt], key, true)
            .filter(|action| {
                matches!(
                    action,
                    KeyAction::Newline
                        | KeyAction::CursorUp
                        | KeyAction::CursorDown
                        | KeyAction::CursorLeft
                        | KeyAction::CursorRight
                        | KeyAction::LineStart
                        | KeyAction::LineEnd
                        | KeyAction::DeleteBackward
                        | KeyAction::DeleteForward
                        | KeyAction::DeleteWord
                        | KeyAction::Interrupt
                )
            })
    }

    /// What a key does to the force-stop pop-up: it has nothing to type into, so
    /// what is held with a key is ignored when the key itself is bound.
    pub(crate) fn force_stop(&self, event: &KeyEvent) -> Option<KeyAction> {
        self.find_weaker(&[Context::ForceStop], Key::of(event), false)
    }

    /// The key a hint names for closing the floated answer: the first of the keys
    /// that cannot be taken away, and the first of the others when a map has lost
    /// them.
    pub(crate) fn closing(&self) -> Option<Key> {
        self.first(KeyAction::AsideCancel)
            .or_else(|| self.first(KeyAction::AsideClose))
    }

    /// What a key does to an approval request: exactly the key, since a key with a
    /// modifier is the field's or the transcript's, never an answer, and `Esc`
    /// refuses however it is held.
    pub(crate) fn approval(&self, event: &KeyEvent) -> Option<KeyAction> {
        self.exact_or_bare(Context::Approval, event, &[KeyCode::Esc])
    }

    /// The modifiers held by the keys of the alternate submit: the ones whose going
    /// down turns `Enter` into it, so the send control can show what it would do.
    pub(crate) fn alternate_modifiers(&self) -> KeyModifiers {
        self.keys(KeyAction::SubmitAlternate)
            .iter()
            .fold(KeyModifiers::NONE, |held, key| held | key.modifiers)
    }

    /// The first key of an action a terminal can send, which is the one a hint can
    /// teach: `Ctrl+Enter` is the first, but a terminal that cannot report it is
    /// taught the next.
    pub(crate) fn teachable(&self, action: KeyAction, enhanced: bool) -> Option<Key> {
        self.keys(action)
            .iter()
            .copied()
            .find(|key| enhanced || key.reaches_any_terminal())
    }
}

#[cfg(test)]
impl Keymap {
    /// The map nothing was overridden in, for a draw that has no app behind it.
    pub(crate) fn standard() -> &'static Self {
        static STANDARD: std::sync::OnceLock<Keymap> = std::sync::OnceLock::new();
        STANDARD.get_or_init(Self::default)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(text: &str) -> Key {
        Key::parse(text).unwrap_or_else(|error| panic!("{text}: {error}"))
    }

    fn press(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    /// A default that does not parse is a key nobody can press, and it would only
    /// show as an action with nothing to run it.
    #[test]
    fn every_default_key_parses_and_is_written_in_its_own_spelling() {
        for def in DEFS {
            assert!(!def.keys.is_empty(), "{} has no key to start on", def.id);
            for text in def.keys {
                let parsed = key(text);
                assert_eq!(
                    parsed.to_string(),
                    *text,
                    "{} is not written the way it is spelled back",
                    def.id
                );
            }
        }
    }

    /// The row an action reads is its own: a macro keeps the enum and the table in
    /// step, and this keeps a row from being read for another action.
    #[test]
    fn an_action_reads_its_own_row() {
        for (at, def) in DEFS.iter().enumerate() {
            assert_eq!(def.action as usize, at, "{} is out of order", def.id);
            assert_eq!(def.action.def().id, def.id);
        }
    }

    /// No two actions of a set start on one key, or the table would hold a conflict
    /// before a person had written a line.
    #[test]
    fn the_defaults_hold_no_conflict() {
        for (at, first) in DEFS.iter().enumerate() {
            for second in &DEFS[at + 1..] {
                if !first.context.competes_with(second.context) {
                    continue;
                }
                for text in first.keys {
                    assert!(
                        !second.keys.contains(text),
                        "{} and {} both start on {text}",
                        first.action,
                        second.action
                    );
                }
            }
        }
    }

    #[test]
    fn a_key_is_written_in_any_order_and_any_case() {
        assert_eq!(key("Shift+Ctrl+Up").to_string(), "ctrl+shift+up");
        assert_eq!(key("OPTION+enter"), key("alt+enter"));
        assert_eq!(key("control+a"), key("ctrl+a"));
        assert_eq!(key("Del"), key("delete"));
        assert_eq!(key("space").to_string(), "space");
        assert_eq!(key("ctrl+plus").to_string(), "ctrl+plus");
        assert_eq!(key("f12").to_string(), "f12");
    }

    #[test]
    fn a_key_that_cannot_be_read_says_why() {
        for (text, said) in [
            ("", "empty"),
            ("ctrl+", "no key"),
            ("ctrl++a", "empty part"),
            ("hyper+a", "not a modifier"),
            ("ctrl+ctrl+a", "twice"),
            ("ctrl+shift+a", "character"),
            ("f13", "not a key"),
            ("ctrl+tabby", "not a key"),
        ] {
            let error = Key::parse(text).expect_err(text);
            assert!(error.contains(said), "{text}: {error}");
        }
    }

    /// A terminal that cannot tell `Ctrl+Shift+A` from `Ctrl+A` is not one a
    /// binding disagrees with, and a shifted letter is the letter's own case.
    #[test]
    fn a_character_carries_its_case_and_never_shift() {
        let held = KeyModifiers::CONTROL | KeyModifiers::SHIFT;
        assert_eq!(Key::of(&press(KeyCode::Char('A'), held)), key("ctrl+a"));
        assert_eq!(
            Key::of(&press(KeyCode::Char('J'), KeyModifiers::SHIFT)),
            Key {
                code: KeyCode::Char('J'),
                modifiers: KeyModifiers::NONE
            },
            "a capital typed is the capital, which no binding names"
        );
        assert_eq!(
            Key::of(&press(KeyCode::BackTab, KeyModifiers::SHIFT)),
            key("shift+tab")
        );
    }

    /// A modifier no binding can carry is still part of the key it was pressed
    /// with: `Super+Enter` is not `Enter`, so it answers and sends nothing, while
    /// a named key still falls back to the form it would be without it.
    #[test]
    fn a_modifier_no_binding_names_never_turns_a_key_into_the_plain_one() {
        let keys = Keymap::default();
        for held in [
            KeyModifiers::SUPER,
            KeyModifiers::HYPER,
            KeyModifiers::META,
            KeyModifiers::SUPER | KeyModifiers::SHIFT,
        ] {
            let enter = press(KeyCode::Enter, held);
            assert_eq!(keys.focus(&enter), None, "{held:?}");
            assert_eq!(keys.completion(&enter), None, "{held:?}");
            assert_eq!(keys.approval(&enter), None, "{held:?}");
            assert_eq!(
                keys.picker(&enter),
                Some(KeyAction::PickerChoose),
                "{held:?}"
            );
            assert_eq!(
                keys.approval(&press(KeyCode::Down, held)),
                None,
                "{held:?} is the field's, never an answer"
            );
        }
        assert_eq!(
            keys.focus(&press(
                KeyCode::Up,
                KeyModifiers::SHIFT | KeyModifiers::SUPER
            )),
            Some(KeyAction::ScrollHalfPageUp),
            "without the modifier nothing names, it is the key it holds"
        );
        assert_eq!(
            keys.focus(&press(
                KeyCode::Char('c'),
                KeyModifiers::CONTROL | KeyModifiers::SUPER
            )),
            Some(KeyAction::Interrupt)
        );
    }

    /// A key held with more than a binding names is the nearest binding it holds, so
    /// the keys that used to scroll with any extra modifier still do.
    #[test]
    fn a_key_with_extra_modifiers_is_the_nearest_key_it_holds() {
        let keys = Keymap::default();
        let focus = |code, modifiers| keys.focus(&press(code, modifiers));
        let ctrl = KeyModifiers::CONTROL;
        let alt = KeyModifiers::ALT;
        let shift = KeyModifiers::SHIFT;
        assert_eq!(
            focus(KeyCode::Up, alt | shift),
            Some(KeyAction::ScrollHalfPageUp)
        );
        assert_eq!(
            focus(KeyCode::Down, ctrl | alt | shift),
            Some(KeyAction::ScrollLineDown)
        );
        assert_eq!(focus(KeyCode::Home, ctrl | shift), Some(KeyAction::Top));
        assert_eq!(focus(KeyCode::Home, ctrl | alt), Some(KeyAction::Top));
        assert_eq!(focus(KeyCode::End, ctrl | shift), Some(KeyAction::Follow));
        assert_eq!(focus(KeyCode::Home, shift), Some(KeyAction::LineStart));
        assert_eq!(
            focus(KeyCode::Char('c'), ctrl | alt),
            Some(KeyAction::Interrupt),
            "a character keeps its Ctrl and loses what is extra"
        );
        assert_eq!(focus(KeyCode::Char('c'), alt), None, "Alt+C is not Ctrl+C");
        assert_eq!(focus(KeyCode::Char('x'), ctrl), None, "Ctrl+X is not X");
    }

    #[test]
    fn tab_takes_a_row_of_the_list_however_it_is_held() {
        let keys = Keymap::default();
        for held in [
            KeyModifiers::NONE,
            KeyModifiers::SHIFT,
            KeyModifiers::CONTROL | KeyModifiers::ALT,
        ] {
            assert_eq!(
                keys.completion(&press(KeyCode::Tab, held)),
                Some(KeyAction::Complete),
                "{held:?}"
            );
        }
    }

    #[test]
    fn a_key_is_looked_up_as_pressed_and_then_without_what_is_held() {
        let keys = Keymap::default();
        let focus = |code, modifiers| keys.focus(&press(code, modifiers));
        assert_eq!(
            focus(KeyCode::Up, KeyModifiers::SHIFT),
            Some(KeyAction::ScrollHalfPageUp)
        );
        assert_eq!(
            focus(KeyCode::Up, KeyModifiers::CONTROL | KeyModifiers::SHIFT),
            Some(KeyAction::ScrollLineUp)
        );
        assert_eq!(
            focus(KeyCode::Left, KeyModifiers::ALT),
            Some(KeyAction::CursorLeft),
            "nothing is bound to Alt+Left, so it is Left"
        );
        assert_eq!(
            focus(KeyCode::PageUp, KeyModifiers::SHIFT),
            Some(KeyAction::PageUp)
        );
        assert_eq!(
            focus(KeyCode::Esc, KeyModifiers::SHIFT),
            Some(KeyAction::Cancel)
        );
    }

    #[test]
    fn enter_and_characters_never_fall_back_to_what_they_are_without_a_modifier() {
        let keys = Keymap::default();
        let focus = |code, modifiers| keys.focus(&press(code, modifiers));
        assert_eq!(
            focus(KeyCode::Enter, KeyModifiers::CONTROL | KeyModifiers::SHIFT),
            None,
            "a modified Enter that means nothing does not send"
        );
        assert_eq!(focus(KeyCode::Char('j'), KeyModifiers::CONTROL), None);
        assert_eq!(focus(KeyCode::Char('x'), KeyModifiers::ALT), None);
        assert_eq!(focus(KeyCode::Char('x'), KeyModifiers::NONE), None);
    }

    #[test]
    fn the_list_takes_exactly_its_keys_and_a_box_ignores_what_is_held() {
        let keys = Keymap::default();
        assert_eq!(
            keys.completion(&press(KeyCode::Up, KeyModifiers::NONE)),
            Some(KeyAction::CompletionPrevious)
        );
        assert_eq!(
            keys.completion(&press(KeyCode::Up, KeyModifiers::SHIFT)),
            None,
            "Shift+Up is the transcript's, not the list's"
        );
        assert_eq!(
            keys.picker(&press(KeyCode::Char('j'), KeyModifiers::CONTROL)),
            Some(KeyAction::PickerNext)
        );
        assert_eq!(
            keys.picker(&press(KeyCode::Char('J'), KeyModifiers::SHIFT)),
            None,
            "a capital is not the letter"
        );
        assert_eq!(
            keys.approval(&press(KeyCode::Down, KeyModifiers::SHIFT)),
            None,
            "a held modifier makes the key the field's"
        );
        assert_eq!(
            keys.approval(&press(KeyCode::Esc, KeyModifiers::SHIFT)),
            Some(KeyAction::ApprovalDeny),
            "refusing needs no care"
        );
        for (code, action) in [
            (KeyCode::PageUp, KeyAction::ApprovalPageUp),
            (KeyCode::PageDown, KeyAction::ApprovalPageDown),
        ] {
            assert_eq!(
                keys.approval(&press(code, KeyModifiers::NONE)),
                Some(action)
            );
        }
    }

    /// The floated answer is a place of its own: its keys are looked up in it and
    /// nowhere else, and a letter is bindable there because it has nothing to type
    /// into.
    #[test]
    fn the_aside_is_a_context_that_stands_alone() {
        assert_eq!(Context::from_id("aside"), Some(Context::Aside));
        assert_eq!(Context::Aside.id(), "aside");
        assert!(Context::Aside.binds_characters());
        for other in [
            Context::Prompt,
            Context::Transcript,
            Context::Completion,
            Context::Picker,
            Context::Approval,
        ] {
            assert!(
                !Context::Aside.competes_with(other),
                "a key bound in the box is no conflict with one bound in {other:?}"
            );
        }
    }

    /// The force-stop pop-up is a context of its own: its keys are looked up in it
    /// alone and a letter is bindable there because it has nothing to type into.
    #[test]
    fn the_force_stop_popup_is_a_context_that_stands_alone() {
        assert_eq!(Context::from_id("force_stop"), Some(Context::ForceStop));
        assert_eq!(Context::ForceStop.id(), "force_stop");
        assert!(Context::ForceStop.binds_characters());
        for other in [
            Context::Prompt,
            Context::Transcript,
            Context::Completion,
            Context::Picker,
            Context::Approval,
            Context::Aside,
        ] {
            assert!(
                !Context::ForceStop.competes_with(other),
                "a key bound in the pop-up is no conflict with one bound in {other:?}"
            );
        }
    }

    #[test]
    fn the_force_stop_popup_answers_confirm_and_cancel_on_its_own_keys() {
        let keys = Keymap::default();
        let none = KeyModifiers::NONE;
        assert_eq!(
            keys.force_stop(&press(KeyCode::Enter, none)),
            Some(KeyAction::ForceStopConfirm)
        );
        assert_eq!(
            keys.force_stop(&press(KeyCode::Esc, none)),
            Some(KeyAction::ForceStopCancel)
        );
        assert_eq!(
            keys.force_stop(&press(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            Some(KeyAction::ForceStopCancel)
        );
        assert_eq!(keys.force_stop(&press(KeyCode::Char('x'), none)), None);
    }

    /// What the box answers to by default: the keys its edge teaches, the picker's
    /// for moving and closing, and the transcript's for paging and the ends.
    #[test]
    fn the_box_answers_to_its_default_keys() {
        let keys = Keymap::default();
        let aside = |code, modifiers| keys.aside(&press(code, modifiers));
        let none = KeyModifiers::NONE;
        for (code, modifiers, action) in [
            (KeyCode::Esc, none, KeyAction::AsideCancel),
            (
                KeyCode::Char('c'),
                KeyModifiers::CONTROL,
                KeyAction::AsideCancel,
            ),
            (KeyCode::Enter, none, KeyAction::AsideClose),
            (KeyCode::Char(' '), none, KeyAction::AsideClose),
            (KeyCode::Up, none, KeyAction::AsideScrollUp),
            (KeyCode::Char('k'), none, KeyAction::AsideScrollUp),
            (KeyCode::Down, none, KeyAction::AsideScrollDown),
            (KeyCode::Char('j'), none, KeyAction::AsideScrollDown),
            (KeyCode::PageUp, none, KeyAction::AsidePageUp),
            (KeyCode::PageDown, none, KeyAction::AsidePageDown),
            (KeyCode::Home, none, KeyAction::AsideTop),
            (KeyCode::End, none, KeyAction::AsideBottom),
        ] {
            assert_eq!(aside(code, modifiers), Some(action), "{code:?}");
        }
    }

    /// A key the box has no row for is nothing, whatever another place does with it:
    /// the field's keys, the transcript's, and a letter all stay out, and what the
    /// box does with its own keys is not done by the other places.
    #[test]
    fn a_key_bound_in_another_place_does_not_reach_the_box() {
        let keys = Keymap::default();
        let none = KeyModifiers::NONE;
        let ctrl = KeyModifiers::CONTROL;
        for (code, modifiers) in [
            (KeyCode::Tab, none),
            (KeyCode::Char('x'), none),
            (KeyCode::Char('o'), ctrl),
            (KeyCode::Char('e'), ctrl),
            (KeyCode::Char('u'), ctrl),
            (KeyCode::Backspace, none),
            (KeyCode::Delete, none),
            (KeyCode::Left, none),
            (KeyCode::Char('J'), KeyModifiers::SHIFT),
        ] {
            assert_eq!(
                keys.aside(&press(code, modifiers)),
                None,
                "{code:?} with {modifiers:?} is not the box's"
            );
        }
        assert_eq!(keys.focus(&press(KeyCode::Char('k'), none)), None);
        assert_eq!(keys.completion(&press(KeyCode::PageDown, none)), None);
        assert_eq!(keys.picker(&press(KeyCode::PageDown, none)), None);
        assert_eq!(keys.approval(&press(KeyCode::Char('j'), none)), None);
    }

    /// What is held with a key the box has is ignored, as it is in a picker: the
    /// box has nothing to type into, and `Ctrl+Alt+C` is still the Ctrl+C that
    /// closes it.
    #[test]
    fn what_is_held_with_a_key_of_the_box_does_not_take_it_away() {
        let keys = Keymap::default();
        let ctrl_alt = KeyModifiers::CONTROL | KeyModifiers::ALT;
        assert_eq!(
            keys.aside(&press(KeyCode::Char('c'), ctrl_alt)),
            Some(KeyAction::AsideCancel)
        );
        assert_eq!(
            keys.aside(&press(KeyCode::Esc, KeyModifiers::SHIFT)),
            Some(KeyAction::AsideCancel)
        );
        assert_eq!(
            keys.aside(&press(KeyCode::Enter, KeyModifiers::SUPER)),
            Some(KeyAction::AsideClose)
        );
    }

    /// The key a hint names for closing the box is the one that always does, and a
    /// map that has lost it names the other, or none.
    #[test]
    fn the_key_that_closes_the_box_is_named_from_the_map() {
        assert_eq!(Keymap::default().closing(), Some(key("esc")));
        let mut keys = Keymap::default_keys();
        keys[KeyAction::AsideCancel as usize].clear();
        assert_eq!(
            Keymap::from_keys(keys.clone()).closing(),
            Some(key("enter")),
            "the next key that closes it"
        );
        keys[KeyAction::AsideClose as usize].clear();
        assert_eq!(Keymap::from_keys(keys).closing(), None);
    }

    #[test]
    fn the_alternate_submit_holds_the_modifiers_its_keys_do() {
        assert_eq!(
            Keymap::default().alternate_modifiers(),
            KeyModifiers::CONTROL | KeyModifiers::ALT
        );
        let mut keys = Keymap::default_keys();
        keys[KeyAction::SubmitAlternate as usize] = vec![key("alt+enter")];
        assert_eq!(
            Keymap::from_keys(keys).alternate_modifiers(),
            KeyModifiers::ALT
        );
    }

    #[test]
    fn a_hint_teaches_the_first_key_the_terminal_can_send() {
        let keys = Keymap::default();
        assert_eq!(
            keys.teachable(KeyAction::SubmitAlternate, true),
            Some(key("ctrl+enter"))
        );
        assert_eq!(
            keys.teachable(KeyAction::SubmitAlternate, false),
            Some(key("alt+enter")),
            "Ctrl+Enter is Enter on a terminal that reports only what it always did"
        );
        let mut none = Keymap::default_keys();
        none[KeyAction::Newline as usize].clear();
        assert_eq!(
            Keymap::from_keys(none).teachable(KeyAction::Newline, true),
            None
        );
    }

    #[test]
    fn caps_name_the_modifiers_in_one_order() {
        assert_eq!(key("shift+ctrl+up").caps(), ["Ctrl", "Shift", "Up"]);
        assert_eq!(key("alt+enter").caps(), [ALT, "Enter"]);
        assert_eq!(key("ctrl+o").caps(), ["Ctrl", "O"]);
        assert_eq!(key("space").caps(), ["Space"], "a name, not a blank cap");
        assert_eq!(key("j").caps(), ["j"], "a letter alone is as it is typed");
        assert_eq!(key("f5").caps(), ["F5"]);
    }

    #[test]
    fn typing_is_a_character_with_nothing_held_that_changes_it() {
        assert!(key("a").is_typing());
        assert!(key("space").is_typing());
        assert!(!key("ctrl+a").is_typing());
        assert!(!key("alt+x").is_typing());
        assert!(!key("enter").is_typing());
    }

    /// Only a key the file can write and read back as itself can be bound: Super is
    /// not a modifier a binding names, a capital is not the letter it is spelled as,
    /// and a lone modifier or a lock key is not a key at all.
    #[test]
    fn only_a_key_that_reads_back_as_itself_can_be_bound() {
        let of = |code, modifiers| Key::of(&press(code, modifiers));
        assert!(of(KeyCode::Enter, KeyModifiers::NONE).bindable());
        assert!(of(KeyCode::Char('j'), KeyModifiers::ALT).bindable());
        assert!(of(KeyCode::Char(' '), KeyModifiers::CONTROL).bindable());
        assert!(of(KeyCode::Char('+'), KeyModifiers::ALT).bindable());
        assert!(of(KeyCode::BackTab, KeyModifiers::SHIFT).bindable());
        assert!(of(KeyCode::F(12), KeyModifiers::NONE).bindable());
        for held in [KeyModifiers::SUPER, KeyModifiers::HYPER, KeyModifiers::META] {
            assert!(!of(KeyCode::Enter, held).bindable(), "{held:?}");
            assert!(!of(KeyCode::Char('j'), held | KeyModifiers::CONTROL).bindable());
        }
        for capital in ['J', 'A', 'É', 'İ'] {
            assert!(
                !of(KeyCode::Char(capital), KeyModifiers::SHIFT).bindable(),
                "{capital}"
            );
        }
        assert!(!of(KeyCode::F(13), KeyModifiers::NONE).bindable());
        assert!(!of(KeyCode::CapsLock, KeyModifiers::NONE).bindable());
        assert!(
            !of(
                KeyCode::Modifier(crossterm::event::ModifierKeyCode::LeftControl),
                KeyModifiers::NONE
            )
            .bindable()
        );
    }
}
