//! The request knobs a model profile sends, and the tokens that declare which
//! ones an endpoint accepts.
//!
//! A knob is typed here rather than passed through as free-form JSON so a wrong
//! value is refused at load with its path, and so the encoder is handed a closed
//! set it can reason about. The one knob that is not a wire parameter is
//! `strict_tools`: it rewrites the tool schemas, so it rides the request's dialect
//! and not its `params`.

use serde_json::{Map, Value};

/// One request knob, as `capabilities.request_params` names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RequestParam {
    ToolChoice,
    ParallelToolCalls,
    ResponseFormat,
    StrictTools,
    MaxCompletionTokens,
    Seed,
}

impl RequestParam {
    /// Every knob, in the order an error lists them.
    pub const ALL: [Self; 6] = [
        Self::ToolChoice,
        Self::ParallelToolCalls,
        Self::ResponseFormat,
        Self::StrictTools,
        Self::MaxCompletionTokens,
        Self::Seed,
    ];

    /// The token a config writes.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ToolChoice => "tool_choice",
            Self::ParallelToolCalls => "parallel_tool_calls",
            Self::ResponseFormat => "response_format",
            Self::StrictTools => "strict_tools",
            Self::MaxCompletionTokens => "max_completion_tokens",
            Self::Seed => "seed",
        }
    }

    /// The knob a config token names.
    #[must_use]
    pub fn parse(token: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|param| param.as_str() == token)
    }

    /// Whether the knob only means something to a model that can call tools.
    #[must_use]
    pub fn needs_tool_calling(self) -> bool {
        matches!(
            self,
            Self::ToolChoice | Self::ParallelToolCalls | Self::StrictTools
        )
    }

    /// The tokens, comma separated, for an error that lists what is allowed.
    #[must_use]
    pub fn list() -> String {
        Self::ALL.map(Self::as_str).join(", ")
    }
}

/// How the model is told to pick a tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolChoice {
    Auto,
    None,
    Required,
}

impl ToolChoice {
    /// The tokens a config may use, in the order an error lists them.
    pub const TOKENS: [&'static str; 3] = ["auto", "none", "required"];

    /// The wire and config spelling.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::None => "none",
            Self::Required => "required",
        }
    }

    /// The choice a config token names.
    #[must_use]
    pub fn parse(token: &str) -> Option<Self> {
        [Self::Auto, Self::None, Self::Required]
            .into_iter()
            .find(|choice| choice.as_str() == token)
    }
}

/// The shape the model is asked to answer in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResponseFormat {
    Text,
    JsonObject,
    JsonSchema {
        name: String,
        schema: Map<String, Value>,
        strict: Option<bool>,
    },
}

impl ResponseFormat {
    /// The `response_format` object the endpoint reads.
    #[must_use]
    pub fn wire(&self) -> Value {
        match self {
            Self::Text => serde_json::json!({"type": "text"}),
            Self::JsonObject => serde_json::json!({"type": "json_object"}),
            Self::JsonSchema {
                name,
                schema,
                strict,
            } => {
                let mut inner = Map::new();
                inner.insert("name".to_owned(), Value::String(name.clone()));
                inner.insert("schema".to_owned(), Value::Object(schema.clone()));
                if let Some(strict) = strict {
                    inner.insert("strict".to_owned(), Value::Bool(*strict));
                }
                serde_json::json!({"type": "json_schema", "json_schema": inner})
            }
        }
    }
}

/// The knobs a model profile sends with every request to that model. Absent is
/// unset, and an unset knob sends nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RequestKnobs {
    pub tool_choice: Option<ToolChoice>,
    pub parallel_tool_calls: Option<bool>,
    pub response_format: Option<ResponseFormat>,
    pub strict_tools: Option<bool>,
    pub max_completion_tokens: Option<u64>,
    pub seed: Option<i64>,
}

impl RequestKnobs {
    /// The knobs that send something, in [`RequestParam::ALL`] order.
    ///
    /// `strict_tools: false` is the encoder's own default, so it sends nothing and
    /// is not a knob that can be refused.
    #[must_use]
    pub fn configured(&self) -> Vec<RequestParam> {
        [
            (RequestParam::ToolChoice, self.tool_choice.is_some()),
            (
                RequestParam::ParallelToolCalls,
                self.parallel_tool_calls.is_some(),
            ),
            (RequestParam::ResponseFormat, self.response_format.is_some()),
            (RequestParam::StrictTools, self.strict_tools == Some(true)),
            (
                RequestParam::MaxCompletionTokens,
                self.max_completion_tokens.is_some(),
            ),
            (RequestParam::Seed, self.seed.is_some()),
        ]
        .into_iter()
        .filter_map(|(param, set)| set.then_some(param))
        .collect()
    }

    /// The knobs that travel as request parameters, under their wire names.
    /// `strict_tools` is left out: it changes the tool schemas, not the body's
    /// top level.
    #[must_use]
    pub fn params(&self) -> Map<String, Value> {
        let mut params = Map::new();
        if let Some(choice) = self.tool_choice {
            params.insert("tool_choice".to_owned(), choice.as_str().into());
        }
        if let Some(parallel) = self.parallel_tool_calls {
            params.insert("parallel_tool_calls".to_owned(), parallel.into());
        }
        if let Some(format) = &self.response_format {
            params.insert("response_format".to_owned(), format.wire());
        }
        if let Some(limit) = self.max_completion_tokens {
            params.insert("max_completion_tokens".to_owned(), limit.into());
        }
        if let Some(seed) = self.seed {
            params.insert("seed".to_owned(), seed.into());
        }
        params
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn every_knob_round_trips_through_its_token_and_unknown_tokens_are_refused() {
        for param in RequestParam::ALL {
            assert_eq!(RequestParam::parse(param.as_str()), Some(param));
        }
        assert_eq!(RequestParam::parse("temperature"), None);
        assert_eq!(
            RequestParam::list(),
            "tool_choice, parallel_tool_calls, response_format, strict_tools, \
             max_completion_tokens, seed"
        );
    }

    #[test]
    fn only_the_tool_knobs_need_a_model_that_calls_tools() {
        let needing: Vec<_> = RequestParam::ALL
            .into_iter()
            .filter(|param| param.needs_tool_calling())
            .collect();
        assert_eq!(
            needing,
            [
                RequestParam::ToolChoice,
                RequestParam::ParallelToolCalls,
                RequestParam::StrictTools
            ]
        );
    }

    #[test]
    fn an_unset_profile_sends_nothing() {
        let knobs = RequestKnobs::default();
        assert!(knobs.configured().is_empty());
        assert!(knobs.params().is_empty());
    }

    #[test]
    fn each_knob_is_sent_under_its_wire_name() {
        let knobs = RequestKnobs {
            tool_choice: Some(ToolChoice::Required),
            parallel_tool_calls: Some(false),
            response_format: Some(ResponseFormat::JsonObject),
            strict_tools: Some(true),
            max_completion_tokens: Some(4096),
            seed: Some(-7),
        };

        assert_eq!(knobs.configured(), RequestParam::ALL);
        assert_eq!(
            Value::Object(knobs.params()),
            json!({
                "tool_choice": "required",
                "parallel_tool_calls": false,
                "response_format": {"type": "json_object"},
                "max_completion_tokens": 4096,
                "seed": -7
            }),
            "strict_tools is a dialect, not a body parameter"
        );
    }

    #[test]
    fn strict_tools_off_is_not_a_knob_and_a_schema_format_keeps_its_strictness() {
        let off = RequestKnobs {
            strict_tools: Some(false),
            ..RequestKnobs::default()
        };
        assert!(off.configured().is_empty());

        let schema = json!({"type": "object"});
        let with = ResponseFormat::JsonSchema {
            name: "answer".to_owned(),
            schema: schema.as_object().unwrap().clone(),
            strict: Some(true),
        };
        let without = ResponseFormat::JsonSchema {
            name: "answer".to_owned(),
            schema: schema.as_object().unwrap().clone(),
            strict: None,
        };
        assert_eq!(
            with.wire(),
            json!({"type": "json_schema", "json_schema": {
                "name": "answer", "schema": {"type": "object"}, "strict": true}})
        );
        assert!(without.wire()["json_schema"].get("strict").is_none());
        assert_eq!(ResponseFormat::Text.wire(), json!({"type": "text"}));
    }

    #[test]
    fn tool_choice_parses_its_three_tokens_only() {
        for token in ToolChoice::TOKENS {
            assert_eq!(ToolChoice::parse(token).unwrap().as_str(), token);
        }
        assert_eq!(ToolChoice::parse("Auto"), None);
        assert_eq!(ToolChoice::parse("function"), None);
    }
}
