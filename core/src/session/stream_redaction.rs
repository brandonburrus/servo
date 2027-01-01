//! What is shown of a reply and of a command's output while it still arrives, scrubbed.

use super::*;

/// Where a running command's live output is shown.
pub(super) enum TapTarget {
    Tool(CallId),
    Shell(CallId),
}

/// A running command's output, sent as it arrives and dropped with the command.
///
/// Both a model's tool call and a person's `!` command use this tap: the output
/// is redacted before it is shown, with the stream redactor that holds back a
/// tail that may still become a secret, so a secret split across two reads is
/// not shown by the read that completes it.
pub(super) struct RedactingTap<'a> {
    emitter: &'a Emitter,
    target: TapTarget,
    pass: Option<RedactionPass>,
    held: Mutex<StreamedField>,
}

impl<'a> RedactingTap<'a> {
    pub(super) fn tool(emitter: &'a Emitter, call_id: CallId, pass: Option<RedactionPass>) -> Self {
        Self::new(emitter, TapTarget::Tool(call_id), pass)
    }

    pub(super) fn shell(
        emitter: &'a Emitter,
        shell_id: CallId,
        pass: Option<RedactionPass>,
    ) -> Self {
        Self::new(emitter, TapTarget::Shell(shell_id), pass)
    }

    fn new(emitter: &'a Emitter, target: TapTarget, pass: Option<RedactionPass>) -> Self {
        Self {
            emitter,
            target,
            pass,
            held: Mutex::default(),
        }
    }

    fn show(&self, data: String) {
        match &self.target {
            TapTarget::Tool(call_id) => {
                self.emitter.transient(TransientPayload::ToolOutput {
                    call_id: call_id.clone(),
                    data,
                });
            }
            TapTarget::Shell(shell_id) => {
                self.emitter.transient(TransientPayload::ShellOutput {
                    shell_id: shell_id.clone(),
                    data,
                });
            }
        }
    }

    /// Show what the redactor was still holding back, now that nothing more comes.
    pub(super) fn finish(&self) {
        let Some(pass) = &self.pass else { return };
        let rest = self
            .held
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .finish(pass);
        if let Some(rest) = rest {
            self.show(rest);
        }
    }
}

impl OutputTap for RedactingTap<'_> {
    fn output(&self, data: &str) {
        let Some(pass) = &self.pass else {
            return self.show(data.to_owned());
        };
        let safe = self
            .held
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(data, pass);
        if let Some(safe) = safe {
            self.show(safe);
        }
    }
}

/// Cap on a fallback redactor's held text. A redactor that does not expose a
/// bounded stream has its partial field shown as a marker at this point and
/// the rest withheld, so a huge open construct cannot grow memory or leak.
const MAX_FALLBACK_HOLD: usize = 16 * 1024;

/// A streamed field with a redactor active: safe prefixes leave as they arrive
/// and the held-back tail is flushed when the stream ends.
#[derive(Default)]
struct StreamedField {
    pending: String,
    stream: Option<Box<dyn servo_agent_plugin_sdk::RedactionStream>>,
    withheld: bool,
}

impl StreamedField {
    fn has_pending(&self) -> bool {
        !self.pending.is_empty() || self.stream.as_ref().is_some_and(|stream| stream.holding())
    }

    pub(super) fn push(&mut self, fragment: &str, pass: &RedactionPass) -> Option<String> {
        if self.withheld {
            return None;
        }
        if self.stream.is_none() {
            self.stream = pass.streamer();
        }
        if let Some(stream) = self.stream.as_mut() {
            let emitted = stream.push(fragment);
            return (!emitted.is_empty()).then_some(emitted);
        }
        self.pending.push_str(fragment);
        let mut emitted = String::new();
        loop {
            let redaction = pass.stream(&self.pending);
            if redaction.consumed == 0 {
                break;
            }
            emitted.push_str(&redaction.text);
            // A plugin's redactor may stop inside a character, whose rest goes with it.
            let consumed = self.pending.ceil_char_boundary(redaction.consumed);
            self.pending.drain(..consumed);
            if self.pending.is_empty() {
                break;
            }
        }
        if !self.pending.is_empty() && self.pending.len() > MAX_FALLBACK_HOLD {
            self.pending.clear();
            self.withheld = true;
            if emitted.is_empty() {
                emitted.push_str("[redacted]");
            }
        }
        (!emitted.is_empty()).then_some(emitted)
    }

    pub(super) fn finish(&mut self, pass: &RedactionPass) -> Option<String> {
        if self.withheld {
            return None;
        }
        if let Some(stream) = self.stream.as_mut() {
            let text = stream.finish();
            return (!text.is_empty()).then_some(text);
        }
        if self.pending.is_empty() {
            return None;
        }
        let mut text = std::mem::take(&mut self.pending);
        pass.text(&mut text);
        (!text.is_empty()).then_some(text)
    }
}

/// One kind of prose on its way through the redactor.
///
/// Every block of the kind goes through one field, so a secret split across two
/// blocks is matched as it would be in one. The price is in the labels: words
/// held back at the end of a block are shown with the first words of the next,
/// under its number. The committed reply keeps every block's own words.
#[derive(Default)]
pub(super) struct StreamedProse {
    field: StreamedField,
    /// The block the newest piece named.
    block: Option<u32>,
    /// Provider data waiting to leave with the next words of that block.
    pub(super) opaque: Option<ProviderOpaque>,
    /// The numbered blocks shown so far.
    numbered: BTreeSet<u32>,
    /// What the field was given, for reading what comes late beside it.
    raw: String,
    /// What came after a tool call took over from words still held back.
    late: Option<String>,
}

/// Words and provider data ready to be shown.
type Shown = Option<(String, Option<ProviderOpaque>)>;

impl StreamedProse {
    /// Move to `block`, giving the provider data still waiting for the one being
    /// left: a signature shown under another block's number would be joined to it.
    /// Whether `block` is one the stream has already moved past.
    ///
    /// A consumer joins live pieces by their number, so showing more of an
    /// earlier block would put together words the redactor never saw side by
    /// side. The committed record has the rest of it, redacted whole.
    fn returns(&self, block: Option<u32>) -> bool {
        block != self.block && block.is_some_and(|number| self.numbered.contains(&number))
    }

    fn turn_to(&mut self, block: Option<u32>) -> Option<(Option<u32>, ProviderOpaque)> {
        if block == self.block {
            return None;
        }
        let left = self.opaque.take().map(|opaque| (self.block, opaque));
        self.block = block;
        self.numbered.extend(block);
        left
    }

    pub(super) fn push(
        &mut self,
        fragment: &str,
        opaque: Option<&ProviderOpaque>,
        pass: &RedactionPass,
    ) -> Shown {
        if let Some(opaque) = opaque {
            self.opaque = Some(opaque.clone());
        }
        if let Some(late) = &mut self.late {
            late.push_str(fragment);
            return self
                .opaque
                .take()
                .map(|opaque| (String::new(), Some(opaque)));
        }
        self.raw.push_str(fragment);
        if let Some(text) = self.field.push(fragment, pass) {
            return Some((text, self.opaque.take()));
        }
        if self.field.has_pending() {
            return None;
        }
        self.opaque
            .take()
            .map(|opaque| (String::new(), Some(opaque)))
    }

    /// Take a piece that nothing follows before [`finish`](Self::finish). A
    /// redactor with no stream of its own redacts the field whole there, so the
    /// cap on what it may hold mid-stream does not apply.
    fn push_last(
        &mut self,
        fragment: &str,
        opaque: Option<&ProviderOpaque>,
        pass: &RedactionPass,
    ) -> Shown {
        if self.late.is_some()
            || self.field.withheld
            || self.field.stream.is_some()
            || pass.streamer().is_some()
        {
            return self.push(fragment, opaque, pass);
        }
        if let Some(opaque) = opaque {
            self.opaque = Some(opaque.clone());
        }
        self.raw.push_str(fragment);
        self.field.pending.push_str(fragment);
        None
    }

    /// Show the words still held back, because a tool call follows them and is not
    /// to wait for the end of the reply. Any that come later are shown there.
    fn settle(&mut self, pass: &RedactionPass) -> Shown {
        if !self.field.has_pending() {
            return None;
        }
        let shown = self.finish(pass);
        self.field = StreamedField::default();
        self.late = Some(String::new());
        shown
    }

    pub(super) fn finish(&mut self, pass: &RedactionPass) -> Shown {
        let opaque = self.opaque.take();
        let text = match self.late.take() {
            Some(late) => self.beside_what_was_shown(&late, pass),
            None => self.field.finish(pass),
        };
        match text {
            Some(text) => Some((text, opaque)),
            None => opaque.map(|opaque| (String::new(), Some(opaque))),
        }
    }

    /// `late` as it is redacted right after the words before it. `None` where the two
    /// hold a secret between them, half of which was shown: the committed record has
    /// the rest, redacted whole.
    fn beside_what_was_shown(&self, late: &str, pass: &RedactionPass) -> Option<String> {
        if late.is_empty() {
            return None;
        }
        let mut shown = self.raw.clone();
        pass.text(&mut shown);
        let mut whole = format!("{}{late}", self.raw);
        pass.text(&mut whole);
        whole.strip_prefix(&shown).map(str::to_owned)
    }
}

/// The ordered live stream of a reply when a redactor is active.
///
/// Reasoning precedes answer text, and both precede tool calls. Text that arrives
/// while reasoning still holds buffered bytes is deferred, so redacting one field
/// never lets a later field overtake it on screen. A tool call lets go of what the two
/// hold instead, because its arguments can take minutes to write.
#[derive(Default)]
pub(super) struct StreamedReply {
    reasoning: StreamedProse,
    pub(super) text: StreamedProse,
    deferred_text: Vec<TextDelta>,
    pub(super) tool_calls: StreamedToolCalls,
}

impl StreamedReply {
    pub(super) fn push(
        &mut self,
        req_id: &ReqId,
        delta: &ModelDelta,
        pass: &RedactionPass,
    ) -> Vec<TransientPayload> {
        let mut events = Vec::new();
        match delta {
            ModelDelta::Reasoning(ReasoningDelta {
                text,
                block,
                opaque,
                ..
            }) => {
                if self.reasoning.returns(*block) {
                    if let Some(opaque) = opaque.clone() {
                        show_thought(req_id, *block, (String::new(), Some(opaque)), &mut events);
                    }
                } else {
                    if let Some((left, opaque)) = self.reasoning.turn_to(*block) {
                        show_thought(req_id, left, (String::new(), Some(opaque)), &mut events);
                    }
                    if let Some(shown) = self.reasoning.push(text, opaque.as_ref(), pass) {
                        show_thought(req_id, self.reasoning.block, shown, &mut events);
                    }
                }
                self.release_deferred_text(req_id, pass, &mut events);
            }
            ModelDelta::Text(delta) => {
                if self.reasoning.field.has_pending() {
                    self.deferred_text.push(delta.clone());
                } else {
                    self.push_text(req_id, delta, pass, &mut events);
                }
            }
            ModelDelta::ToolCall { .. } => {
                if let Some(shown) = self.reasoning.settle(pass) {
                    show_thought(req_id, self.reasoning.block, shown, &mut events);
                }
                self.release_deferred_text(req_id, pass, &mut events);
                if let Some(shown) = self.text.settle(pass) {
                    show_text(req_id, self.text.block, shown, &mut events);
                }
                events.extend(self.tool_calls.push(req_id, delta, pass));
            }
            ModelDelta::Served(_)
            | ModelDelta::Notice { .. }
            | ModelDelta::Usage(_)
            | ModelDelta::Finish { .. } => {}
            _ => {}
        }
        events
    }

    fn push_text(
        &mut self,
        req_id: &ReqId,
        delta: &TextDelta,
        pass: &RedactionPass,
        events: &mut Vec<TransientPayload>,
    ) {
        if self.text.returns(delta.block) {
            if let Some(opaque) = delta.opaque.clone() {
                show_text(req_id, delta.block, (String::new(), Some(opaque)), events);
            }
            return;
        }
        if let Some((left, opaque)) = self.text.turn_to(delta.block) {
            show_text(req_id, left, (String::new(), Some(opaque)), events);
        }
        if let Some(shown) = self.text.push(&delta.text, delta.opaque.as_ref(), pass) {
            show_text(req_id, self.text.block, shown, events);
        }
    }

    fn release_deferred_text(
        &mut self,
        req_id: &ReqId,
        pass: &RedactionPass,
        events: &mut Vec<TransientPayload>,
    ) {
        if self.reasoning.field.has_pending() {
            return;
        }
        for delta in std::mem::take(&mut self.deferred_text) {
            self.push_text(req_id, &delta, pass, events);
        }
    }

    pub(super) fn finish(&mut self, req_id: &ReqId, pass: &RedactionPass) -> Vec<TransientPayload> {
        let mut events = Vec::new();
        if let Some(shown) = self.reasoning.finish(pass) {
            show_thought(req_id, self.reasoning.block, shown, &mut events);
        }
        for delta in std::mem::take(&mut self.deferred_text) {
            if self.text.returns(delta.block) {
                continue;
            }
            if let Some((left, opaque)) = self.text.turn_to(delta.block) {
                show_text(req_id, left, (String::new(), Some(opaque)), &mut events);
            }
            if let Some(shown) = self
                .text
                .push_last(&delta.text, delta.opaque.as_ref(), pass)
            {
                show_text(req_id, self.text.block, shown, &mut events);
            }
        }
        if let Some(shown) = self.text.finish(pass) {
            show_text(req_id, self.text.block, shown, &mut events);
        }
        events
    }
}

fn show_thought(
    req_id: &ReqId,
    block: Option<u32>,
    (text, opaque): (String, Option<ProviderOpaque>),
    events: &mut Vec<TransientPayload>,
) {
    let delta = ReasoningDelta::new(text)
        .with_block(block)
        .with_opaque(opaque);
    events.extend(delta_event(req_id, &ModelDelta::Reasoning(delta)));
}

fn show_text(
    req_id: &ReqId,
    block: Option<u32>,
    (text, opaque): (String, Option<ProviderOpaque>),
    events: &mut Vec<TransientPayload>,
) {
    let delta = TextDelta::new(text).with_block(block).with_opaque(opaque);
    events.extend(delta_event(req_id, &ModelDelta::Text(delta)));
}

/// What of the tool calls streams while the redactor holds the arguments.
///
/// Arguments must be redacted as a whole document, so they stay buffered until
/// the attempt ends. The call's id and name carry no command content and can
/// still open the composing row at once, and a description written ahead of the
/// command follows as soon as it is whole, so the surface says what the call does
/// while its command arrives.
#[derive(Default)]
pub(super) struct StreamedToolCalls {
    seen: BTreeMap<u32, ToolCallMeta>,
    descriptions: BTreeMap<u32, StreamedDescription>,
}

type ToolCallMeta = (Option<CallId>, Option<String>, Option<ProviderOpaque>);

/// The start of a call's arguments, up to the end of a description that comes first.
pub(super) enum StreamedDescription {
    /// What was written so far of one that may still be coming.
    Writing(String),
    /// How much of the arguments it took, and how it was shown.
    Shown { len: usize, text: String },
    /// Something else came first.
    None,
}

impl StreamedDescription {
    /// Take in more of the arguments, and answer what can be shown once it can.
    pub(super) fn push(&mut self, fragment: &str, pass: &RedactionPass) -> Option<String> {
        let Self::Writing(raw) = self else {
            return None;
        };
        raw.push_str(fragment);
        match leading_description(raw) {
            Leading::Unfinished => None,
            Leading::Other => {
                *self = Self::None;
                None
            }
            Leading::Ends(len) => {
                // Closed, it is a document of its own, so it is redacted the way the
                // whole one will be.
                let mut text = format!("{}}}", &raw[..len]);
                pass.arguments(&mut text);
                // A notice about what was taken out would follow the brace.
                let shown = text.strip_suffix('}').map(str::to_owned);
                *self = match &shown {
                    Some(text) => Self::Shown {
                        len,
                        text: text.clone(),
                    },
                    None => Self::None,
                };
                shown
            }
        }
    }
}

/// Whether a call's arguments start with a description.
enum Leading {
    Unfinished,
    /// The offset right after its closing quote.
    Ends(usize),
    Other,
}

fn leading_description(raw: &str) -> Leading {
    let mut rest = raw;
    for token in ["{", "\"description\"", ":", "\""] {
        rest = rest.trim_start_matches([' ', '\t', '\n', '\r']);
        match rest.strip_prefix(token) {
            Some(after) => rest = after,
            None if token.starts_with(rest) => return Leading::Unfinished,
            None => return Leading::Other,
        }
    }
    let mut escaped = false;
    for (at, byte) in rest.bytes().enumerate() {
        match byte {
            _ if escaped => escaped = false,
            b'\\' => escaped = true,
            b'"' => return Leading::Ends(raw.len() - rest.len() + at + 1),
            _ => {}
        }
    }
    Leading::Unfinished
}

impl StreamedToolCalls {
    pub(super) fn push(
        &mut self,
        req_id: &ReqId,
        delta: &ModelDelta,
        pass: &RedactionPass,
    ) -> Option<TransientPayload> {
        let ModelDelta::ToolCall {
            index,
            id,
            name,
            arguments,
            opaque,
        } = delta
        else {
            return None;
        };
        let description = arguments.as_deref().and_then(|fragment| {
            self.descriptions
                .entry(*index)
                .or_insert_with(|| StreamedDescription::Writing(String::new()))
                .push(fragment, pass)
        });
        // A legacy decoder reports a cumulative name, so a name partway through
        // `https://user:secret@host` can look like arbitrary text until `@host`
        // makes the credential recognizable. Only the fixed supported tool name
        // streams live; every other name waits for the whole-field-redacted call.
        if name.as_deref().is_some_and(|name| name != BASH_TOOL_NAME) {
            return None;
        }
        let (prior_id, prior_name, prior_opaque) =
            self.seen.get(index).cloned().unwrap_or((None, None, None));
        let id = id.clone();
        let id_changed = id.is_some() && id != prior_id;
        let name = name.clone().map(|mut name| {
            pass.text(&mut name);
            name
        });
        let name_changed = name.is_some() && name != prior_name;
        let opaque_changed = opaque.is_some() && *opaque != prior_opaque;
        if !id_changed && !name_changed && !opaque_changed && description.is_none() {
            return None;
        }
        self.seen.insert(
            *index,
            (
                if id_changed { id.clone() } else { prior_id },
                if name_changed {
                    name.clone()
                } else {
                    prior_name
                },
                if opaque_changed {
                    opaque.clone()
                } else {
                    prior_opaque
                },
            ),
        );
        let metadata = ModelDelta::ToolCall {
            index: *index,
            id: if id_changed { id } else { None },
            name: if name_changed { name } else { None },
            arguments: description,
            opaque: if opaque_changed { opaque.clone() } else { None },
        };
        delta_event(req_id, &metadata)
    }

    /// The part of a call's arguments that has not been shown, redacted.
    fn rest(&self, index: u32, arguments: &str, pass: &RedactionPass) -> String {
        let mut whole = arguments.to_owned();
        pass.arguments(&mut whole);
        let Some(StreamedDescription::Shown { len, text }) = self.descriptions.get(&index) else {
            return whole;
        };
        if let Some(rest) = whole.strip_prefix(text.as_str()) {
            return rest.to_owned();
        }
        // Arguments that were cut off are redacted as text, which can come out
        // differently. What was shown stays, and what follows is read by itself.
        let mut rest = arguments.get(*len..).unwrap_or_default().to_owned();
        pass.text(&mut rest);
        rest
    }
}

/// The transient deltas for buffered tool calls, redacted as whole fields so a
/// secret split across provider chunks is matched before the frontend sees it.
pub(super) fn redacted_tool_call_events(
    req_id: &ReqId,
    reply: &Reply,
    streamed: &StreamedToolCalls,
    pass: &RedactionPass,
) -> Vec<TransientPayload> {
    let mut events = Vec::new();
    for (index, call) in &reply.calls {
        let mut name = call.name.clone();
        pass.optional(&mut name);
        let arguments = streamed.rest(*index, &call.arguments, pass);
        if name.is_none() && arguments.is_empty() {
            continue;
        }
        let delta = ModelDelta::ToolCall {
            index: *index,
            id: call.call_id.clone(),
            name,
            arguments: (!arguments.is_empty()).then_some(arguments),
            opaque: call.opaque.clone(),
        };
        if let Some(event) = delta_event(req_id, &delta) {
            events.push(event);
        }
    }
    events
}

/// The broadcast view of one delta, or `None` for a delta that carries no content
/// of its own: `finish` is the reply's, and the reply is what `model.response`
/// records.
pub(super) fn delta_event(req_id: &ReqId, delta: &ModelDelta) -> Option<TransientPayload> {
    let (block, reasoning, text, tool_call_delta, opaque) = match delta {
        // A delta that carries only structured entries has no thought to draw,
        // and an empty one is a blank row on a surface.
        ModelDelta::Reasoning(ReasoningDelta {
            text, opaque: None, ..
        }) if text.is_empty() => return None,
        ModelDelta::Reasoning(ReasoningDelta {
            text,
            block,
            opaque,
            ..
        }) => (*block, Some(text.clone()), None, None, opaque.clone()),
        // Who served the reply is a fact for the committed record, not something
        // a surface draws as it streams.
        ModelDelta::Served(_) | ModelDelta::Notice { .. } => return None,
        ModelDelta::Text(TextDelta {
            text,
            block,
            opaque,
            ..
        }) => (*block, None, Some(text.clone()), None, opaque.clone()),
        ModelDelta::ToolCall {
            index,
            id,
            name,
            arguments,
            opaque,
        } => (
            None,
            None,
            None,
            Some(ToolCallDelta::new(
                *index,
                id.clone(),
                name.clone(),
                arguments.clone(),
            )),
            opaque.clone(),
        ),
        ModelDelta::Usage(_) | ModelDelta::Finish { .. } => return None,
        _ => return None,
    };
    Some(TransientPayload::ModelDelta {
        req_id: req_id.clone(),
        block,
        reasoning,
        text,
        tool_call_delta,
        opaque,
    })
}
