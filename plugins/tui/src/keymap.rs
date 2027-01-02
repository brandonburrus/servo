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
use std::sync::atomic::{AtomicBool, Ordering};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use servo_agent_plugin_sdk::{KeyNames, PageKey};

/// The cap the surface draws for the Alt key: a Mac keyboard calls it Option, and a
/// hint that names a key the reader cannot find on theirs teaches nothing.
pub(crate) const ALT: &str = if cfg!(target_os = "macos") {
    "Option"
} else {
    "Alt"
};

/// Whether keys are named with symbols. All that a process draws is for one keyboard, so
/// every key is asked this and no caller has to be told.
static SYMBOLS: AtomicBool = AtomicBool::new(false);

/// Name keys the way the person has it from here on.
pub(crate) fn name_keys(names: KeyNames) {
    let symbols = match names {
        KeyNames::Symbols => true,
        // Tests read the same words wherever they run.
        KeyNames::Auto => cfg!(target_os = "macos") && !cfg!(test),
        _ => false,
    };
    SYMBOLS.store(symbols, Ordering::Relaxed);
}

/// Apple's symbols, each with how a binding writes it.
const SYMBOLS_OF: [(&str, &str); 3] = [("⌃", "ctrl+"), ("⌥", "alt+"), ("⇧", "shift+")];

/// The caps of a key that a screen names itself, as they are drawn: `["Ctrl", "R"]`.
pub(crate) fn caps(written: &[&str]) -> Vec<String> {
    let key = match written {
        ["Ctrl", key] => key.chars().next(),
        _ => None,
    };
    match key {
        Some(ch) => Key::ctrl(ch.to_ascii_lowercase()).caps(),
        None => written.iter().map(|cap| (*cap).to_owned()).collect(),
    }
}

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
    /// The conversation while the cursor is in it.
    Browse,
    /// The list of commands the field opens.
    Completion,
    /// A box a command offers rows in, and the question asked before leaving.
    Picker,
    /// The request to run a refused command again, the question whether a line may
    /// run, and the question asked before a session.
    Approval,
    /// The answer floated over the transcript, which a command asked a question
    /// of the model to put there.
    Aside,
    /// The model's question to the owner, waiting for a typed answer.
    Question,
    /// The pop-up asking whether to stop background jobs when escape is pressed
    /// on an idle session that still has them running.
    ForceStop,
    /// The list of agents `/agents` opens.
    Agents,
    /// The changed files `/diff` opens.
    Diff,
    /// What was spent, which `/cost` opens.
    Cost,
    /// What was used over time, which `/usage` opens.
    Usage,
    /// The list of sessions `/sessions` opens, with a line to search in.
    Sessions,
}

impl Context {
    /// The name `keybinds.json` calls it by.
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Prompt => "prompt",
            Self::Transcript => "transcript",
            Self::Browse => "browse",
            Self::Completion => "completion",
            Self::Picker => "picker",
            Self::Approval => "approval",
            Self::Aside => "aside",
            Self::Question => "question",
            Self::ForceStop => "force_stop",
            Self::Agents => "agents",
            Self::Diff => "diff",
            Self::Cost => "cost",
            Self::Usage => "usage",
            Self::Sessions => "sessions",
        }
    }

    /// The heading `/keybinds` lists its actions under.
    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Prompt => "Prompt",
            Self::Transcript => "Transcript",
            Self::Browse => "Transcript cursor",
            Self::Completion => "Completion list",
            Self::Picker => "Picker",
            Self::Approval => "Approval question",
            Self::Aside => "Answer sidebar",
            Self::Question => "Owner question",
            Self::ForceStop => "Force-stop question",
            Self::Agents => "Agents",
            Self::Diff => "Diff",
            Self::Cost => "Cost",
            Self::Usage => "Usage",
            Self::Sessions => "Sessions",
        }
    }

    pub(crate) fn from_id(id: &str) -> Option<Self> {
        [
            Self::Prompt,
            Self::Transcript,
            Self::Browse,
            Self::Completion,
            Self::Picker,
            Self::Approval,
            Self::Aside,
            Self::Question,
            Self::ForceStop,
            Self::Agents,
            Self::Diff,
            Self::Cost,
            Self::Usage,
            Self::Sessions,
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
    /// give one a meaning, and the list of sessions while nothing is searched in it.
    pub(crate) fn binds_characters(self) -> bool {
        matches!(
            self,
            Self::Browse
                | Self::Picker
                | Self::Aside
                | Self::ForceStop
                | Self::Agents
                | Self::Diff
                | Self::Cost
                | Self::Usage
                | Self::Sessions
        )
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
    WordLeft, Prompt, "word_left", "Word left", ["alt+left", "ctrl+left", "alt+b"], false;
    WordRight, Prompt, "word_right", "Word right", ["alt+right", "ctrl+right", "alt+f"], false;
    LineStart, Prompt, "line_start", "Start of line", ["home", "ctrl+a"], false;
    LineEnd, Prompt, "line_end", "End of line", ["end"], false;
    DeleteBackward, Prompt, "delete_backward", "Delete backward", ["backspace"], false;
    DeleteForward, Prompt, "delete_forward", "Delete forward", ["delete"], false;
    DeleteWord, Prompt, "delete_word", "Delete word", ["ctrl+w", "alt+backspace", "ctrl+backspace"], false;
    DeleteToEnd, Prompt, "delete_to_end", "Delete to the end of the line", ["ctrl+k"], false;
    Undo, Prompt, "undo", "Undo", ["ctrl+/", "ctrl+_", "ctrl+7"], false;
    Edit, Prompt, "edit", "Edit in editor", ["ctrl+e"], false;
    AttachClipboard, Prompt, "attach_clipboard", "Attach clipboard image", ["ctrl+v"], false;
    CyclePermissions, Prompt, "cycle_permissions", "Next permission mode", ["ctrl+p"], false;
    Dictate, Prompt, "dictate", "Dictate", ["ctrl+t"], false;
    Sessions, Prompt, "sessions", "Sessions", ["ctrl+g"], false;
    SearchPrompts, Prompt, "search_prompts", "Earlier prompts", ["ctrl+r"], false;
    Spelling, Prompt, "spelling", "Spelling", ["ctrl+s"], false;
    AnswerAgent, Prompt, "answer_agent", "Answer what waits for you", ["ctrl+y"], false;
    Suspend, Prompt, "suspend", "Go back to the shell until fg", ["ctrl+z"], false;
    Interrupt, Prompt, "interrupt", "Interrupt", ["ctrl+c"], true;
    Cancel, Prompt, "cancel", "Cancel", ["esc"], true;
    EditFirstQueued, Prompt, "edit_first_queued", "Edit next waiting message", ["alt+up"], false;
    EditLastQueued, Prompt, "edit_last_queued", "Edit newest waiting message", ["alt+down"], false;
    ClearQueue, Prompt, "clear_queue", "Drop waiting messages", ["ctrl+x"], false;
    Browse, Transcript, "browse", "Browse the conversation", ["ctrl+o"], false;
    ScrollHalfPageUp, Transcript, "scroll_half_page_up", "Scroll half page up", ["shift+up", "ctrl+u"], false;
    ScrollHalfPageDown, Transcript, "scroll_half_page_down", "Scroll half page down", ["shift+down", "ctrl+d"], false;
    ScrollLineUp, Transcript, "scroll_line_up", "Scroll line up", ["ctrl+shift+up"], false;
    ScrollLineDown, Transcript, "scroll_line_down", "Scroll line down", ["ctrl+shift+down"], false;
    PageUp, Transcript, "page_up", "Page up", ["pageup", "ctrl+b"], false;
    PageDown, Transcript, "page_down", "Page down", ["pagedown", "ctrl+f"], false;
    Top, Transcript, "top", "Jump to top", ["ctrl+home"], false;
    Follow, Transcript, "follow", "Follow newest", ["ctrl+end"], false;
    BrowsePrevious, Browse, "previous", "Previous item", ["up", "k"], false;
    BrowseNext, Browse, "next", "Next item", ["down", "j"], false;
    BrowsePreviousMessage, Browse, "previous_message", "Your previous message", ["shift+up"], false;
    BrowseNextMessage, Browse, "next_message", "Your next message", ["shift+down"], false;
    BrowseToggle, Browse, "toggle", "Open or close", ["enter", "ctrl+o"], false;
    BrowseOpen, Browse, "open", "Open, or go into it", ["right", "l"], false;
    BrowseClose, Browse, "close", "Close, or go out of it", ["left", "h"], false;
    BrowseCopy, Browse, "copy", "Copy", ["c"], false;
    BrowseFind, Browse, "find", "Find", ["/"], false;
    BrowseNextMatch, Browse, "next_match", "Next match", ["n"], false;
    BrowsePreviousMatch, Browse, "previous_match", "Previous match", ["N"], false;
    BrowseBack, Browse, "back", "Back to the prompt", ["esc"], true;
    CompletionPrevious, Completion, "previous", "Previous row", ["up", "shift+tab"], false;
    CompletionNext, Completion, "next", "Next row", ["down", "tab"], false;
    Complete, Completion, "complete", "Select row", ["enter"], false;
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
    AsideCancel, Aside, "cancel", "Close", ["esc"], true;
    AsideStop, Aside, "stop", "Stop the question, or close an answer", ["ctrl+c"], true;
    AsideClose, Aside, "close", "Alternate close", [], false;
    AsideCopy, Aside, "copy", "Copy the answer", ["c"], false;
    AsideInsert, Aside, "insert", "Put the answer in the prompt", ["p"], false;
    AsideRetry, Aside, "retry", "Ask again after a failure", ["r"], false;
    AsideScrollUp, Aside, "scroll_up", "Scroll up", ["up", "k"], false;
    AsideScrollDown, Aside, "scroll_down", "Scroll down", ["down", "j"], false;
    AsidePageUp, Aside, "page_up", "Page up", ["pageup"], false;
    AsidePageDown, Aside, "page_down", "Page down", ["pagedown", "space"], false;
    AsideTop, Aside, "top", "Jump to top", ["home"], false;
    AsideBottom, Aside, "bottom", "Jump to bottom", ["end"], false;
    QuestionSubmit, Question, "submit", "Submit answer", ["enter"], true;
    QuestionNewline, Question, "newline", "New line", ["shift+enter"], true;
    QuestionDecline, Question, "decline", "Decline question", ["esc"], true;
    QuestionRefuse, Question, "refuse", "Decline a question that waits", ["ctrl+x"], false;
    ForceStopConfirm, ForceStop, "confirm", "Force-stop jobs", ["enter"], true;
    ForceStopCancel, ForceStop, "cancel", "Cancel", ["esc", "ctrl+c"], true;
    AgentsPrevious, Agents, "previous", "Previous agent", ["up", "k"], false;
    AgentsNext, Agents, "next", "Next agent", ["down", "j"], false;
    AgentsOpen, Agents, "open", "Open agent", ["enter"], true;
    AgentsStop, Agents, "stop", "Stop agent", ["x"], false;
    AgentsClose, Agents, "close", "Close", ["esc", "ctrl+c"], true;
    DiffPrevious, Diff, "previous", "Previous row or line", ["up", "k"], false;
    DiffNext, Diff, "next", "Next row or line", ["down", "j"], false;
    DiffOpen, Diff, "open", "Open file", ["enter"], true;
    DiffNextView, Diff, "next_view", "Next view", ["tab"], false;
    DiffPreviousView, Diff, "previous_view", "Previous view", ["shift+tab"], false;
    DiffPreviousFile, Diff, "previous_file", "Previous file", ["left"], false;
    DiffNextFile, Diff, "next_file", "Next file", ["right"], false;
    DiffPreviousChange, Diff, "previous_change", "Previous change", ["["], false;
    DiffNextChange, Diff, "next_change", "Next change", ["]"], false;
    DiffFind, Diff, "find", "Find", ["/"], false;
    DiffSelect, Diff, "select", "Start or end a selection of lines", ["space"], false;
    DiffComment, Diff, "comment", "Comment on the line or selection", ["c"], false;
    DiffSend, Diff, "send", "Put the comments in the prompt", ["s"], false;
    DiffEdit, Diff, "edit", "Open the file in your editor", ["e"], false;
    DiffInspect, Diff, "inspect", "Show the command that changed the file", ["i"], false;
    DiffRefresh, Diff, "refresh", "Show the files as they are now", ["ctrl+r"], false;
    DiffClose, Diff, "close", "Close", ["esc", "ctrl+c"], true;

    CostPrevious, Cost, "previous", "Previous row", ["up", "k"], false;
    CostNext, Cost, "next", "Next row", ["down", "j"], false;
    CostOpen, Cost, "open", "Show details, then the steps in /inspect", ["enter"], true;
    CostNextView, Cost, "next_view", "Next view", ["tab"], false;
    CostPreviousView, Cost, "previous_view", "Previous view", ["shift+tab"], false;
    CostClose, Cost, "close", "Close", ["esc", "ctrl+c"], true;
    UsagePrevious, Usage, "previous", "Previous row", ["up", "k"], false;
    UsageNext, Usage, "next", "Next row", ["down", "j"], false;
    UsageOpen, Usage, "open", "Show the days of a model, the models of a day, or /cost", ["enter"], true;
    UsageNextScope, Usage, "next_scope", "Next of this session, this project, and all", ["tab"], false;
    UsagePreviousScope, Usage, "previous_scope", "Previous of these", ["shift+tab"], false;
    UsageShorter, Usage, "shorter", "Shorter period", ["left"], false;
    UsageLonger, Usage, "longer", "Longer period", ["right"], false;
    UsageClose, Usage, "close", "Close", ["esc", "ctrl+c"], true;
    SessionsPrevious, Sessions, "previous", "Previous session", ["up", "k"], false;
    SessionsNext, Sessions, "next", "Next session", ["down", "j"], false;
    SessionsOpen, Sessions, "open", "Open session", ["enter"], true;
    SessionsSearch, Sessions, "search", "Search", ["/"], false;
    SessionsPreview, Sessions, "preview", "Preview session", ["right"], false;
    SessionsNew, Sessions, "new", "New session", ["ctrl+n"], false;
    SessionsScope, Sessions, "scope", "This project or all, or folder", ["tab"], false;
    SessionsStop, Sessions, "stop", "Stop session", ["ctrl+x"], false;
    SessionsKeep, Sessions, "keep", "Keep its files, or stop that", [], false;
    SessionsExport, Sessions, "export", "Export as Markdown", [], false;
    SessionsArchive, Sessions, "archive", "Archive, or unarchive", [], false;
    SessionsDelete, Sessions, "delete", "Delete session", ["x"], false;
    SessionsMore, Sessions, "more", "More actions", ["ctrl+k"], false;
    SessionsClose, Sessions, "close", "Close", ["esc", "ctrl+c"], true;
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
        let written = text.trim();
        let text = written.to_lowercase();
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
                "" => return Err(format!("{text} has an empty part; write plus for +")),
                other => {
                    return Err(format!(
                        "{other} is not a modifier; use ctrl, alt, or shift"
                    ));
                }
            };
            if modifiers.contains(flag) {
                return Err(format!("{text} names a modifier twice"));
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
            "" => return Err(format!("{text} has no key; write plus for +")),
            _ => match function_key(name) {
                Some(number) => KeyCode::F(number),
                None => {
                    let mut chars = name.chars();
                    match (chars.next(), chars.next()) {
                        // A letter alone is the one it is written as: `N` is `Shift+n`.
                        (Some(ch), None) if modifiers.is_empty() => {
                            KeyCode::Char(written.chars().next().unwrap_or(ch))
                        }
                        (Some(ch), None) => KeyCode::Char(ch),
                        _ => return Err(format!("{name} is not a key this surface knows")),
                    }
                }
            },
        };
        if matches!(code, KeyCode::Char(_)) && modifiers.contains(KeyModifiers::SHIFT) {
            return Err(format!(
                "{text} holds shift with a character, which is the character's own case; \
                 write the character itself"
            ));
        }
        Ok(Self { code, modifiers })
    }

    /// The keypress it is.
    pub(crate) fn event(self) -> KeyEvent {
        match (self.code, self.modifiers) {
            // As terminals send it.
            (KeyCode::Tab, KeyModifiers::SHIFT) => KeyEvent::new(KeyCode::BackTab, self.modifiers),
            (code, modifiers) => KeyEvent::new(code, modifiers),
        }
    }

    /// The character that a key types in a field where nothing is bound to it.
    ///
    /// None with Ctrl held, and no letter with Alt held: that is a shortcut of some other
    /// program, and the letter would end up in the line without anyone meaning it. Alt
    /// writes signs on some keyboards, such as `@`, and those are typed.
    pub(crate) fn typed(event: &KeyEvent) -> Option<char> {
        let KeyCode::Char(ch) = event.code else {
            return None;
        };
        let held = event.modifiers;
        let is_shortcut = held.contains(KeyModifiers::CONTROL)
            || held.contains(KeyModifiers::ALT) && ch.is_ascii_alphabetic();
        (!is_shortcut).then_some(ch)
    }

    /// A character with nothing held that changes it: what typing is made of.
    pub(crate) fn is_typing(self) -> bool {
        matches!(self.code, KeyCode::Char(_))
            && !self
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
    }

    /// The key as an action of a page has it, when it can be one of those.
    pub(crate) fn page_key(self) -> Option<PageKey> {
        match (self.code, self.modifiers) {
            (KeyCode::Char(ch), KeyModifiers::NONE) => Some(PageKey::Letter(ch)),
            (KeyCode::Char(ch), KeyModifiers::CONTROL) => Some(PageKey::Ctrl(ch)),
            _ => None,
        }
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
    /// `Ctrl+Shift+Home` the `Ctrl+Home`; `Alt+Home` is `Home`.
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

    /// The key as it is taught: `Ctrl+O`, or `⌃O` where keys are named with symbols.
    pub(crate) fn spelled(self) -> String {
        self.caps().join("+")
    }

    /// `ch` held with Ctrl.
    pub(crate) fn ctrl(ch: char) -> Self {
        Self {
            code: KeyCode::Char(ch),
            modifiers: KeyModifiers::CONTROL,
        }
    }

    /// Whether a modifier is held with it.
    pub(crate) fn is_chord(self) -> bool {
        !self.modifiers.is_empty()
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

    /// What the status row draws, a string for each cap: `["Ctrl", "Shift", "Up"]`. Symbols
    /// are written against the key, so with those it is one: `["⌃O"]`.
    ///
    /// A key held with Shift is in words even then. Fonts for terminals draw `⇧` as a thin
    /// outline, bold or not, that looks broken beside the letters.
    pub(crate) fn caps(self) -> Vec<String> {
        let shifted = self.modifiers.contains(KeyModifiers::SHIFT);
        match SYMBOLS.load(Ordering::Relaxed) && !shifted {
            true => vec![self.in_symbols()],
            false => self.in_words(),
        }
    }

    /// The key that is drawn as `caps`, whichever way keys are named: a click on one is
    /// that key.
    pub(crate) fn drawn_as(caps: &[String]) -> Option<Self> {
        let drawn = caps.join("+");
        let mut key = drawn.as_str();
        let mut written = String::new();
        while let Some((symbol, name)) = SYMBOLS_OF
            .iter()
            .find(|(symbol, _)| key.starts_with(symbol))
        {
            written.push_str(name);
            key = &key[symbol.len()..];
        }
        Self::parse(&(written + key)).ok()
    }

    /// The modifiers as Apple's symbols, in Apple's order, and the key. The search of
    /// `/keybinds` finds a key by all of them, though `⇧` is never drawn.
    pub(crate) fn in_symbols(self) -> String {
        let held = [
            (KeyModifiers::CONTROL, "⌃"),
            (KeyModifiers::ALT, "⌥"),
            (KeyModifiers::SHIFT, "⇧"),
        ];
        let held = held
            .iter()
            .filter(|(held, _)| self.modifiers.contains(*held));
        held.map(|(_, symbol)| *symbol).collect::<String>() + &self.name()
    }

    /// A cap for each modifier, by its name, and one for the key.
    pub(crate) fn in_words(self) -> Vec<String> {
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
        caps.push(self.name());
        caps
    }

    /// The key alone, whatever is held with it.
    fn name(self) -> String {
        match self.code {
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
        }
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

/// How far a key scrolls whatever is in front, and which way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Scroll {
    pub(crate) up: bool,
    pub(crate) by: By,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum By {
    Line,
    HalfPage,
    Page,
    End,
}

impl Scroll {
    /// The rows that is in a box that shows `page` of them.
    pub(crate) fn rows(self, page: usize) -> usize {
        match self.by {
            By::Line => 1,
            By::HalfPage => (page / 2).max(1),
            By::Page => page.max(1),
            By::End => usize::MAX,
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

    /// Whether `event` runs something in `context`.
    pub(crate) fn runs(&self, context: Context, event: &KeyEvent) -> bool {
        self.find(&[context], Key::of(event)).is_some()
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
    /// nearest weaker form of it is (see [`Key::weaker`]): `Alt+Home` moves the
    /// cursor like `Home`, and `Ctrl+Alt+C` interrupts like `Ctrl+C`. Enter does
    /// not fall back, since each modifier held with it is a key of its own.
    pub(crate) fn focus(&self, event: &KeyEvent) -> Option<KeyAction> {
        self.find_weaker(
            &[Context::Prompt, Context::Transcript],
            Key::of(event),
            true,
        )
    }

    /// How a key that scrolls the transcript scrolls what is in front of it, so that one
    /// set of keys, as the person has them, scrolls everywhere.
    ///
    /// Exactly the key, and not one that is bound in `own`, the keys of what is in front.
    pub(crate) fn scroll(&self, event: &KeyEvent, own: Context) -> Option<Scroll> {
        let key = Key::of(event);
        if own != Context::Transcript && self.find(&[own], key).is_some() {
            return None;
        }
        let (up, by) = match self.find(&[Context::Transcript], key)? {
            KeyAction::ScrollLineUp => (true, By::Line),
            KeyAction::ScrollLineDown => (false, By::Line),
            KeyAction::ScrollHalfPageUp => (true, By::HalfPage),
            KeyAction::ScrollHalfPageDown => (false, By::HalfPage),
            KeyAction::PageUp => (true, By::Page),
            KeyAction::PageDown => (false, By::Page),
            KeyAction::Top => (true, By::End),
            KeyAction::Follow => (false, By::End),
            _ => return None,
        };
        Some(Scroll { up, by })
    }

    /// What a key does to the list of commands: exactly the key, because a list
    /// that took `Shift+Up` would take it from the transcript. `Esc` closes it and
    /// `Tab` moves through it however they are held.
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

    /// What a key does while the cursor is in the transcript: exactly the key, since the ones
    /// that scroll it are the same with something held. `Esc` goes back however it is held.
    pub(crate) fn browse(&self, event: &KeyEvent) -> Option<KeyAction> {
        self.exact_or_bare(Context::Browse, event, &[KeyCode::Esc])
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
                        | KeyAction::WordLeft
                        | KeyAction::WordRight
                        | KeyAction::LineStart
                        | KeyAction::LineEnd
                        | KeyAction::DeleteBackward
                        | KeyAction::DeleteForward
                        | KeyAction::DeleteWord
                        | KeyAction::DeleteToEnd
                        | KeyAction::Undo
                        | KeyAction::Interrupt
                )
            })
    }

    /// What a key does to the force-stop pop-up: it has nothing to type into, so
    /// what is held with a key is ignored when the key itself is bound.
    pub(crate) fn force_stop(&self, event: &KeyEvent) -> Option<KeyAction> {
        self.find_weaker(&[Context::ForceStop], Key::of(event), false)
    }

    /// What a key does to the list of agents, which has nothing to type into
    /// either.
    pub(crate) fn agents(&self, event: &KeyEvent) -> Option<KeyAction> {
        self.find_weaker(&[Context::Agents], Key::of(event), false)
    }

    /// What a key does to the changed files, which have nothing to type into except
    /// what is looked for, and that is read before this.
    pub(crate) fn diff(&self, event: &KeyEvent) -> Option<KeyAction> {
        self.find_weaker(&[Context::Diff], Key::of(event), false)
    }

    /// What a key does to what was spent, which has nothing to type into.
    pub(crate) fn cost(&self, event: &KeyEvent) -> Option<KeyAction> {
        self.find_weaker(&[Context::Cost], Key::of(event), false)
    }

    /// What a key does to what was used over time, which has nothing to type into.
    pub(crate) fn usage(&self, event: &KeyEvent) -> Option<KeyAction> {
        self.find_weaker(&[Context::Usage], Key::of(event), false)
    }

    /// What a key does to the list of sessions: exactly the key, since what is held
    /// with a letter or an arrow makes it another one. `Esc` goes back however it is held.
    pub(crate) fn sessions(&self, event: &KeyEvent) -> Option<KeyAction> {
        self.exact_or_bare(Context::Sessions, event, &[KeyCode::Esc])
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

    /// What a key does to the question asked before a session: what it does to an
    /// approval request, since this grants something too and can come up under a line
    /// being typed. No binding can give those keys a character. `Esc` and `Ctrl+C`
    /// decline, as they close a picker.
    pub(crate) fn startup(&self, event: &KeyEvent) -> Option<KeyAction> {
        self.picker(event)
            .filter(|action| *action == KeyAction::PickerCancel)
            .or_else(|| self.approval(event))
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
mod tests;
