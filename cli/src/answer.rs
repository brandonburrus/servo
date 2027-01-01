//! `servo run --output-schema`: the schema an answer has to fit, and the check that
//! it does.
//!
//! The provider is asked to enforce the schema, and the answer is checked here all
//! the same, because a gateway can accept a schema and ignore it.

use std::io::Read;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use boon::{CompileError, Compiler, SchemaIndex, Schemas, UrlLoader, ValidationError};
use serde_json::{Map, Value};
use servo_agent_plugin_sdk::protocol::AnswerError;

use crate::args::Fail;

/// The address the schema is compiled under, which a relative `$ref` resolves
/// against. It names nothing that could be fetched.
const LOCATION: &str = "servo:///output-schema.json";

/// As many reasons as an answer is refused with. One wrong field in a long list is
/// the same mistake each time, and the first few say it.
const MOST_ERRORS: usize = 20;

/// As much of one reason as is kept: some quote the value they are about, which can
/// be as long as the answer.
const LONGEST_ERROR: usize = 300;

/// As many bytes as a schema may have. The check goes one step down the stack for each
/// reference it follows, so this bounds how deep a schema alone can take it.
const LARGEST_SCHEMA: usize = 256 * 1024;

/// What the check has for a stack, which is more than such a schema takes.
const CHECK_STACK: usize = 256 * 1024 * 1024;

/// As long as a check may take. A recursive schema with alternatives can take twice as
/// long for each level of an answer that fits it.
const LONGEST_CHECK: Duration = Duration::from_secs(10);

/// As deep as an answer may nest. `run.result` holds it some levels down, and a log is
/// read with a limit of 128.
const DEEPEST_ANSWER: usize = 64;

/// Where the schema comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SchemaSource {
    File(PathBuf),
    Stdin,
}

/// A schema that compiled, with the check it became.
pub(crate) struct AnswerSchema {
    schema: Map<String, Value>,
    compiled: Arc<Schemas>,
    root: SchemaIndex,
}

/// Answers every reference out of the schema with a refusal. The default loader reads
/// any file a `$ref` names.
struct NoLoader;

impl UrlLoader for NoLoader {
    fn load(&self, _: &str) -> Result<Value, Box<dyn std::error::Error>> {
        Err("a schema has to be one document".into())
    }
}

impl AnswerSchema {
    pub(crate) fn read(source: &SchemaSource) -> Result<Self, Fail> {
        let (name, bytes) = match source {
            SchemaSource::File(path) => (
                path.display().to_string(),
                std::fs::File::open(path).and_then(bounded),
            ),
            SchemaSource::Stdin => ("the schema on stdin".to_owned(), bounded(std::io::stdin())),
        };
        let bytes = bytes.map_err(|error| {
            Fail::new(
                format!("{name} could not be read: {error}"),
                "--output-schema takes the path of a JSON Schema file, or - for stdin",
            )
        })?;
        Self::parse(&name, &bytes)
    }

    fn parse(name: &str, text: &[u8]) -> Result<Self, Fail> {
        const HINT: &str = "--output-schema takes a JSON Schema, such as \
                            {\"type\": \"object\", \"properties\": {}}";
        if text.len() > LARGEST_SCHEMA {
            return Err(Fail::new(
                format!("{name} is larger than {} KiB", LARGEST_SCHEMA / 1024),
                HINT,
            ));
        }
        let value: Value = serde_json::from_slice(text)
            .map_err(|error| Fail::new(format!("{name} is not JSON: {error}"), HINT))?;
        let Value::Object(schema) = value else {
            return Err(Fail::new(format!("{name} is not a JSON object"), HINT));
        };
        Self::compile(name, schema)
    }

    /// The `schema` that a run recorded.
    pub(crate) fn of(schema: Map<String, Value>) -> Result<Self, Fail> {
        Self::compile("the schema of this run", schema)
    }

    fn compile(name: &str, schema: Map<String, Value>) -> Result<Self, Fail> {
        let mut compiler = Compiler::new();
        compiler.use_loader(Box::new(NoLoader));
        // Newer drafts read `format` as a remark. Whoever wrote one here means it.
        compiler.enable_format_assertions();
        let mut compiled = Schemas::new();
        compiler
            .add_resource(LOCATION, Value::Object(schema.clone()))
            .map_err(|error| unusable(name, &error))?;
        let root = compiler
            .compile(LOCATION, &mut compiled)
            .map_err(|error| unusable(name, &error))?;
        Ok(Self {
            schema,
            compiled: Arc::new(compiled),
            root,
        })
    }

    /// The schema as it was written, for the request.
    pub(crate) fn schema(&self) -> &Map<String, Value> {
        &self.schema
    }

    /// The value `answer` holds, or why it does not fit.
    pub(crate) fn check(&self, answer: &str) -> Result<Value, Vec<AnswerError>> {
        let whole = |why: String| vec![AnswerError::new("", why)];
        if answer.trim().is_empty() {
            return Err(whole("the model gave no answer".to_owned()));
        }
        let value: Value =
            serde_json::from_str(answer).map_err(|error| whole(format!("not JSON: {error}")))?;
        if deeper_than(&value, DEEPEST_ANSWER) {
            return Err(whole(format!("it nests more than {DEEPEST_ANSWER} levels")));
        }
        self.fits(value)
    }

    /// `value` when it fits, or why it does not.
    pub(crate) fn fits(&self, value: Value) -> Result<Value, Vec<AnswerError>> {
        self.validated(value, LONGEST_CHECK).unwrap_or_else(|| {
            let why = "it could not be checked in time".to_owned();
            Err(vec![AnswerError::new("", why)])
        })
    }

    /// `value` when it fits, or why it does not. `None` when that takes longer than
    /// `limit`. The thread it ran on then goes on until the process ends.
    fn validated(&self, value: Value, limit: Duration) -> Option<Result<Value, Vec<AnswerError>>> {
        let (compiled, root) = (Arc::clone(&self.compiled), self.root);
        let (done, finished) = mpsc::channel();
        std::thread::Builder::new()
            .stack_size(CHECK_STACK)
            .spawn(move || {
                let mut errors = Vec::new();
                if let Err(error) = compiled.validate(&value, root) {
                    collect(&error, &mut errors);
                }
                // Nobody is left to hear one that took too long.
                let _ = done.send(if errors.is_empty() {
                    Ok(value)
                } else {
                    Err(errors)
                });
            })
            .ok()?;
        finished.recv_timeout(limit).ok()
    }
}

/// What `source` holds, or one byte more than a schema may have of something longer.
fn bounded(source: impl Read) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    source
        .take(LARGEST_SCHEMA as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Whether `value` nests more than `levels` deep.
fn deeper_than(value: &Value, levels: usize) -> bool {
    let mut inner: Box<dyn Iterator<Item = &Value>> = match value {
        Value::Array(items) => Box::new(items.iter()),
        Value::Object(fields) => Box::new(fields.values()),
        _ => return false,
    };
    levels == 0 || inner.any(|value| deeper_than(value, levels - 1))
}

fn unusable(name: &str, error: &CompileError) -> Fail {
    match error {
        CompileError::LoadUrlError { url, .. } => Fail::new(
            format!("{name} refers to {url}, which Servo does not load"),
            "put what it refers to under $defs in the same schema",
        ),
        CompileError::ValidationError { src, .. } => {
            let mut errors = Vec::new();
            collect(src, &mut errors);
            let reasons: Vec<String> = errors.iter().map(AnswerError::to_string).collect();
            Fail::new(
                format!("{name} is not a valid JSON Schema: {}", reasons.join("; ")),
                "correct the schema, then run it again",
            )
        }
        error => Fail::new(
            format!("{name} cannot be used: {error}"),
            "correct the schema, then run it again",
        ),
    }
}

/// The innermost reasons of `error`: what is above them only says that something
/// below did not fit.
fn collect(error: &ValidationError<'_, '_>, into: &mut Vec<AnswerError>) {
    if into.len() == MOST_ERRORS {
        return;
    }
    if error.causes.is_empty() {
        let cut = |text: String| match text.char_indices().nth(LONGEST_ERROR) {
            Some((end, _)) => format!("{}...", &text[..end]),
            None => text,
        };
        // The keys in a path are the model's words too.
        into.push(AnswerError::new(
            cut(error.instance_location.to_string()),
            cut(error.kind.to_string()),
        ));
    }
    for cause in &error.causes {
        collect(cause, into);
    }
}

#[cfg(test)]
mod tests;
