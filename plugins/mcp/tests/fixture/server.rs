//! A real MCP server for tests, written once with rmcp's server half.
//!
//! The `mcp_fixture` example serves it over stdio, so integration tests drive a real
//! child process, and the crate's unit tests serve it over an in-process pipe. Both
//! speak the real protocol, so a test never exercises a hand-written imitation of one.
//!
//! Every tool exists to give one behavior of the plugin something to observe:
//!
//! | Tool | What it gives the plugin |
//! |---|---|
//! | `echo` | a string argument coming back as text |
//! | `add` | integer arguments converted from flags |
//! | `fail` | a tool-level error (`isError`) |
//! | `structured` | a result with `structuredContent` and no text |
//! | `image` | a binary block, which the command elides |
//! | `env` | the server's own environment, to prove env and secret resolution |
//! | `slow` | a call that takes `ms`, to prove calls overlap |
//! | `grow` | a new tool and `notifications/tools/list_changed` |
//! | `die` | a server that goes away mid-call |
//! | `sleeper` | a grandchild in the server's process group |
//! | `cwd`, `pid` | where, and in which process, the server runs |
//! | `elicit` | a form or URL question asked through MRTR, answered back as JSON |
//!
//! One that is [offering](Fixture::offering) has these too:
//!
//! | Prompt or resource | What it gives the plugin |
//! |---|---|
//! | `review` | a prompt with an argument that is needed and one that is not |
//! | `greet me` | a prompt with no arguments, whose name cannot be typed as it is |
//! | `guide://money` | a resource with a title and Markdown |
//! | `guide://logo` | a resource that is an image |
//! | `api://{name}` | an address with a place to fill in, with suggestions |
//!
//! One that is [viewing](Fixture::viewing) has pages for its tools:
//!
//! | Tool or page | What it gives the plugin |
//! |---|---|
//! | `list_errors` | a tool that brings a page |
//! | `broken_view` | one whose page is not there |
//! | `resolve` | a tool that only a page may call |
//! | `inspect` | a tool that only the model may call |
//! | `ui://errors` | a page that needs a site |
//!
//! `ask`, `again`, `sample`, `hush`, and `many` are callable without being listed: they exercise protocol
//! responses and a hundred-tool listing without changing the server tools the
//! user-facing help scenarios count.
#![allow(dead_code)]

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, CompleteRequestParams, CompleteResult,
    CompletionInfo, ContentBlock, ElicitRequest, ElicitRequestParams, GetPromptRequestParams,
    GetPromptResponse, GetPromptResult, Implementation, InputRequest, InputRequests,
    InputRequiredResult, ListPromptsResult, ListResourceTemplatesResult, ListResourcesResult,
    ListToolsResult, PaginatedRequestParams, Prompt, PromptArgument, PromptMessage,
    ProtocolVersion, ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult, Resource,
    ResourceContents, ResourceTemplate, Role, ServerCapabilities, ServerConfig, SubscriptionFilter,
    Tool, ToolAnnotations,
};
use rmcp::service::{RequestContext, RoleServer, SubscriptionContext};
use rmcp::{ErrorData, ServerHandler};
use serde_json::{Map, Value, json};

/// A PNG file of one pixel.
pub(crate) const PIXEL: [u8; 67] = [
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x00, 0x00, 0x00, 0x00, 0x3a, 0x7e, 0x9b,
    0x55, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x60, 0x00, 0x00, 0x00,
    0x02, 0x00, 0x01, 0x48, 0xaf, 0xa4, 0x71, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae,
    0x42, 0x60, 0x82,
];

/// What ends the streams that were opened to hear of changes.
const HUSH: u64 = u64::MAX;

/// What `die` does: a process exits, an in-process server hangs up its end.
pub(crate) type Die = Arc<dyn Fn() + Send + Sync>;

/// The tags each tool is listed with, by name. A tool that is not here has none.
pub(crate) type Tags = Arc<Mutex<BTreeMap<String, ToolAnnotations>>>;

/// The fixture server.
pub(crate) struct Fixture {
    /// Whether `grow` has run, so `grown` is listed.
    grown: Arc<AtomicBool>,
    /// While set, `tools/list` is never answered.
    stall: Arc<AtomicBool>,
    /// Whether `many` has run, so the hundred `bulk-*` tools are listed.
    many: AtomicBool,
    tags: Tags,
    /// A JSON file with more of them, read again for every `tools/list`.
    tag_file: Option<PathBuf>,
    /// Whether it has prompts and resources besides its tools.
    offers: bool,
    /// Whether some tools bring pages.
    views: bool,
    die: Die,
    /// Set off by a change, for the streams that were opened to hear of one.
    changed: tokio::sync::watch::Sender<u64>,
    /// How long it says that its tools hold, in milliseconds.
    ttl_ms: Option<u64>,
    instructions: Option<String>,
    /// The one protocol version that it speaks, when that is not every one.
    speaks: Option<ProtocolVersion>,
}

impl Fixture {
    /// A fixture that is gone, as far as its client can tell, once `die` is called.
    pub(crate) fn new(die: Die) -> Self {
        Self::sharing(Arc::default(), die)
    }

    /// A fixture whose `grow` state is shared, so a reconnection finds the tool the
    /// last connection grew.
    pub(crate) fn sharing(grown: Arc<AtomicBool>, die: Die) -> Self {
        Self {
            grown,
            stall: Arc::default(),
            many: AtomicBool::new(false),
            tags: Tags::default(),
            tag_file: None,
            offers: false,
            views: false,
            die,
            changed: tokio::sync::watch::Sender::new(0),
            ttl_ms: None,
            instructions: None,
            speaks: None,
        }
    }

    /// A fixture that tells of no change to its tools, and says how long they hold.
    pub(crate) fn holding(mut self, ttl_ms: Option<u64>) -> Self {
        self.ttl_ms = ttl_ms;
        self
    }

    /// A fixture that is as old as `version`, and knows no other.
    pub(crate) fn speaking(mut self, version: ProtocolVersion) -> Self {
        self.speaks = Some(version);
        self
    }

    /// A fixture that says how to use it.
    pub(crate) fn instructing(mut self, instructions: Option<String>) -> Self {
        self.instructions = instructions;
        self
    }

    /// Say that the lists changed: to an older client unasked, and to one of 2026-07-28 only on
    /// the streams that it opened.
    async fn announce(&self, context: &RequestContext<RoleServer>) -> Result<(), ErrorData> {
        let failed = |error: String| ErrorData::internal_error(error, None);
        if context
            .protocol_version()
            .is_none_or(|it| it.has_initialize())
        {
            if self.offers {
                let told = context.peer.notify_prompt_list_changed().await;
                told.map_err(|error| failed(error.to_string()))?;
            }
            let told = context.peer.notify_tool_list_changed().await;
            return told.map_err(|error| failed(error.to_string()));
        }
        self.changed
            .send_modify(|count| *count = count.wrapping_add(1));
        Ok(())
    }

    /// A fixture that does not answer `tools/list` while `stall` is set.
    pub(crate) fn stalling(mut self, stall: Arc<AtomicBool>) -> Self {
        self.stall = stall;
        self
    }

    /// A fixture that lists its tools with `tags`, and announces no change to them.
    pub(crate) fn tagging(mut self, tags: Tags) -> Self {
        self.tags = tags;
        self
    }

    /// A fixture that also lists its tools with the tags the JSON object in `file` has
    /// for them by name, so another process can change one while the server runs.
    pub(crate) fn tagging_from(mut self, file: Option<PathBuf>) -> Self {
        self.tag_file = file;
        self
    }

    /// A fixture that has prompts and resources when `offers` says so.
    pub(crate) fn offering(mut self, offers: bool) -> Self {
        self.offers = offers;
        self
    }

    /// A fixture with tools that bring pages, when `views` says so.
    pub(crate) fn viewing(mut self, views: bool) -> Self {
        self.views = views;
        self
    }

    /// The tools it lists right now.
    pub(crate) fn tools(&self) -> Vec<Tool> {
        let mut tools = vec![
            tool(
                "echo",
                "Return the text it is given.\nA second line the listing does not show.",
                json!({
                    "type": "object",
                    "properties": { "text": { "type": "string", "description": "What to return." } },
                    "required": ["text"]
                }),
            ),
            tool(
                "add",
                "Add two integers.",
                json!({
                    "type": "object",
                    "properties": { "a": { "type": "integer" }, "b": { "type": "integer" } },
                    "required": ["a", "b"]
                }),
            )
            .with_title("Integer addition"),
            tool("fail", "Report a tool-level error.", no_arguments()),
            tool(
                "structured",
                "Return structured content and no text.",
                no_arguments(),
            ),
            tool("image", "Return a binary block.", no_arguments()),
            tool(
                "env",
                "Return the value of an environment variable of the server.",
                json!({
                    "type": "object",
                    "properties": { "name": { "type": "string" } },
                    "required": ["name"]
                }),
            ),
            tool(
                "slow",
                "Take `ms` milliseconds to answer.",
                json!({
                    "type": "object",
                    "properties": { "ms": { "type": "integer" } },
                    "required": ["ms"]
                }),
            ),
            tool(
                "grow",
                "Add the tool `grown` and announce that the tool list changed.",
                no_arguments(),
            ),
            tool("die", "Go away without answering.", no_arguments()),
            tool(
                "sleeper",
                "Start a `sleep 300` in this server's process group and return its pid.",
                no_arguments(),
            ),
            tool(
                "cwd",
                "Return the server's working directory.",
                no_arguments(),
            ),
            tool("pid", "Return the server's process id.", no_arguments()),
            tool(
                "elicit",
                "Ask a form, URL, or empty question and return the answer as JSON.",
                json!({
                    "type": "object",
                    "properties": {
                        "kind": {
                            "type": "string",
                            "description": "form, url, or empty."
                        },
                        "message": {
                            "type": "string",
                            "description": "What to ask."
                        }
                    },
                    "required": ["kind"]
                }),
            ),
        ];
        if self.views {
            for (name, ui) in [
                ("list_errors", json!({ "resourceUri": "ui://errors" })),
                ("broken_view", json!({ "resourceUri": "ui://gone" })),
                ("resolve", json!({ "visibility": ["app"] })),
                ("inspect", json!({ "visibility": ["model"] })),
            ] {
                let mut tool = tool(name, "A tool of a page.", no_arguments());
                let meta = serde_json::from_value(json!({ "ui": ui }));
                tool.meta = Some(meta.expect("an object"));
                tools.push(tool);
            }
        }
        if self.grown.load(Ordering::SeqCst) {
            tools.push(tool(
                "grown",
                "A tool that appeared after `grow`.",
                no_arguments(),
            ));
        }
        if self.many.load(Ordering::SeqCst) {
            for index in 0..100 {
                let name = format!("bulk-{index:03}");
                tools.push(tool(
                    name,
                    "A tool in a hundred-tool listing.",
                    no_arguments(),
                ));
            }
        }
        let mut tags = self.tags.lock().expect("tags").clone();
        if let Some(file) = &self.tag_file {
            let text = std::fs::read_to_string(file).expect("the tag file");
            let more: BTreeMap<String, ToolAnnotations> =
                serde_json::from_str(&text).expect("tags by tool name");
            tags.extend(more);
        }
        for tool in &mut tools {
            tool.annotations = tags.remove(tool.name.as_ref());
        }
        tools
    }
}

fn tool(
    name: impl Into<Cow<'static, str>>,
    description: impl Into<Cow<'static, str>>,
    schema: Value,
) -> Tool {
    let Value::Object(schema) = schema else {
        unreachable!("every schema in this file is an object");
    };
    Tool::new(name, description, Arc::new(schema))
}

/// A question for the owner, as a prompt and a resource ask it.
fn who() -> InputRequiredResult {
    let params = ElicitRequestParams::FormElicitationParams {
        meta: None,
        message: "Who asks?".to_owned(),
        requested_schema: serde_json::from_value(no_arguments()).expect("a form"),
    };
    let request = InputRequest::Elicitation(ElicitRequest::new(params));
    InputRequiredResult::from_input_requests([("who".to_owned(), request)].into())
}

fn no_arguments() -> Value {
    json!({ "type": "object", "properties": {} })
}

fn text_result(text: impl Into<String>) -> CallToolResponse {
    CallToolResult::success(vec![ContentBlock::text(text)]).into()
}

fn string_argument<'a>(arguments: &'a Map<String, Value>, key: &str) -> Result<&'a str, ErrorData> {
    arguments.get(key).and_then(Value::as_str).ok_or_else(|| {
        ErrorData::invalid_params(format!("`{key}` is required and must be a string"), None)
    })
}

fn integer_argument(arguments: &Map<String, Value>, key: &str) -> Result<i64, ErrorData> {
    arguments.get(key).and_then(Value::as_i64).ok_or_else(|| {
        ErrorData::invalid_params(format!("`{key}` is required and must be an integer"), None)
    })
}

impl ServerHandler for Fixture {
    fn get_info(&self) -> ServerConfig {
        let mut capabilities = ServerCapabilities::builder()
            .enable_tools()
            .enable_tool_list_changed()
            .build();
        if self.ttl_ms.is_some() {
            capabilities.tools = Some(Default::default());
        }
        if self.offers {
            let offers = ServerCapabilities::builder()
                .enable_prompts()
                .enable_prompts_list_changed()
                .enable_resources()
                .enable_completions()
                .build();
            capabilities.prompts = offers.prompts;
            capabilities.resources = offers.resources;
            capabilities.completions = offers.completions;
        }
        let mut config = ServerConfig::new(capabilities)
            .with_server_info(Implementation::new("mcp-fixture", "0.0.0"));
        config.instructions = self.instructions.clone();
        if let Some(version) = &self.speaks {
            config.protocol_version = version.clone();
        }
        config
    }

    fn supported_protocol_versions(&self) -> Cow<'static, [ProtocolVersion]> {
        match &self.speaks {
            Some(version) => Cow::Owned(vec![version.clone()]),
            None => Cow::Borrowed(ProtocolVersion::KNOWN_VERSIONS),
        }
    }

    fn accepted_subscription_filter(
        &self,
        requested: &SubscriptionFilter,
    ) -> Option<SubscriptionFilter> {
        Some(requested.supported_by(&self.get_info().capabilities))
    }

    async fn listen(&self, context: SubscriptionContext) -> Result<(), ErrorData> {
        let mut changed = self.changed.subscribe();
        loop {
            tokio::select! {
                () = context.cancelled() => return Ok(()),
                told = changed.changed() => if told.is_err() { return Ok(()) },
            }
            if *changed.borrow() == HUSH {
                return Ok(());
            }
            let sink = context.sink();
            let _ = sink.notify_tool_list_changed().await;
            if self.offers {
                let _ = sink.notify_prompt_list_changed().await;
            }
        }
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        if self.stall.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        let mut listed = ListToolsResult::with_all_items(self.tools());
        listed.ttl_ms = self.ttl_ms;
        Ok(listed)
    }

    async fn list_prompts(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListPromptsResult, ErrorData> {
        let number = PromptArgument::new("number")
            .with_description("The pull request.")
            .with_required(true);
        let focus = PromptArgument::new("focus").with_description("What to look at most closely.");
        let mut prompts = vec![
            Prompt::new(
                "review",
                Some("Review a pull request against the guidelines."),
                Some(vec![number, focus]),
            ),
            Prompt::new("greet me", Some("Say hello."), None),
        ];
        if self.grown.load(Ordering::SeqCst) {
            prompts.push(Prompt::new("grown", None::<String>, None));
        }
        Ok(ListPromptsResult::with_all_items(prompts))
    }

    async fn get_prompt(
        &self,
        request: GetPromptRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<GetPromptResponse, ErrorData> {
        let arguments = request.arguments.unwrap_or_default();
        let text = match request.name.as_str() {
            "review" => {
                let number = string_argument(&arguments, "number")?;
                let focus = string_argument(&arguments, "focus").unwrap_or("everything");
                format!("Review pull request {number}. Look at {focus} most closely.")
            }
            "greet me" => "Say hello to me.".to_owned(),
            "ask me" => match request.input_responses {
                Some(answers) => answers["who"].to_string(),
                None => return Ok(who().into()),
            },
            other => {
                let problem = format!("unknown prompt `{other}`");
                return Err(ErrorData::invalid_params(problem, None));
            }
        };
        Ok(GetPromptResult::new(vec![PromptMessage::new_text(Role::User, text)]).into())
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, ErrorData> {
        let money = Resource::new("guide://money", "money")
            .with_title("Money and rounding")
            .with_description("How prices are stored and rounded.")
            .with_mime_type("text/markdown");
        let logo = Resource::new("guide://logo", "logo").with_mime_type("image/png");
        Ok(ListResourcesResult::with_all_items(vec![money, logo]))
    }

    async fn list_resource_templates(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourceTemplatesResult, ErrorData> {
        let page = ResourceTemplate::new("api://{name}", "page").with_title("Any API page");
        Ok(ListResourceTemplatesResult::with_all_items(vec![page]))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, ErrorData> {
        let uri = request.uri;
        if uri == "guide://ask-me" {
            return Ok(match request.input_responses {
                Some(answers) => {
                    let contents = ResourceContents::text(answers["who"].to_string(), &uri);
                    ReadResourceResult::new(vec![contents]).into()
                }
                None => who().into(),
            });
        }
        let contents = match uri.as_str() {
            "guide://money" => ResourceContents::text("# Money\n\nRound once, on the total.", &uri),
            "guide://logo" => {
                use base64::Engine as _;
                let data = base64::engine::general_purpose::STANDARD.encode(PIXEL);
                ResourceContents::blob(data, &uri).with_mime_type("image/png")
            }
            "ui://errors" if self.views => serde_json::from_value(json!({
                "uri": uri,
                "mimeType": "text/html;profile=mcp-app",
                "text": "<p>Errors, and hunter2",
                "_meta": { "ui": {
                    "prefersBorder": true,
                    "csp": { "connectDomains": ["https://errors.example"] },
                } },
            }))
            .expect("a resource"),
            _ => match uri.strip_prefix("api://") {
                Some(name) => ResourceContents::text(format!("The page of {name}."), &uri),
                None => {
                    let problem = format!("there is no resource {uri}");
                    return Err(ErrorData::resource_not_found(problem, None));
                }
            },
        };
        Ok(ReadResourceResult::new(vec![contents]).into())
    }

    async fn complete(
        &self,
        request: CompleteRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CompleteResult, ErrorData> {
        let values = ["orders", "order-lines", "customers"]
            .into_iter()
            .filter(|name| name.starts_with(&request.argument.value))
            .map(str::to_owned)
            .collect();
        let completion = CompletionInfo::new(values)
            .map_err(|problem| ErrorData::internal_error(problem, None))?;
        Ok(CompleteResult::new(completion))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let arguments = request.arguments.unwrap_or_default();
        match request.name.as_ref() {
            "echo" => Ok(text_result(string_argument(&arguments, "text")?)),
            "add" => {
                let sum = integer_argument(&arguments, "a")? + integer_argument(&arguments, "b")?;
                Ok(text_result(sum.to_string()))
            }
            "list_errors" | "broken_view" | "resolve" | "inspect" if self.views => {
                let said = Value::Object(arguments);
                let mut result = CallToolResult::success(vec![ContentBlock::text("3 errors")]);
                result.structured_content = Some(json!({ "said": said, "by": "hunter2" }));
                Ok(result.into())
            }
            "fail" => Ok(CallToolResult::error(vec![ContentBlock::text(
                "the fixture failed on purpose",
            )])
            .into()),
            "structured" => {
                let mut result = CallToolResult::default();
                result.structured_content = Some(json!({ "answer": 42 }));
                Ok(result.into())
            }
            "image" => {
                use base64::Engine as _;
                let data = base64::engine::general_purpose::STANDARD.encode(PIXEL);
                Ok(CallToolResult::success(vec![ContentBlock::image(data, "image/png")]).into())
            }
            "env" => {
                let name = string_argument(&arguments, "name")?;
                Ok(text_result(
                    std::env::var(name).unwrap_or_else(|_| "<unset>".to_owned()),
                ))
            }
            "ask" => {
                if let Some(answers) = &request.input_responses {
                    return Ok(text_result(answers["roots"].to_string()));
                }
                let requests: InputRequests = [(
                    "roots".to_owned(),
                    InputRequest::ListRoots(Default::default()),
                )]
                .into();
                Ok(CallToolResponse::InputRequired(
                    InputRequiredResult::from_input_requests(requests),
                ))
            }
            // Nothing is asked of the client but to come again, twice.
            "again" => match request.request_state.as_deref() {
                Some("2") => Ok(text_result("the third time")),
                state => {
                    let next = if state.is_none() { "1" } else { "2" };
                    Ok(InputRequiredResult::new(None, Some(next.to_owned())).into())
                }
            },
            "hush" => {
                self.changed.send_replace(HUSH);
                Ok(text_result("hushed"))
            }
            "sample" => {
                let request = json!({
                    "method": "sampling/createMessage",
                    "params": { "messages": [], "maxTokens": 1 }
                });
                let request: InputRequest = serde_json::from_value(request).expect("a request");
                let requests: InputRequests = [("sample".to_owned(), request)].into();
                Ok(InputRequiredResult::from_input_requests(requests).into())
            }
            "slow" => {
                let ms = integer_argument(&arguments, "ms")?;
                tokio::time::sleep(Duration::from_millis(ms.unsigned_abs())).await;
                Ok(text_result(format!("slept {ms}ms")))
            }
            "grow" => {
                self.grown.store(true, Ordering::SeqCst);
                self.announce(&context).await?;
                Ok(text_result("grown"))
            }
            "grown" if self.grown.load(Ordering::SeqCst) => {
                Ok(text_result("the tool that appeared"))
            }
            "many" => {
                self.many.store(true, Ordering::SeqCst);
                self.announce(&context).await?;
                Ok(text_result("many"))
            }
            name if name.starts_with("bulk-") => Ok(text_result(name.to_owned())),
            "die" => {
                (self.die)();
                // An in-process server only hangs up, so the call is simply never answered.
                std::future::pending().await
            }
            "sleeper" => {
                // The grandchild is left running on purpose: the test is whether stopping
                // the server stops it too. Its standard streams are closed so it holds
                // none of the server's pipes open.
                #[allow(clippy::zombie_processes)]
                let child = std::process::Command::new("sleep")
                    .arg("300")
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .map_err(|error| {
                        ErrorData::internal_error(format!("could not start sleep: {error}"), None)
                    })?;
                Ok(text_result(child.id().to_string()))
            }
            "cwd" => {
                let cwd = std::env::current_dir()
                    .map_err(|error| ErrorData::internal_error(error.to_string(), None))?;
                Ok(text_result(cwd.display().to_string()))
            }
            "pid" => Ok(text_result(std::process::id().to_string())),
            "elicit" => {
                if let Some(responses) = request.input_responses.as_ref() {
                    let answer = responses.get("answer").cloned().unwrap_or(Value::Null);
                    return Ok(text_result(answer.to_string()));
                }
                let kind = string_argument(&arguments, "kind")?;
                let message = arguments
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("Please answer");
                let params = match kind {
                    "form" => ElicitRequestParams::FormElicitationParams {
                        meta: None,
                        message: message.to_owned(),
                        requested_schema: serde_json::from_value(json!({
                            "type": "object",
                            "title": "Server question",
                            "properties": {
                                "name": {
                                    "type": "string",
                                    "title": "Name",
                                    "description": "Your name"
                                },
                                "color": {
                                    "type": "string",
                                    "title": "Color",
                                    "enum": ["red", "blue"]
                                }
                            },
                            "required": ["name"]
                        }))
                        .map_err(|error| {
                            ErrorData::internal_error(format!("bad schema: {error}"), None)
                        })?,
                    },
                    "url" => ElicitRequestParams::UrlElicitationParams {
                        meta: None,
                        message: message.to_owned(),
                        url: "https://example.com/login".to_owned(),
                        elicitation_id: String::new(),
                    },
                    "empty" => ElicitRequestParams::FormElicitationParams {
                        meta: None,
                        message: message.to_owned(),
                        requested_schema: serde_json::from_value(json!({
                            "type": "object",
                            "properties": {}
                        }))
                        .map_err(|error| {
                            ErrorData::internal_error(format!("bad schema: {error}"), None)
                        })?,
                    },
                    other => {
                        return Err(ErrorData::invalid_params(
                            format!("unknown elicitation kind `{other}`"),
                            None,
                        ));
                    }
                };
                let mut requests = BTreeMap::new();
                requests.insert(
                    "answer".to_owned(),
                    InputRequest::Elicitation(ElicitRequest::new(params)),
                );
                Ok(InputRequiredResult::new(Some(requests), Some(format!("state:{kind}"))).into())
            }
            other => Err(ErrorData::invalid_params(
                format!("unknown tool `{other}`"),
                None,
            )),
        }
    }
}
