//! A reply of the model, put together from its deltas.

use super::*;

/// One block of a reply as it is assembled from deltas.
#[derive(Clone, Debug)]
pub(super) enum ReplyBlock {
    Reasoning {
        number: Option<u32>,
        text: String,
        opaque: Option<ProviderOpaque>,
    },
    Text {
        number: Option<u32>,
        text: String,
        opaque: Option<ProviderOpaque>,
    },
    ToolCall {
        index: u32,
    },
}

/// What the model said, assembled from its deltas.
///
/// Blocks stay in the order the provider emitted them, so a thought that follows
/// text or a call that precedes a later thought is sent back the same way.
#[derive(Clone, Debug)]
pub(super) struct Reply {
    pub(super) req_id: ReqId,
    pub(super) blocks: Vec<ReplyBlock>,
    /// The field the reasoning arrived in, when all of it came from somewhere
    /// other than `reasoning_content`.
    pub(super) reasoning_field: Option<ReasoningField>,
    /// The structured entries that came with the reasoning, in arrival order.
    pub(super) reasoning_details: Option<Vec<serde_json::Value>>,
    /// Who the endpoint said served the reply. Event-only: it never reaches the
    /// transcript or the parsed-reply blob.
    pub(super) served: Option<servo_agent_plugin_sdk::ServedBy>,
    pub(super) calls: BTreeMap<u32, PartialCall>,
    pub(super) finish: Option<FinishReason>,
    pub(super) usage: Usage,
    /// How many context edits the request it answers carried.
    pub(super) context_edits: usize,
    pub(super) latency_ms: u64,
    /// How long it reasoned before it produced anything. Measured once, at the
    /// first thought, so the number says what the wait was rather than what the
    /// whole round cost.
    pub(super) thought_ms: Option<u64>,
}

impl Default for Reply {
    fn default() -> Self {
        Self {
            req_id: ReqId::from("req_unknown"),
            blocks: Vec::new(),
            reasoning_field: None,
            reasoning_details: None,
            served: None,
            calls: BTreeMap::new(),
            finish: None,
            usage: Usage::default(),
            context_edits: 0,
            latency_ms: 0,
            thought_ms: None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct PartialCall {
    pub(super) call_id: Option<CallId>,
    pub(super) name: Option<String>,
    pub(super) arguments: String,
    pub(super) opaque: Option<ProviderOpaque>,
}

/// Assigns each streamed call an index no other call holds.
///
/// The wire index identifies a call only among an endpoint's own stream. An
/// endpoint that sends every parallel call whole with index 0 or no index
/// would merge them, so a non-empty id that differs from the call holding the
/// index opens a new slot; fragments without an id keep writing the latest
/// call for their index.
#[derive(Default)]
pub(super) struct ToolCallSlots {
    entries: Vec<StreamedCallSlot>,
    used: BTreeSet<u32>,
}

struct StreamedCallSlot {
    source: u32,
    id: Option<CallId>,
    index: u32,
}

impl ToolCallSlots {
    pub(super) fn admit(&mut self, delta: ModelDelta) -> ModelDelta {
        let ModelDelta::ToolCall {
            index: source,
            id,
            name,
            arguments,
            opaque,
        } = delta
        else {
            return delta;
        };
        let id = id.filter(|id| !id.as_str().is_empty());
        let found = match &id {
            Some(wanted) => self
                .entries
                .iter()
                .position(|slot| slot.id.as_ref() == Some(wanted))
                .or_else(|| {
                    self.entries
                        .iter()
                        .rposition(|slot| slot.source == source && slot.id.is_none())
                }),
            None => self.entries.iter().rposition(|slot| slot.source == source),
        };
        let index = match found {
            Some(at) => {
                let slot = &mut self.entries[at];
                if slot.id.is_none() {
                    slot.id.clone_from(&id);
                }
                slot.source = source;
                slot.index
            }
            None => {
                let index = if self.used.insert(source) {
                    source
                } else {
                    let mut candidate = self
                        .used
                        .iter()
                        .next_back()
                        .map_or(0, |max| max.saturating_add(1));
                    while !self.used.insert(candidate) {
                        // Wraps, because an endpoint can use the last index there is.
                        candidate = candidate.wrapping_add(1);
                    }
                    candidate
                };
                self.entries.push(StreamedCallSlot {
                    source,
                    id: id.clone(),
                    index,
                });
                index
            }
        };
        ModelDelta::ToolCall {
            index,
            id,
            name,
            arguments,
            opaque,
        }
    }
}

impl Reply {
    /// Whether nothing of it arrived.
    pub(super) fn is_empty(&self) -> bool {
        self.blocks.is_empty() && self.calls.is_empty()
    }

    pub(super) fn apply(&mut self, delta: ModelDelta) {
        match delta {
            ModelDelta::Reasoning(ReasoningDelta {
                text,
                block,
                opaque,
                details,
                field,
                ..
            }) => {
                // Marked only when every fragment carried the mark: one fragment
                // of `reasoning_content` makes the whole thought that.
                if !text.is_empty() {
                    let first = !self.blocks.iter().any(|block| {
                        matches!(block, ReplyBlock::Reasoning { text, .. } if !text.is_empty())
                    });
                    self.reasoning_field = if first {
                        field
                    } else {
                        self.reasoning_field.and(field)
                    };
                }
                if let Some(details) = details {
                    crate::reasoning_details::append(
                        self.reasoning_details.get_or_insert_with(Vec::new),
                        details,
                    );
                }
                // Entries alone make no block: with no text and nothing opaque
                // there is no thought to draw or send back.
                if text.is_empty() && opaque.is_none() {
                    return;
                }
                if let Some(ReplyBlock::Reasoning {
                    text: last,
                    opaque: last_opaque,
                    ..
                }) = self.joined(block, true)
                {
                    last.push_str(&text);
                    if opaque.is_some() {
                        *last_opaque = opaque;
                    }
                } else {
                    self.blocks.push(ReplyBlock::Reasoning {
                        number: block,
                        text,
                        opaque,
                    });
                }
            }
            ModelDelta::Served(served) => self.served = Some(served),
            ModelDelta::Text(TextDelta {
                text,
                block,
                opaque,
                ..
            }) => {
                if let Some(ReplyBlock::Text {
                    text: last,
                    opaque: last_opaque,
                    ..
                }) = self.joined(block, false)
                {
                    last.push_str(&text);
                    if opaque.is_some() {
                        *last_opaque = opaque;
                    }
                } else {
                    self.blocks.push(ReplyBlock::Text {
                        number: block,
                        text,
                        opaque,
                    });
                }
            }
            ModelDelta::ToolCall {
                index,
                id,
                name,
                arguments,
                opaque,
            } => {
                if !self.blocks.iter().any(
                    |block| matches!(block, ReplyBlock::ToolCall { index: other } if *other == index),
                ) {
                    self.blocks.push(ReplyBlock::ToolCall { index });
                }
                let call = self.calls.entry(index).or_default();
                if let Some(id) = id {
                    call.call_id = Some(id);
                }
                if let Some(name) = name {
                    call.name = Some(name);
                }
                if let Some(arguments) = arguments {
                    call.arguments.push_str(&arguments);
                }
                if opaque.is_some() {
                    call.opaque = opaque;
                }
            }
            ModelDelta::Finish {
                finish_reason,
                usage,
            } => {
                self.finish = Some(finish_reason);
                self.usage = usage;
            }
            _ => {}
        }
    }

    /// The block a piece joins: the one of its kind with its number, wherever
    /// that is, or with no number the newest block when it is of that kind.
    fn joined(&mut self, number: Option<u32>, thought: bool) -> Option<&mut ReplyBlock> {
        let fits = |block: &ReplyBlock| match block {
            ReplyBlock::Reasoning { number: own, .. } => {
                thought && number.is_none_or(|number| *own == Some(number))
            }
            ReplyBlock::Text { number: own, .. } => {
                !thought && number.is_none_or(|number| *own == Some(number))
            }
            ReplyBlock::ToolCall { .. } => false,
        };
        match number {
            Some(_) => self.blocks.iter_mut().rev().find(|block| fits(block)),
            None => self.blocks.last_mut().filter(|block| fits(block)),
        }
    }

    /// The blocks in the order the model produced them.
    pub(super) fn blocks(&self) -> Vec<AssistantBlock> {
        self.blocks
            .iter()
            .filter_map(|block| match block {
                ReplyBlock::Reasoning { text, opaque, .. } => {
                    Some(AssistantBlock::reasoning(text.clone(), opaque.clone()))
                }
                ReplyBlock::Text { text, opaque, .. } => Some(AssistantBlock::Text(
                    TextBlock::new(text.clone()).with_opaque(opaque.clone()),
                )),
                ReplyBlock::ToolCall { index } => self.calls.get(index).map(|call| {
                    AssistantBlock::tool_call(
                        ToolCall::new(
                            call.call_id
                                .clone()
                                .unwrap_or_else(|| CallId::from("call_unknown")),
                            call.name.clone().unwrap_or_default(),
                            call.arguments.clone(),
                        )
                        .with_opaque(call.opaque.clone()),
                    )
                }),
            })
            .collect()
    }

    /// The answer text, without thoughts or calls.
    pub(super) fn text(&self) -> String {
        self.blocks
            .iter()
            .filter_map(|block| match block {
                ReplyBlock::Text { text, .. } => Some(text.as_str()),
                ReplyBlock::Reasoning { .. } | ReplyBlock::ToolCall { .. } => None,
            })
            .collect()
    }

    /// The calls in the order the model made them. A call that arrived without an
    /// id still counts, so the transcript keeps one result per call.
    pub(super) fn calls(&self) -> Vec<ToolCall> {
        self.blocks
            .iter()
            .filter_map(|block| match block {
                ReplyBlock::ToolCall { index } => self.calls.get(index).map(|call| {
                    ToolCall::new(
                        call.call_id
                            .clone()
                            .unwrap_or_else(|| CallId::from("call_unknown")),
                        call.name.clone().unwrap_or_default(),
                        call.arguments.clone(),
                    )
                    .with_opaque(call.opaque.clone())
                }),
                ReplyBlock::Reasoning { .. } | ReplyBlock::Text { .. } => None,
            })
            .collect()
    }
}
