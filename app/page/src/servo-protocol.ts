// Written by scripts/app-types.py from the schema of `servo rpc`. Do not edit.
//
// A newer Servo can say more than these types know: another word where NewerWord is,
// another form of a union, another field, and another method. So a `switch` over a form
// needs a `default`, which shows a block by its `text` and passes over the rest.

/** The version of the protocol, which an app names in `hello`. */
export const PROTOCOL = 1;

/** The blocks an event can have: `seq.place` stands at `seq` times this and `place`. */
export const BLOCK_PLACES = 4096;

/** The characters that nobody could see, as in Servo's `is_hidden`: from and to. */
export const HIDDEN_CHARACTERS: readonly (readonly [number, number])[] = [
  [0x0, 0x1f], [0x7f, 0xa0], [0xad, 0xad], [0x34f, 0x34f], [0x600, 0x605], [0x61c, 0x61c],
  [0x6dd, 0x6dd], [0x70f, 0x70f], [0x890, 0x891], [0x8e2, 0x8e2], [0x115f, 0x1160],
  [0x1680, 0x1680], [0x17b4, 0x17b5], [0x180b, 0x180f], [0x2000, 0x200f], [0x2028, 0x202f],
  [0x205f, 0x206f], [0x2800, 0x2800], [0x3000, 0x3000], [0x3164, 0x3164], [0xfe00, 0xfe0f],
  [0xfeff, 0xfeff], [0xffa0, 0xffa0], [0xfff0, 0xfffb], [0x110bd, 0x110bd], [0x110cd, 0x110cd],
  [0x13430, 0x1343f], [0x1bca0, 0x1bca3], [0x1d173, 0x1d17a], [0xe0000, 0xe0fff],
];

/** A word that is newer than this app: any string, with the known ones still offered. */
export type NewerWord = string & {};

export type JsonValue =
  | string
  | number
  | boolean
  | null
  | JsonValue[]
  | { [key: string]: JsonValue };

/** The parameters of every `session.*` message, in both directions. */
export interface InSession<T> {
  /** Which session, as `sessions.open` named it. */
  handle: string;
  params: T;
}

/** A message about one of a session's agents. */
export type ForAgent<T> = T & { agent: string };

/**
 * Do something on a page that is `ShowPage::open`. It is answered once the command has
 * done it, and the page takes no other act until then.
 */
export interface ActOnPage {
  /** The `PageAction::id`. */
  action: string;
  page_id: number;
  /**
   * The `BrowserRow::id` of each row it is done to. For an
   * action of the page it is the row the person was on, if any.
   */
  rows?: string[];
  /** What they wrote, on a page that has a box for it. */
  text?: string | null;
}

/** Whether the session is at work, since when, and how its last turn ended. */
export interface ActivityState {
  last_turn?: TurnEnd | null;
  phase: Phase;
  /**
   * Whether its work is over and anything is left in it. Absent for a host that does
   * not say.
   */
  standing?: Standing | null;
  /** When the turn that is running started, in milliseconds since the Unix epoch. */
  turn_started_at_ms?: number | null;
  /** The workflow that is running in it, when one is. */
  workflow?: RunningWorkflow | null;
}

/** Keep a prompt that the owner sent, so that every surface can bring it back. */
export interface AddPrompt {
  text: string;
}

/**
 * Write a provider to the owner's config in one step, and its key to the keychain. It is
 * not checked again.
 */
export interface AddProvider {
  /** The API, for one that is not built in. */
  api?: string | null;
  /** Where it is, when that is not what its preset says. */
  base_url?: string | null;
  /** The effort that model is asked for, when it is not left to the model. */
  default_effort?: string | null;
  /** The model that new sessions start on from now on. */
  default_model?: string | null;
  key?: SetupKey;
  /** What the config calls it. */
  name: string;
  /** The permission mode that new sessions start in from now on. */
  permissions?: PermissionMode | null;
  preset?: string | null;
  /** The model of it that reviews commands from now on. */
  reviewer?: string | null;
}

/**
 * Let a profile of the browser through the proxy, or change what it may reach.
 *
 * Without a server it is the profile of a project, whose pages load what they like from the
 * internet. With one it is that of a server of `session`, whose pages reach only what is in
 * `allow`.
 */
export interface AdmitBrowser {
  /**
   * Where an earlier `servo rpc` had the proxy. Chromium keeps the one that it was started
   * with, so the proxy starts there again.
   */
  address?: string | null;
  /**
   * The sites that it may reach, such as `fonts.example.com`, `*.example.com`, or
   * `localhost:3000`. For a project only those on this computer or in the local network count.
   */
  allow?: string[];
  /** The sites that it may not reach, whatever else says so. */
  deny?: string[];
  /** The ports of the session's jobs, which it reaches while that job listens there. */
  ports?: JobPort[];
  /** The root of the project. */
  project: string;
  /** A server of the session, such as `localhost:5173`. */
  server?: string | null;
  session?: SessionId | null;
}

/** One drawn `PromptAdornment`. */
export interface Adornment {
  id: string;
  order: number;
  slot: PromptAdornmentSlot;
  spans: PromptAdornmentSpan[];
  /** What waits for the owner until they open it. */
  waits?: Waiting | null;
}

/** The answer of a `BlockKind::Agent`. */
export interface AgentBlock {
  /** Its number, such as `2`. */
  agent: string;
  /** How it ended. */
  ended?: AgentState | null;
  /** What it is called. */
  label?: string | null;
  markdown: string;
  /** Its session. Absent for one that failed before it had any. */
  session?: SessionId | null;
  took_ms?: number | null;
}

/**
 * The session of an agent this client has open closed, and no more of its events or of the
 * changes to its blocks follow. An agent that is put back to work is opened again.
 */
export interface AgentClosed {
  agent: string;
}

/** The definition an agent was started from, as it read then. */
export interface AgentDefinition {
  name: string;
  /** The hash of the file's text. */
  sha256: Sha256Hex;
}

/** What an agent is and how far it has come. */
export interface AgentInfo {
  /** What it is doing now, in a few words. */
  activity?: string | null;
  /** The branch its worktree is on, when it has one. */
  branch?: string | null;
  /**
   * Millionths of a US dollar, by it and everything below it. Absent when a
   * model it asked has no known price.
   */
  cost_micros?: number | null;
  /** The definition it was started from. */
  definition?: string | null;
  /** How far below the top session it is. */
  depth: number;
  /** The effort it was started with, when one was named. */
  effort?: ReasoningEffort | null;
  /** When it last ended, in milliseconds since the Unix epoch. */
  ended_at_ms?: number | null;
  /** Whether the sandbox holds it to that. Always `true` unless `read_only`. */
  enforced: boolean;
  /** How the asking session names it: `3`, or `3.1` for an agent agent 3 started. */
  id: string;
  /** The short name listings show. */
  label: string;
  /** Its own limits. */
  limits?: SpendLimits;
  /** Its model, as `provider/model`, once it has a session. */
  model?: string | null;
  /** The program that it is, in place of a session. */
  program?: ProgramInfo | null;
  /** Whether it was started without write access to the project. */
  read_only: boolean;
  /** Why it failed, was limited, or was stopped, when there is a reason to give. */
  reason?: string | null;
  /** Model requests, by it and everything below it. */
  requests: number;
  /** Its session, once it has one. */
  session_id?: SessionId | null;
  /** When it was started, in milliseconds since the Unix epoch. */
  started_at_ms: number;
  state: AgentState;
  /** That step, as `Test#3`. */
  step?: string | null;
  /** What it was last told to do. */
  task: string;
  /** Input and output tokens, by it and everything below it. */
  tokens: number;
  /** The run of a workflow that it does a step of. */
  workflow?: RunOfWorkflow | null;
}

/** How many agents of a tree are working and how many wait for a slot. */
export interface AgentLoad {
  /** Agents waiting for a slot. */
  queued: number;
  /** Agents that have started and not ended, across the whole tree. */
  running: number;
}

/** A program that can be an agent. */
export type AgentProgram =
  /** A program that can be an agent. */
  | "claude-code"
  /** A program that can be an agent. */
  | "codex"
  | NewerWord;

/** What a message to an agent did. */
export type AgentSent =
  /** It was waiting for a slot, and the message joined its task. */
  | "queued"
  /** It is working, and reads the message before its next model request. */
  | "delivered"
  /** It had ended, and works again. */
  | "continued"
  | NewerWord;

/** Where an agent is in its life. */
export type AgentState =
  /** Waiting for a slot. */
  | "queued"
  /** Working, or waiting on work of its own. */
  | "running"
  /** Its last turn completed and nothing below it is live or unread. */
  | "finished"
  /** A turn ended on an error, or it could not be started. */
  | "failed"
  /** A limit stopped it. */
  | "limited"
  /** Its parent or the owner stopped it. */
  | "stopped"
  /** Servo exited while it worked. */
  | "interrupted"
  | NewerWord;

export interface AgentText {
  agent: DefinedAgent;
  /** Of the file as it was read, for `WriteAgent` and `DeleteAgent`. */
  hash: Sha256Hex;
  /** What it is told, as Markdown. */
  instructions: string;
}

/** What a message to an agent did. */
export interface AgentTold {
  delivery: AgentSent;
}

/**
 * A change to the blocks of an agent that this client has [open](ViewOpen).
 *
 * It is not `ForAgent`: a block can say something of another agent itself.
 */
export interface AgentViewed {
  /** As the session names it, which is `AgentInfo::id`. */
  agent: string;
  change: ViewChange;
}

/** The git worktree an agent works in. */
export interface AgentWorktree {
  /**
   * The source's `HEAD`, when `start` is a commit Servo made of the changes the
   * source had not committed. Absent when the agent started at `HEAD`.
   */
  base?: string | null;
  /**
   * The branch it is on. Servo removes a branch by this name and never by its
   * shape, so one the owner made is left alone.
   */
  branch: string;
  /**
   * Whether it belongs to a run of a plugin, whose agents and commands share it. None of
   * them removes it when it ends.
   */
  shared?: boolean;
  /** The checkout it was made from, as an absolute path to its root. */
  source: string;
  /** The commit its work starts after. */
  start: string;
}

export interface AgentWritten {
  /** Of the file as it is now. */
  hash: Sha256Hex;
  path: string;
}

/** The agents of the session. */
export interface AgentsState {
  /** Every agent below the session, ended ones too, each one's own right after it. */
  list: AgentInfo[];
  /** How busy the tree the session belongs to is. */
  load: AgentLoad;
}

/**
 * The owner lets a page load from `site`, for as long as the session exists. The page can send
 * there whatever it holds.
 */
export interface AllowCanvasSite {
  name: string;
  /** A whole host name, such as `cdn.jsdelivr.net`. */
  site: string;
}

/**
 * The owner says whether a view may reach its sites. A yes holds for all views of that server,
 * until one wants another site. A no holds for the session.
 */
export interface AllowMcpViewSites {
  id: string;
  is_allowed: boolean;
}

/** Why a line was let run. */
export interface Allowance {
  by: AllowedBy;
  /** The glob that covers it, for an entry or an answer for the session. */
  entry?: string | null;
  /** The mode the line was held against. */
  mode?: PermissionMode | null;
  /** The file that holds the entry or sets the mode, or `-c`. */
  source?: string | null;
}

/**
 * What let a line run.
 *
 * A line can hold commands that ran for different reasons. The last of these that holds for
 * one of them is what let the line run, since the ones before it would not have been enough.
 */
export type AllowedBy =
  /** It only reads, or changes nothing but the session. */
  | "read_only"
  /** An `allow` entry in config covers it. */
  | "entry"
  /** The owner allowed it for the session. */
  | "session"
  /** No entry decides it, and the mode lets it run. */
  | "mode"
  /** It only edits the project's own files, and the edit can be undone. */
  | "project_edit"
  /** The reviewer of the mode `auto` let it run. */
  | "reviewer"
  /** The owner was asked, and said yes. */
  | "owner"
  | NewerWord;

export interface AnswerApprovalId {
  approval_id: ApprovalId;
  decision: ApprovalDecision;
}

export interface AnswerQuestionId {
  question_id: QuestionId;
  reply: QuestionReply;
}

/**
 * `PermissionAnswer::Always` is a request here: the host writes the entries to
 * the owner's config before it answers. One it cannot write is allowed for the
 * session only, and a `WarnParams` says why.
 */
export interface AnswerAnswer {
  answer: PermissionAnswer;
  permission_id: PermissionId;
}

/** The owner's answer to a grant request. */
export interface AnswerDecision {
  decision: GrantDecision;
  grant_id: GrantId;
}

/** Answer the one request it names. A request that is not pending is refused. */
export type Answer =
  | AnswerApprovalId
  | AnswerQuestionId
  | AnswerAnswer
  | AnswerDecision;

/** The answer of a `BlockKind::Answer`, where the model reads it. */
export interface AnswerBlock {
  answer: string;
  msg_id: MsgId;
  /** What the question is called: its title, or how it begins. */
  name: string;
  question_id: QuestionId;
}

/** How the answer of a `SessionAnswer` ended. */
export type AnswerEnd =
  | "complete"
  | "refused"
  /** The model reached its output limit, so the end is missing. */
  | "cut_off"
  /** The model called a command in place of answering. It ran nothing. */
  | "called_command"
  /** There is no answer. Also what this build does not know. */
  | "failed"
  | NewerWord;

/** One reason an answer does not fit its schema. */
export interface AnswerError {
  message: string;
  /** Where in the answer, as a JSON Pointer. Empty for the whole of it. */
  path: string;
}

/** The checked answer of a run: its value, or why it does not fit. */
export interface AnswerResult {
  /** What the model said instead, when it does not fit: empty when it said nothing. */
  answer?: string | null;
  /** Why it does not fit. */
  errors?: AnswerError[];
  /** Whether the answer fits the schema. */
  valid: boolean;
  /** The answer, when it fits. An answer of `null` is one too. */
  value?: JsonValue;
}

/** Replies to what opening a session needed. */
export interface Answers {
  /** Whether to end a host that is too old to talk to. */
  stop_old?: boolean;
  trust?: TrustAnswer | null;
}

/**
 * What an endpoint's error body says went wrong, as far as it says.
 *
 * Every field is optional because endpoints disagree on which they send. The
 * endpoint's strings are kept as the endpoint wrote them, so a rule that keys on one
 * (`insufficient_quota`, `context_length_exceeded`) matches the endpoint's own
 * spelling rather than a servo-defined enum that would go stale.
 *
 * Non-exhaustive so a later field does not break a plugin that builds one.
 */
export interface ApiError {
  /** The error's `code`. */
  code?: string | null;
  /**
   * The kind of failure this is, in the words the log uses for every API.
   *
   * The provider states it, because only the provider can read its API's own
   * codes. Without it the log records `quota` or `context_length` where the
   * strings above say so, and `http_status` otherwise.
   */
  error_kind?: ErrorKind | null;
  /** The error's `type`. */
  kind?: string | null;
  /** The request parameter the error blames, when it names one. */
  param?: string | null;
}

/** Which app it is. */
export interface App {
  name: string;
  version: string;
}

/** The settings under `app` in the owner's config. */
export interface AppSettings {
  /** How much of a command shows by itself. */
  bash_verbosity: CommandLevel;
  /** The mode that a new session in the folder starts in, when its config can be read. */
  permission_mode?: PermissionMode | null;
  /** Whether finished work folds. */
  transcript_verbosity: TranscriptVerbosity;
}

/**
 * Have a config that was just changed apply, when the work that is running ends at the
 * latest.
 */
export interface Apply {
}

/** Who decided: the person asked, or the standing headless policy. */
export type ApprovalBy =
  /** Who decided: the person asked, or the standing headless policy. */
  | "user"
  /** Who decided: the person asked, or the standing headless policy. */
  | "policy"
  /** Who decided: the person asked, or the standing headless policy. */
  | "hook"
  | NewerWord;

export type ApprovalDecision =
  /** Rerun once with the offered capabilities. */
  | "allow_once"
  /** Rerun once with no sandbox. */
  | "allow_unsandboxed"
  /** Do not rerun. */
  | "deny"
  | NewerWord;

/**
 * Identifies one approval request, so an answer applies to that request
 * and no other.
 */
export type ApprovalId = string;

/** How a session with nobody to ask answers a request. */
export type ApprovalPolicy =
  /** Refuse every request. */
  | "never"
  /** Grant the narrow capabilities when they are on offer. Never unsandboxed. */
  | "always"
  | NewerWord;

/** Who answers a session's approval requests. */
export interface ApprovalReport {
  /** Whether a person is asked. When not, `headless` answers. */
  asks: boolean;
  /** The policy for runs with nobody to ask, child sessions included. */
  headless: ApprovalPolicy;
  /**
   * Hosts a headless `always` may grant network access to. Empty means no
   * host is auto-granted.
   */
  hosts: string[];
  /**
   * Absolute folders a headless `always` may grant writes under. Empty
   * means no write is auto-granted.
   */
  roots: string[];
}

/**
 * Install exactly what the owner has just seen and said yes to. Its servers and hooks run
 * outside the sandbox from the next session on.
 */
export interface ApprovePackage {
  /** Whether npm or Bun may fetch the packages in `PackageAbout::npm`. */
  install_packages?: boolean;
  seen: string;
  /** The variables of Servo's environment that it may read, of those it names. */
  variables?: string[];
}

/**
 * Archive a session with its agents, or bring it back. One that runs cannot be archived, and
 * going on in one brings it back.
 */
export interface ArchiveSession {
  archived: boolean;
  id: SessionId;
}

/**
 * Show something apart from the conversation until the person closes it.
 *
 * It comes once with neither `text` nor `error`, while the answer is out, and
 * again with one of them.
 */
export interface Aside {
  aside_id: number;
  error?: ErrorEnvelope | null;
  text?: string | null;
  title: string;
}

/** A session that starts to work with nobody looking at it. */
export interface AsideSession {
  session: NewSession;
  /** Its first message. */
  task: string;
}

/** Whether a run may do what it wants. The person is asked when nothing settles it. */
export interface AskForBrowser {
  run: number;
  wants: GrantRequest;
}

/** Ask something on a page that is `ShowPage::open`. */
export interface AskOnPage {
  page_id: number;
  /** Whether `PreviewAnswer` has something for what is typed. */
  previews?: boolean;
  question: PageQuestion;
}

/** The parameters of `METHOD_UI_ASK`. */
export interface AskParams {
  question: string;
  session_id: SessionId;
}

/** The result of `METHOD_UI_ASK`. */
export interface AskResult {
  answer: string;
}

/**
 * Have a copy of this session answer what the model of another session of the owner's asks,
 * as `SessionDriver::answer_other` does.
 *
 * The session goes on undisturbed and its model reads neither. It records
 * `session.asked`, and nothing of what the copy used, which the session that asks counts as
 * its own. Closing the connection stops the copy.
 */
export interface AskSession {
  /** Whether the answer to the call before was a command, so that this one is the last try. */
  again?: boolean;
  /**
   * What the session that asks may not read. A session that may read any of it refuses,
   * because its answer could quote that.
   */
  closed: ReadLimits;
  /** The session that asks. */
  from: SessionId;
  question: string;
  /** What that one is called. */
  title?: string | null;
}

/** The agent a permission question comes from. */
export interface AskingAgent {
  /** The folder the line runs in, as the one any link leads to. */
  dir?: string | null;
  /**
   * Its number as the session that records the question calls it, such as `2`, or
   * `2.1` for an agent of that one.
   */
  id: string;
  /** What it is called: a name and never a sentence, since a model chose it. */
  label: string;
  /**
   * The other program that it is. What it asks is its own question, about something that
   * Servo does not run.
   */
  program?: AgentProgram | null;
}

/**
 * The named shell a line in a permission question runs in. A variable an earlier
 * command left there can change what the line does, so the question names them.
 * Their values are not said, since they can be secrets.
 */
export interface AskingShell {
  /** The variables its earlier commands changed or removed. */
  changed?: string[];
  /** The folder the line runs in. */
  dir: string;
  name: string;
}

/**
 * The view of an MCP server that asks for a line, and not the model. A page can press its own
 * buttons, so nobody has to have pressed one.
 */
export interface AskingView {
  server: string;
  title: string;
}

export interface AssistantBlockText extends TextBlock {
  type: "text";
}

export interface AssistantBlockReasoning extends ReasoningBlock {
  type: "reasoning";
}

export interface AssistantBlockToolCall extends ToolCall {
  type: "tool_call";
}

/**
 * One ordered piece of an assistant message.
 *
 * The order is the provider's: a reasoning block may follow or precede text,
 * and a tool call sits where the provider emitted it. Each block carries the
 * provider metadata its dialect needs to return it on a later request.
 */
export type AssistantBlock =
  | AssistantBlockText
  | AssistantBlockReasoning
  | AssistantBlockToolCall;

/** Upload a file for a message that is sent later. */
export interface Attach {
  /** Base64 of the file. */
  data_b64: string;
  name: string;
}

/**
 * Read a file that the owner attaches to a message, from wherever they have it. What Servo
 * keeps from being read is refused, and so is what no message can carry.
 */
export interface AttachFile {
  /** The folder that the session works in, or that a new one would. */
  folder: string;
  /** The file: absolute, from `~/` on, or from `folder` on. */
  path: string;
}

/** A file that was sent with a message. */
export interface AttachedFile {
  /** Where its bytes are kept. */
  blob: BlobRef;
  media_type: string;
  name?: string | null;
}

/** Names a file a client uploaded and has not sent yet. */
export type AttachmentId = string;

/** How much waits. What is turned off has nothing that does. */
export interface Attention {
  /** Changes to memories that the owner has to approve. */
  memories: number;
  /** What reflection suggests for the project and the owner has not decided. */
  suggestions: number;
}

/** What auto-merge was turned on with. */
export interface AutoMergeFacts {
  /** What the model is woken for. */
  ci?: boolean;
  comments?: boolean;
  conflicts?: boolean;
  merges?: WhoMerges;
  /** The pull requests. None yet when the model is to open one first. */
  pulls?: number[];
}

/** What auto-merge does for a pull request, and has done. */
export interface AutoMergeOn {
  /** What its turns have cost since then, in millionths of a US dollar, and what they may. */
  cost_micros: number;
  cost_micros_most: number;
  /** Whether GitHub has it to merge. */
  merging?: boolean;
  /** Why it waits for the owner to have it go on. */
  paused?: string | null;
  /** How many pushes came of it since the owner last looked, and how many may. */
  pushes: number;
  pushes_most: number;
  settings: AutoMergeSettings;
  /** Whether a turn runs that Servo started for it. */
  working?: boolean;
}

/** A pull request whose branch the session worked on. */
export interface AutoMergePull {
  base: string;
  branch: string;
  checks: PullChecks;
  /** How many threads of review comments are open. */
  comments: number;
  /** Its newest commit, for `MergePull::head`. */
  head: string;
  number: number;
  /** What there is to it when auto-merge is on. */
  on?: AutoMergeOn | null;
  /** Whether nothing is in the way of a merge. */
  ready: boolean;
  /** What it waits for, or what Servo does about it, in a few words. */
  says: string;
  state: PullState;
  /** On one line. Whoever opened the pull request wrote it. */
  title: string;
  /** The page of it at the host of the repository. */
  url?: string | null;
}

/** What auto-merge does about a pull request. */
export interface AutoMergeSettings {
  /** Whether it is woken for failed checks. */
  ci: boolean;
  /** Whether it is woken for review comments. */
  comments: boolean;
  /** Whether the model is woken for conflicts, and for a branch that is out of date. */
  conflicts: boolean;
  merge: WhoMerges2;
  /** Whether it may answer them there, under the owner's name. */
  reply: boolean;
  /** Whether it may resolve those, in a turn that Servo started. */
  resolve: boolean;
}

/** Whether auto-merge is on now. */
export interface AutoMergeStarted {
  /**
   * What the owner has to agree to first, one sentence each. When there are some, nothing was
   * turned on.
   */
  asks?: string[];
}

/** How the session's pull requests stand. */
export interface AutoMergeStatus {
  /** What a pull request starts with, once the owner has chosen it. */
  defaults?: AutoMergeSettings | null;
  /**
   * Whether the model was asked to open a pull request and has not done so yet. It may still do
   * so when the turn for it is over.
   */
  opening?: boolean;
  /** Why GitHub can't be asked now. The rest is as it was before. */
  problem?: string | null;
  /** Drafts, then other open ones, then those that are merged or closed. */
  pulls: AutoMergePull[];
}

/** What became of a `CreateAutomation`. */
export interface AutomationCreated {
  name: string;
  /** When it runs, as a sentence without its full stop. Absent for one that is off. */
  says?: string | null;
  /** Why it is off, when it was to be on. */
  trouble?: string | null;
}

/** What runs came to in a day. */
export interface AutomationDay {
  /** In millionths of a dollar. */
  cost_micros: number;
  runs: number;
  tokens: number;
}

/** One automation whole. */
export interface AutomationDetail {
  /** When the owner turned on what they said yes to, as RFC 3339. */
  approved_at?: string | null;
  automation: OwnAutomation;
  /** When it starts and what it may do, in the words of the page that turns it on. */
  facts?: QuestionSection[];
  /** Where its file is. */
  file: string;
  /** Whether a change to it is saved that the owner has not turned on. */
  has_change?: boolean;
  /** What the workflow is given. */
  inputs?: { [key: string]: string };
  /** Absent when its file can't be read. */
  limits?: AutomationLimits | null;
  /** The last lines of its log, the newest first. */
  runs?: AutomationRan[];
  /** The scripts that look whether there is something for it, as they are saved. */
  scripts?: AutomationScript[];
  /** What a run is told to do. Empty for one that starts a workflow. */
  task?: string;
}

/** Something that an automation would start for. */
export interface AutomationFound {
  is_new: boolean;
  title: string;
}

/** What the runs of an automation may use. */
export interface AutomationLimits {
  /**
   * What one run may cost, in millionths of a dollar. Absent when its model has no known
   * price, and `tokens` holds it instead.
   */
  cost_micros?: number | null;
  /** The same for all of a day. */
  day_cost_micros?: number | null;
  day_runs: number;
  day_tokens?: number | null;
  /** How long one run may take, in milliseconds. */
  time_ms: number;
  tokens?: number | null;
}

/** The runs that ended meanwhile. Those that the owner started are not among them. */
export interface AutomationNews {
  ran: number;
  /** How many of them did not finish. */
  unfinished: number;
}

/** The run of an automation that a session is. */
export interface AutomationOf {
  /** The title of what it was for, when a check found something. */
  item?: string | null;
  /** Absent for a session that the owner started. */
  run?: AutomationRun | null;
}

/** What to ask the owner before an automation is on. */
export interface AutomationOffer {
  /** Names what the page shows, for `TurnOnAutomation` and `TestAutomation`. */
  digest: string;
  /** The hosts that its scripts reach now, and did not when the owner last said yes. */
  new_hosts?: string[];
  /** The whole automation, which begins with what is different. */
  page: QuestionPage;
}

/** How a run ended, or why none started. */
export type AutomationOutcome =
  | "completed"
  | "failed"
  /** A limit or somebody stopped it. */
  | "stopped"
  /** It did not start. */
  | "skipped"
  /** It did not start, because the runs before it did not help. */
  | "gave_up"
  /**
   * What was found was the work of an automation, or a model said that there is nothing to
   * do about it.
   */
  | "ignored"
  | NewerWord;

/** A run that ended, or one that did not start. */
export interface AutomationRan {
  /** When it began or was passed over, as RFC 3339. */
  at: string;
  /** In millionths of a dollar. */
  cost_micros: number;
  /** As RFC 3339. */
  ended_at?: string | null;
  /** The title of what it was for, when a check found something. */
  item?: string | null;
  outcome: AutomationOutcome;
  /** The first line of its answer, or why it stopped or did not start. */
  says?: string | null;
  session?: SessionId | null;
}

/** What a session is a run of, when an automation started it. */
export interface AutomationRun {
  /** The `id` of the item that started it. Absent for one that a time or a person started. */
  item?: string | null;
  name: string;
  /**
   * What kind of thing started it, in words that go on from "it was started by", such as
   * `a failed check on GitHub`.
   */
  trigger?: string | null;
}

/** A script of an automation. */
export interface AutomationScript {
  file: string;
  /** The language that it is in, such as `python`. */
  language: string;
  text: string;
}

export interface AutomationStartStarted {
  is: "started";
  session: SessionId;
}

/** A limit of the day is reached, which the owner can go past. */
export interface AutomationStartFull {
  is: "full";
  /** Which one, and what still holds. */
  why: string;
}

/** What became of `RunAutomation`. */
export type AutomationStart =
  | AutomationStartStarted
  | AutomationStartFull;

/** What a `TestAutomation` found. */
export interface AutomationTrial {
  /** The new ones first. */
  found: AutomationFound[];
  /** Whether it never looked before. What is there then starts nothing. */
  is_first?: boolean;
  /** What did not work, each with the end of what its script printed. */
  problems?: string[];
}

/** What starts an automation. One that has several has the first of them. */
export type AutomationTrigger =
  | "time"
  /** New commits on a branch. */
  | "git"
  /** Files that change. */
  | "files"
  /** A session that ends. */
  | "session"
  /** Something on GitHub. */
  | "github"
  /** What a script finds. */
  | "script"
  | NewerWord;

/** An automation is on. */
export interface AutomationTurnedOn {
  /** When it runs, as a sentence without its full stop. */
  says: string;
}

/** A run of an automation that has not ended. */
export interface AutomationWork {
  /** The title of what it is for, when a check found something. */
  item?: string | null;
  /** Whether all that is left of it waits for the owner. */
  needs_you?: boolean;
  /** Absent until its session is there. */
  session?: SessionId | null;
  /** As RFC 3339. */
  started_at: string;
}

/** A stretch of a file. */
export interface BlobPart {
  /** How many bytes the whole file has. */
  bytes: number;
  /** Base64 of this part alone. */
  data_b64: string;
  /** Where the rest starts. Absent at the end. */
  next?: number | null;
}

/**
 * Content address of a blob. The store writes each blob once, under its own
 * hash, so a reference resolves for as long as the session directory exists.
 */
export type BlobRef = string;

/** What the owner sent. */
export interface BlockUser extends UserBlock {
  kind: "user";
}

/** What came from somewhere else, such as an issue. It is not the owner speaking. */
export interface BlockOutside extends OutsideBlock {
  kind: "outside";
}

/** A skill that the model loaded. */
export interface BlockSkill extends SkillBlock {
  kind: "skill";
}

export interface BlockReply extends ReplyBlock {
  kind: "reply";
}

export interface BlockThought extends ThoughtBlock {
  kind: "thought";
}

/** A command that the model ran. */
export interface BlockCommand extends CommandBlock {
  kind: "command";
}

/** A command that the owner ran with `!`. */
export interface BlockShell extends CommandBlock {
  kind: "shell";
}

/** What an agent answered. */
export interface BlockAgent extends AgentBlock {
  kind: "agent";
}

/** What a hook had the model read. */
export interface BlockHook extends HookBlock {
  kind: "hook";
}

export interface BlockQuestion extends QuestionBlock {
  kind: "question";
}

/** What the owner answered to a question that waited while the model worked. */
export interface BlockAnswer extends AnswerBlock {
  kind: "answer";
}

export interface BlockPermission extends PermissionBlock {
  kind: "permission";
}

/** A question about a command that the sandbox stopped. */
export interface BlockSandbox extends SandboxBlock {
  kind: "sandbox";
}

/** A question whether a job may listen on a port of this computer. */
export interface BlockGrant extends GrantBlock {
  kind: "grant";
}

export interface BlockNote extends NoteBlock {
  kind: "note";
}

export interface BlockWarning extends WarningBlock {
  kind: "warning";
}

export interface BlockFailure extends FailureBlock {
  kind: "failure";
}

export interface BlockTurnEnd extends TurnEndBlock {
  kind: "turn_end";
}

/** A kind that this build does not know. `Block::text` says what it is. */
export interface BlockUnknown {
  kind: "unknown";
}

/** What every form of Block has. */
export interface BlockCommon {
  /** When it began, as the log has it. */
  at?: string | null;
  /** What it adds to the line that stands for folded blocks. */
  counts?: Counts;
  /** Whether it may be folded together with its neighbors that say so too. */
  folds?: boolean;
  id: BlockId;
  /** Where it stands. It never changes, and numbers can have gaps. */
  order: number;
  /** The events of the log that it was made from. */
  seq?: Seqs | null;
  state: BlockState;
  /** A plain line that says what it is, for a surface that does not know its kind. */
  text: string;
  /** The turn it is part of. Absent for what happened between turns. */
  turn?: TurnId | null;
}

/** One thing in the conversation. */
export type Block = BlockCommon & (
  | BlockUser
  | BlockOutside
  | BlockSkill
  | BlockReply
  | BlockThought
  | BlockCommand
  | BlockShell
  | BlockAgent
  | BlockHook
  | BlockQuestion
  | BlockAnswer
  | BlockPermission
  | BlockSandbox
  | BlockGrant
  | BlockNote
  | BlockWarning
  | BlockFailure
  | BlockTurnEnd
  | BlockUnknown
);

/** Which block it is: the seq of the event that starts it and its place, as <seq>.<place> */
export type BlockId = string;

/** Blocks that follow each other, oldest first. */
export interface BlockPage {
  blocks: Block[];
  /** Whether there are blocks after these. */
  newer?: boolean;
  /** Whether there are blocks before these. */
  older?: boolean;
  /**
   * How the plan of the session stands, when it has one that is open. Only the newest page
   * has it.
   */
  plan?: PlanFacts | null;
  /**
   * Blocks before these that still wait for the owner, oldest first. Only the newest page
   * has them.
   */
  waiting?: Block[];
}

/** The part of a block that something is added to. */
export type BlockPart =
  /** `markdown` of a reply or a thought. */
  | "markdown"
  /** `command` of a command. */
  | "command"
  /** `output.end` of a command, which `CommandOutput::bytes` counts too. */
  | "output"
  | NewerWord;

export type BlockState =
  | "done"
  /** It is being written, runs, or waits for an answer. */
  | "live"
  | NewerWord;

/** A branch's pull request. */
export interface BranchPull {
  branch: string;
  number: number;
  state: PullState;
  /** On one line. Whoever opened the pull request wrote it. */
  title: string;
  /** The page of it at the host of the repository. */
  url: string;
}

/** The pull requests of a project's branches, as they were at most 5 minutes ago. */
export interface BranchPulls {
  /** The newest one of each branch, by the name of the branch. */
  pulls: BranchPull[];
  /** What went wrong, when `why` is `failed`. */
  reason?: string | null;
  /** `owner/name`, once the project is known to have a repository on GitHub. */
  repository?: string | null;
  /** Why there are none to show, when that is not because there are none. */
  why?: NoPulls | null;
}

/** One branch that a checkout could switch to. */
export interface BranchRow {
  /** How long ago its last commit was made, in git's words. */
  age: string;
  name: string;
  /** Whether only `origin` has it. */
  remote?: boolean;
}

/** Where a folder stands in its repository. */
export interface Branches {
  /** The others, the newest commit first, without those that another worktree is on. */
  branches?: BranchRow[];
  /**
   * How many files are not as the last commit has them, when that was asked. Nothing for
   * a project that is not trusted, where git could run what the project says.
   */
  changed?: number | null;
  /** The branch it is on. Nothing when it is on a commit that no branch was chosen for. */
  current?: string | null;
  /** Whether the checkout is a worktree beside the main one. */
  linked?: boolean;
  /** Whether it is in a git repository at all. Without one there is nothing else here. */
  repository?: boolean;
  /**
   * The top of the checkout, which the calls about files take as their `root`. It is the
   * folder itself outside of a repository, or when only that folder may be read.
   */
  root: string;
  /**
   * The other worktrees of the repository that are there, where a session can be started too.
   * The main checkout is never one of them.
   */
  worktrees?: WorktreeRow[];
}

/**
 * What a `PageContent::Browser` lists.
 *
 * Rows are named by their place in `rows` everywhere: in `BrowserRow::under`, in
 * `BrowserRow::within`, in a link, and to `BrowserSource`.
 */
export interface Browser {
  /** What can be done on the page whatever row the person is on. */
  actions?: PageAction[];
  /**
   * Whether it is there only to ask on, and shows nothing itself. What was on screen
   * before stays around what is asked.
   */
  bare?: boolean;
  /** What the cells of a row are, in order. */
  columns?: BrowserColumn[];
  /** What the page says while it has no rows. */
  empty?: PagePart[];
  /** What the top edge says at its right while no row is open. */
  facts?: BrowserCell[];
  /**
   * Whether it opens with what is behind that row on the whole page. When there is no other
   * row, there is no list to go back to either.
   */
  open?: boolean;
  rows: BrowserRow[];
  /** The row the page opens on. */
  start?: number;
  /** The view the page opens on, by its place in `views`. */
  view?: number;
  /**
   * The ways to look at the rows. The person goes from one to the next, and starts on
   * `view`.
   */
  views: BrowserView[];
  /** The workflow that the title of the page begins with, whose name is drawn in its color. */
  workflow?: string | null;
}

/** How Chromium gets through the proxy with a profile. */
export interface BrowserAdmitted {
  /** Where the proxy is, which is the same for every profile. */
  address: string;
  /** By which the proxy knows the profile. */
  password: string;
  /** The name of the profile, which stays the same. */
  profile: string;
}

/** The answer to an `AskForBrowser`. */
export interface BrowserAllowed {
  /** `once` is for this run alone. */
  decision: GrantDecision;
  /**
   * The files to give, each where it really is. They are the ones that were checked, so a
   * page is given these and not the paths that were asked about.
   */
  files?: string[];
  /** Why not, for the model. */
  reason?: string | null;
}

/** A few words in one colour. */
export interface BrowserCell {
  text?: string;
  tone: Role;
  /** What the row is sorted by in this column. */
  value?: number | null;
}

/** What one cell of each row is. */
export interface BrowserColumn {
  name: string;
  /** Whether a table goes without it when there is no room for all of them. */
  optional?: boolean;
  /**
   * What the rows are said to be when the person puts the highest
   * `BrowserCell::value` of this column first, such as `Slowest`. They cannot when
   * there is none.
   */
  sorted?: string | null;
}

/** What a config file says of a site. */
export interface BrowserConfigSite {
  file: string;
  is_allowed: boolean;
  site: string;
}

/** What a `browser` command came to. */
export interface BrowserDone {
  /** 0 when it did what it was asked, 1 when it could not, and 2 for a usage error. */
  exit: number;
  /** The picture for the model that it took, as base64. */
  picture?: string | null;
  stderr?: string;
  stdout?: string;
}

/** What the browser holds of a project. */
export interface BrowserProject {
  /** What the profile takes on the disk. */
  bytes: number;
  /** How much of it is only what pages load again. */
  cache_bytes: number;
  /** What the config says of sites. */
  config?: BrowserConfigSite[];
  /** The hosts that have cookies in it. */
  cookies?: string[];
  /** Whether the project has no session, archived ones included, so that nobody needs it. */
  is_unused?: boolean;
  /** The profile of its pages, as `browser.proxy` names it. */
  profile: string;
  /** As it was asked for. */
  project: string;
  /** The sites that the owner allowed. */
  sites?: BrowserSite[];
}

export interface BrowserProjects {
  /** One for each that was asked for and is there, in that order. */
  projects: BrowserProject[];
}

export type BrowserRefusal =
  /** It is not on the list of the profile. */
  | "not_allowed"
  /** The owner's config denies it. */
  | "denied"
  /** It is on this computer or in the local network. */
  | "nearby"
  /** What listens there is not the job of the session. */
  | "not_the_job"
  /** It is a service that Chromium asks by itself. */
  | "chromium"
  | NewerWord;

/**
 * The proxy let a page of a profile not reach a site. It is said once for each site, until what
 * the profile may reach changes.
 */
export interface BrowserRefused {
  profile: string;
  /** The host with its port. */
  site: string;
  why: BrowserRefusal;
}

/** One row. */
export interface BrowserRow {
  /** What can be done to it, the most likely first. */
  actions?: PageAction[];
  /** When it was, as text beside its title. */
  at?: string;
  /** One per column. What is left out is empty. */
  cells?: BrowserCell[];
  /** For a `Whole` row, what the top edge says beside the title. */
  facts?: BrowserCell[];
  /**
   * Whether it is a thing of the past, such as a step the model is no longer sent. The
   * text is in the background, and a line beside it joins it to the others like it.
   */
  faded?: boolean;
  /**
   * Whether what is behind it grows, such as the output of what still runs. It opens at
   * the end, and stays there when it is shown anew.
   */
  follow?: boolean;
  /**
   * What stays the same when the page is shown anew and the row is somewhere else, and
   * what `PageAct::rows` calls it. No two rows share one, but
   * any number can have none.
   */
  id?: string;
  kind?: BrowserRowKind;
  /** The sign in front of it, one cell wide. */
  mark: BrowserCell;
  /** What it is called in the path to where the person is, when `text` is not it. */
  name?: string | null;
  /** Whether `text` ends in a number of its own, as `Test #2` does. Its `#` is drawn dim. */
  numbered?: boolean;
  /** What it says in a view with `BrowserView::other`, when that is something else. */
  other?: string | null;
  /** Whether what it says is in the background. */
  quiet?: boolean;
  /** What there is to read of it, the details first. */
  sheets: Sheet[];
  /** What it says, on one line. */
  text: string;
  /** What stands over the row's details, when `text` is not it. */
  title?: string | null;
  /**
   * The tone of `text`, here and wherever it is a title, for a name that is known by its
   * color.
   */
  tone?: Role | null;
  /**
   * The `Head` or `Label` row it
   * belongs to.
   */
  under?: number | null;
  /** The views that list it. */
  views: number[];
  /**
   * The row that is opened to see this one. Rows that are within none are what the page
   * starts with.
   */
  within?: number | null;
}

/** How a row stands in the list. */
export type BrowserRowKind =
  | "item"
  /** It stands for everything listed with it, such as a whole session. Not counted. */
  | "whole"
  /** The rows `under` it belong to it. Not counted. */
  | "head"
  /**
   * The name of the group of rows `under` it, which is there while
   * any of them is. The person goes past it, and it is not counted.
   */
  | "label"
  | NewerWord;

/** A site that the owner allowed for a project. */
export interface BrowserSite {
  /** When they did, as RFC 3339. None where Servo did not write it down yet. */
  since?: string | null;
  site: string;
}

/** One tab of a session's browser. */
export interface BrowserTab {
  address: string;
  /** What the model calls it, such as `t1`. */
  id: string;
  /** Whether the steps of the model go to it. */
  is_driven?: boolean;
  /** Whether the model may see it. */
  is_shared?: boolean;
  /** Whether the owner looked at it last. */
  is_shown?: boolean;
  title?: string;
}

/** The tabs of a session's browser. */
export interface BrowserTabs {
  /**
   * How many short names the things on its pages had. None of them is given again, so that one
   * that the model remembers never means something else.
   */
  names?: number;
  /** How many tabs it had. */
  opened?: number;
  tabs?: BrowserTab[];
}

/** One way to look at the rows. */
export interface BrowserView {
  /**
   * The columns it shows, by their place in `Browser::columns`. A cell that is empty
   * takes no room unless `headings` is set.
   */
  columns?: number[];
  /** Whether the columns stand under their names, each as wide as its widest cell. */
  headings?: boolean;
  name: string;
  /** Whether a row says its `BrowserRow::other` text here. */
  other?: boolean;
  /**
   * What the text of the rows is under, when they are a table that has the whole page.
   * The cells then begin where their headings do, and what is behind a row takes the place
   * of the table when the row is opened.
   */
  table?: string | null;
  /** Whether it also lists the rows within other rows. */
  within?: boolean;
}

/**
 * The app goes on purpose: the end of its input after this leaves every session as
 * `CloseSession` does. Without it, each session takes it for a lost terminal.
 */
export interface Bye {
}

/** How long a provider keeps a prompt cache entry that a request marks. */
export type CacheTtl =
  /** How long a provider keeps a prompt cache entry that a request marks. */
  | "5m"
  /** How long a provider keeps a prompt cache entry that a request marks. */
  | "1h"
  | NewerWord;

/**
 * The page of a plugin's canvas runs one of its actions. Nobody is asked about it, because the
 * plugin could do it without.
 */
export interface CallCanvas {
  action: string;
  input?: JsonValue;
  name: string;
}

/** A view calls a tool of its server. The owner's rules decide it as if the model had called it. */
export interface CallFromMcpView {
  arguments?: { [key: string]: JsonValue };
  id: string;
  tool: string;
}

/** Identifies a tool call, and names its saved output file. */
export type CallId = string;

/** Nobody waits for this run any more: stop it. */
export interface CancelBrowser {
  run: number;
}

/** Nobody waits for this call any more: stop it. */
export interface CancelCommand {
  call: number;
}

/** Wait for the code no longer, if one was given. */
export interface CancelGitHubSignIn {
}

/** Wait for the sign-in to an MCP server no longer, if there is one. */
export interface CancelMcpSignIn {
  name: string;
}

/**
 * Cancel the slash command this client is running. One that does not allow it is
 * refused and goes on.
 */
export interface CancelSlash {
}

/**
 * Stop listening and drop the words that are not settled, or stop a download, which goes on
 * from there another time.
 */
export interface CancelVoice {
}

/** What an action came to. */
export interface CanvasCalled {
  result?: JsonValue;
}

/** The plugin of a canvas has something new for its page. */
export interface CanvasData {
  data: JsonValue;
  name: string;
}

/** What came of showing a canvas. */
export interface CanvasDrawn {
  /** What went wrong in the page so far, in its own words. */
  errors?: string[];
  /** Whether the session is in view, so that the owner can see it. */
  is_shown?: boolean;
  /** The sites that it wanted to load from and may not. */
  wants?: string[];
}

/** One canvas of the session, or one that a plugin can open. */
export interface CanvasFacts {
  /** What it is for, in one line, of a plugin's. */
  about?: string | null;
  /** Whether the owner chose that icon. */
  has_own_icon?: boolean;
  /**
   * The name of its icon, as the app's list of icons has it. An app that has none of that
   * name shows its usual one.
   */
  icon?: string | null;
  /** Whether it has a tab. */
  is_open: boolean;
  kind?: CanvasKind;
  name: string;
  /** The sites that the owner lets this page load from, by host. A plugin's has none. */
  sites?: string[];
  title: string;
  /** How often its page was replaced, from 1. 0 for one that was never open. */
  version: number;
  /** The versions of a page that are still there, oldest first. */
  versions?: number[];
}

/** Who made a canvas. */
export type CanvasKind =
  /** The model wrote it as a file. */
  | "page"
  /** It came with a plugin. */
  | "plugin"
  | NewerWord;

/** Which canvas a `NoteBlock` is about, and how often its page had been replaced then. */
export interface CanvasNote {
  name: string;
  title: string;
  version: number;
}

/**
 * The page of a canvas, which runs only in a frame that reaches nothing, or nothing but its
 * own address.
 */
export interface CanvasPage {
  /**
   * Where the page is, in place of `html`, when it comes from a server of its plugin. The host
   * passes on to that server what is sent here, and it is on the computer of the session.
   */
  address?: string | null;
  /** What its plugin gave it to show. */
  data?: JsonValue;
  /** The diagrams that were drawn for it, as SVG by their text. */
  drawings?: { [key: string]: string };
  html: string;
  /** What the page kept for the next time. */
  saved?: JsonValue;
  /**
   * The sites that it may load from: those that the owner let it, and those of the config. Each
   * is a host, or `*.` and a name for all below it, and is reached with `https` alone.
   */
  sites?: string[];
  /**
   * The canvas's own copy of Servo's styles, which go before those of the page. A page that
   * wants none, and that of a plugin, has none.
   */
  styles?: string | null;
  version: number;
}

export interface CanvasSeen {
  errors?: string[];
  /** The last lines that it wrote to its console. */
  log?: string[];
  /** The text of the page, when it is there. */
  text?: string | null;
  /** The sites that it wanted to load from and may not. */
  wants?: string[];
}

/** The canvases of the session. It is also sent whenever one of them is not what it was. */
export interface Canvases {
  /** In the order they were first opened, and then what plugins have. */
  canvases: CanvasFacts[];
}

/** What one run may do on top of the executor's policy. */
export interface Capabilities {
  network?: NetworkGrant | null;
  /** Paths that become writable, with everything under them. */
  write?: string[];
}

/** How much the files of a session differ. */
export interface CardChanges {
  added: number;
  files: number;
  removed: number;
}

/** Who said it. */
export type CardFrom =
  /** Who said it. */
  | "user"
  /** Who said it. */
  | "assistant"
  | NewerWord;

/** The start of the last thing said in a session. */
export interface CardText {
  from: CardFrom;
  /** As it was written, which for the agent is Markdown. */
  text: string;
}

/** What a file was changed by, as far as the session recorded it. */
export interface ChangeCause {
  /** When it was recorded, in milliseconds since the Unix epoch. */
  at_ms: number;
  /** The call that made it. Absent for a change that no command of the session made. */
  call?: string | null;
  /**
   * What the command was for, in the model's words. Empty for a change that no command
   * of the session made.
   */
  label: string;
}

/** Change a memory for the owner. */
export interface ChangeMemory {
  /**
   * The project that it is of, or for one that is for every project none. To move one from
   * there to a project, it is that project, with `everywhere`.
   */
  cwd?: string | null;
  /** Whether it is for every project, also when a project is named. */
  everywhere?: boolean;
  name: string;
  /**
   * The `OwnMemory::seen` that the owner had in front of them. When it is another by now,
   * nothing is changed.
   */
  seen?: string | null;
  to: MemoryTo;
}

/** Change one setting of an installed Agent Plugin. */
export interface ChangePackage {
  name: string;
  setting: PackageSetting;
}

/** Show another page in place of one that is `ShowPage::open`, or close that one. */
export interface ChangePage {
  /** What it holds now. The command is done with the page when there is nothing. */
  content?: ShownContent | null;
  page_id: number;
  title?: string;
}

/**
 * Change a pull request in the owner's name, because they did so at the app.
 *
 * What is asked for is done in this order, and the first thing that GitHub refuses is the
 * answer. What was done before it stays.
 */
export interface ChangePull {
  /** The logins of whom to ask for a review, also once more, and of whom to ask no longer. */
  ask?: string[];
  /** The names of labels to add, and to take away. */
  label?: string[];
  number: number;
  root: string;
  /** Make it a draft, open, or closed, whatever it is now. A merged one stays merged. */
  state?: PullState | null;
  /** What it says about itself from now on. */
  text?: NewPullText | null;
  unask?: string[];
  unlabel?: string[];
}

/** Every file that differs in one view, as it was when the source looked. */
export interface ChangeSet {
  /** What is compared, in one sentence for the person. */
  about: string;
  /** In the order of their paths. */
  files: ChangedFile[];
  /**
   * What else the person has to know to read them, such as a turn whose end was not
   * seen.
   */
  notes?: string[];
  /**
   * The folder that the paths of the files start from, where the newer side of each can
   * be opened. Absent when there is none, as for an agent whose worktree is gone.
   */
  root?: string | null;
  view: ChangeView;
}

/** One of the two states of a file that changed. */
export type ChangeSide =
  /** One of the two states of a file that changed. */
  | "before"
  /** One of the two states of a file that changed. */
  | "after"
  | NewerWord;

/** How a file differs. */
export type ChangeStatus =
  | "added"
  | "modified"
  | "deleted"
  /** It has another name, and may have other lines too. */
  | "renamed"
  | NewerWord;

/** From when the last turn started until it ended, or until now while it runs. */
export interface ChangeViewTurn {
  kind: "turn";
}

/**
 * The same for one turn, whatever started since. A source keeps it for the last few
 * turns only, and offers it in no list.
 */
export interface ChangeViewOneTurn {
  kind: "one_turn";
  turn_id: TurnId;
}

/**
 * What one command changed, by the id of its call. A source keeps it for as long as the
 * command can be undone, and offers it in no list.
 */
export interface ChangeViewCommand {
  kind: "command";
  call: string;
}

/** From before the session's first turn until now. */
export interface ChangeViewSession {
  kind: "session";
}

/** From the last commit until now, new files included. */
export interface ChangeViewUncommitted {
  kind: "uncommitted";
}

/** From where this branch left the default branch until now. */
export interface ChangeViewBranch {
  kind: "branch";
}

/** What one commit changed, compared with its first parent. A source offers it in no list. */
export interface ChangeViewCommit {
  kind: "commit";
  /** Its hash, or as much of it as names no other. */
  id: string;
}

/** What an agent did in the worktree it has of its own. */
export interface ChangeViewAgent {
  kind: "agent";
  /** As the session names it, which is `AgentInfo::id`. */
  id: string;
}

/** Two states of the files that can be compared. */
export type ChangeView =
  | ChangeViewTurn
  | ChangeViewOneTurn
  | ChangeViewCommand
  | ChangeViewSession
  | ChangeViewUncommitted
  | ChangeViewBranch
  | ChangeViewCommit
  | ChangeViewAgent;

/** The states of the files that can be compared, in the order to offer them. */
export interface ChangeViews {
  views: ChangeView[];
}

/**
 * One file that differs.
 *
 * Names that are not valid text have a replacement character where they are not.
 */
export interface ChangedFile {
  /**
   * What changed it during the session, oldest first. Empty when nothing did. Absent
   * when nothing recorded it.
   */
  causes?: ChangeCause[] | null;
  /**
   * What the source reads its content by, before and after. Only the source knows what
   * they mean.
   */
  content: [string | null, string | null];
  /** Absent for a file that has no lines to count: a binary one, or a filtered one. */
  counts?: LineCounts | null;
  /**
   * Whether a git filter stands between the file and what git keeps of it, as for a
   * file in Git LFS. The filter is a program and is not run, so the two sides do not
   * compare.
   */
  filtered?: boolean;
  /** Where it is, from the top of the checkout, or where it was when it is deleted. */
  path: string;
  /** Where it was, when it has another name now. */
  renamed_from?: string | null;
  /**
   * Its size in bytes before and after, where there is such a file and its size is
   * known.
   */
  sizes: [number | null, number | null];
  status: ChangeStatus;
}

export interface Changelog {
  /** The newest first. */
  releases: ReleaseNotes[];
}

/**
 * Ask whether a glob would cover what a permission question that waits asks about, before
 * it is answered with that glob. Nothing is remembered.
 */
export interface CheckGlob {
  glob: string;
  /** Which of the `items` of the question, counted from 0. */
  item?: number;
  permission_id: PermissionId;
}

/** What a check wrote. Whoever runs it chose the words. */
export interface CheckLog {
  /** Whether the beginning is missing. */
  cut?: boolean;
  /** The number of the line in `text` that says what failed, where one does. The first is 0. */
  failed_line?: number | null;
  /** The step that failed. */
  step?: string | null;
  text: string;
}

/**
 * Start an MCP server, ask what it offers, and stop it again. Its program runs outside the
 * sandbox, so an app asks this only for what the owner has just seen and clicked.
 */
export interface CheckMcpServer {
  cwd?: string | null;
  /** One that is not saved, as `SaveMcpServer::definition`. Nothing of it is kept. */
  definition?: JsonValue;
  /** A server that is defined, or the name that `definition` would have. */
  name: string;
}

/** Ask what would happen to a line if the model ran it now. Nothing of it is run. */
export interface CheckPermissions {
  line: string;
}

/**
 * Ask a provider for its models, which is also how its key is checked. It is free, and
 * writes nothing.
 */
export interface CheckProvider {
  /** The API, for one that is not built in. */
  api?: string | null;
  /** Where it is, when that is not what its preset says. */
  base_url?: string | null;
  /** The effort that model is asked for, when it is not left to the model. */
  default_effort?: string | null;
  /** The model that new sessions start on from now on. */
  default_model?: string | null;
  key?: SetupKey;
  /** What the config calls it. */
  name: string;
  /** The permission mode that new sessions start in from now on. */
  permissions?: PermissionMode | null;
  preset?: string | null;
  /** The model of it that reviews commands from now on. */
  reviewer?: string | null;
}

export type CheckState =
  | "failed"
  /** Also one that was skipped, or that does not say either way. */
  | "passed"
  /** It runs, or has yet to begin. */
  | "running"
  /** One that this build does not know. */
  | "other"
  | NewerWord;

export type CheckStatus =
  | "pass"
  | "warn"
  | "fail"
  /** It could not be checked. */
  | "skip"
  | NewerWord;

/** How a child session came to exist. */
export type ChildKind =
  /** A plugin started it with a task of its own. */
  | "child"
  /** It was seeded from this transcript. */
  | "fork"
  | NewerWord;

/** The spec a child was started with, as recorded in `child.spawned`. */
export interface ChildSpawnSpec {
  commands?: CommandFilter;
  cwd?: string | null;
  definition?: AgentDefinition | null;
  effort?: ReasoningEffort | null;
  /** Whether it started with a copy of this session's conversation. */
  fork?: boolean;
  granted?: string[] | null;
  /** Instructions added after the base prompt. */
  instructions?: string | null;
  limits?: SpendLimits;
  max_depth?: number;
  /**
   * How many agents could work at once below the top session, when that is who
   * started this one.
   */
  max_running?: number | null;
  model?: string | null;
  model_role?: ModelRole | null;
  no_tools?: boolean;
  /** The program that it is, in place of a session. */
  program?: ProgramVersion | null;
  read_only?: boolean;
  /** The skills it has read when it starts, by name. */
  skills?: string[];
  /**
   * The step of a workflow that the agent does, as `Test#3`. Its endings go to the run,
   * also when this process no longer has that run.
   */
  step?: string | null;
  system_prompt?: string | null;
  task?: string;
  /** Whether nothing held it to `read_only`: the owner allowed that. */
  unenforced?: boolean;
  /** The run that the step is of. Absent in a log from before this was written. */
  workflow?: RunOfWorkflow | null;
  worktree?: AgentWorktree | null;
}

/**
 * Delete the profile of a project, with its cookies and its cache. Its next page begins a new one
 * with another name. No tab may be open in it.
 */
export interface ClearBrowser {
  project: string;
}

/** What connects, which decides how much its presence counts. */
export type ClientKind =
  /** A person's screen. */
  | "surface"
  /** A look at a session from somewhere else. */
  | "preview"
  /** A program, with nobody at it. */
  | "script"
  | NewerWord;

/** Close an aside, which ends the work behind it. */
export interface CloseAside {
  aside_id: number;
}

/** The owner closes the tab of a canvas. What was in it stays, so it can be opened again. */
export interface CloseCanvas {
  name: string;
}

/** Let go of the records. */
export interface CloseRecords {
  inspect: string;
}

/** Let go of a session, which goes on without this app. Its handle is good for nothing after. */
export interface CloseSession {
  /** Delete the session once it has ended, with the folder it had for itself. */
  delete?: boolean;
  /**
   * End the session too when nobody else has it open, and otherwise only interrupt its
   * turn.
   */
  end?: boolean;
  handle: string;
}

export interface ClosedIssue {
  number: number;
  /** `owner/name`, when it is in another repository. */
  repository?: string | null;
  title: string;
  url: string;
}

/**
 * What a `SlashCommand` does, in the words a surface shows while it runs.
 *
 * It is data rather than a function, so that a surface in another process has the words
 * before the command begins. Each begins with a verb in its `-ing` form and names the thing:
 *
 * ```
 * # use servo_agent_protocol::CommandActivity;
 * let jobs = CommandActivity::new("Opening background jobs")
 *     .with_form("logs", "Reading the log")
 *     .with_form("kill", "Stopping {}");
 * assert_eq!(jobs.of(""), "Opening background jobs");
 * assert_eq!(jobs.of("logs dev --tail 5"), "Reading the log");
 * assert_eq!(jobs.of("kill dev"), "Stopping dev");
 * ```
 */
export interface CommandActivity {
  /** What it does with words after its name that begin no form. `{}` stands for them. */
  argument?: string | null;
  /** What each of its forms does. */
  forms?: FormActivity[];
  /** What it does with nothing after its name. */
  text: string;
}

/** A `BlockKind::Command` or a `BlockKind::Shell`. */
export interface CommandBlock {
  /** Its call, once the model has named it. */
  call_id?: CallId | null;
  command: string;
  /** What the model says that it is for. */
  description?: string | null;
  /** The folder it leaves its shell in. */
  dir?: string | null;
  exit_code?: number | null;
  /** The background job that it goes on as. */
  job?: string | null;
  /** What it did to memories. */
  memories?: MemoryTouch[];
  output?: CommandOutput | null;
  /** The pictures that it handed to the model. */
  pictures?: AttachedFile[];
  /** Why it did not run. */
  problem?: Problem | null;
  ran: CommandState;
  /** The first of the Servo commands that it ran, such as those of an MCP server. */
  servo?: ServoCommand[];
  /** The named shell it runs in, when that is not the usual one. */
  shell?: string | null;
  signal?: number | null;
  timed_out?: boolean;
  took_ms?: number | null;
}

/** What commands changed. */
export interface CommandChanges {
  /**
   * One with the view `ChangeView::Command` for each command that changed a file, as far
   * as it is still kept. `ReadFileChanges` takes them.
   */
  sets: ChangeSet[];
}

/**
 * One command as `/help` reads it.
 *
 * It is the command's own answers gathered once, because a listing is written
 * from the list the loop routes against: a command that exists is a command that
 * is described, in the one place both are read from.
 *
 * A frontend builds one with `CommandDoc::new` and the `with_*` methods, not as
 * a struct literal: the struct is `#[non_exhaustive]` so that a field added later,
 * as `kind` was, does not stop a frontend from compiling.
 */
export interface CommandDoc {
  /** The other spellings it answers to. */
  aliases?: string[];
  /** What it does in full, for `/help <name>`. */
  details?: string;
  /** The names of the inputs it takes as `name=value`. */
  inputs?: string[];
  /** What kind of command it is, when it is not an ordinary one. */
  kind?: string | null;
  /** The name, without the slash. */
  name: string;
  /** What it adds to `/help` besides itself. */
  section?: HelpSection | null;
  /** The subcommands it takes, each documented like a command of its own. */
  subcommands?: CommandDoc[];
  /** One line, for the listing. */
  summary: string;
  /** What it is for, which is where `/help` lists it. */
  topic?: HelpTopic | null;
  /** The arguments it takes, without the name: `[session-id]`. */
  usage?: string;
}

/** What a command of a program came to. */
export interface CommandDone {
  /** Whether it failed, so that the command exits with `1`. */
  is_error?: boolean;
  /** What the model reads. */
  text?: string;
}

export interface CommandFactsCritic extends CriticFacts {
  kind: "critic";
}

export interface CommandFactsAutoMerge extends AutoMergeFacts {
  kind: "auto_merge";
}

export interface CommandFactsGoal extends GoalFacts {
  kind: "goal";
}

export interface CommandFactsPlan extends PlanFacts {
  kind: "plan";
}

export interface CommandFactsWorkflow extends WorkflowFacts {
  kind: "workflow";
}

/** One that this build does not know. */
export interface CommandFactsUnknown {
  kind: "unknown";
}

/** What a slash command began, with what is known of it by now. */
export type CommandFacts =
  | CommandFactsCritic
  | CommandFactsAutoMerge
  | CommandFactsGoal
  | CommandFactsPlan
  | CommandFactsWorkflow
  | CommandFactsUnknown;

/** Only the named ones. */
export interface CommandFilterOnly {
  only: string[];
}

/** Every one but the named. */
export interface CommandFilterExcept {
  except: string[];
}

/**
 * The ones a pattern names, where `*` stands for any run of characters. A
 * pattern that starts with `!` takes names away, whatever the others allow.
 */
export interface CommandFilterGlobs {
  globs: string[];
}

/**
 * Which of the session's commands a child may see.
 *
 * The filter applies to both the index line in the prompt and the `PATH` shim, so
 * a child cannot run a command it was not told about. A name the session does not
 * host is ignored rather than an error: a filter is a wish, and the session it is
 * handed to is the one that knows what it hosts.
 */
export type CommandFilter =
  | "all"
  | CommandFilterOnly
  | CommandFilterExcept
  | CommandFilterGlobs;

/**
 * How much of a command a surface shows by default.
 *
 * A command is evidence in two parts — what the agent said it was doing and what
 * it actually ran — and a third a reader opts into: what came back. The level is
 * one setting for every surface, so the terminal and the streamed log agree about
 * how much of the transcript is the record.
 */
export type CommandLevel =
  /** What the agent said it was doing, and nothing under it. */
  | "description"
  /** The description and the command that was run. */
  | "command"
  /** Both, and the output beneath them. */
  | "output"
  | NewerWord;

/** What a command printed: all of it, or its first and last part. */
export interface CommandOutput {
  binary?: boolean;
  bytes: number;
  /** The end of it, or all. */
  end: string;
  /** How many lines it has, once it is complete. */
  lines?: number | null;
  /** Whether anything is missing between the two, or before `end`. */
  more?: boolean;
  /**
   * The event to give `output.read`, which has all of it. Absent while the command runs,
   * and when none of it was left out.
   */
  saved?: number | null;
  /** How it began. Absent when `end` has all of it. */
  start?: string | null;
}

/** How far a command is, or how it ended. */
export type CommandState =
  | "running"
  | "ok"
  | "failed"
  /** The model is still writing it. */
  | "writing"
  /** It waits for a command before it, or for whoever decides whether it may run. */
  | "waiting"
  /** It was interrupted. */
  | "stopped"
  /** A person, an entry of the config, or a plugin did not let it run. */
  | "refused"
  /** It goes on as a background job. */
  | "job"
  | NewerWord;

/** The lines that a thread of comments is about. */
export interface CommentPlace {
  /** The last lines of the change above the comment, each after a space, `+`, or `-`. */
  code: string;
  end?: number | null;
  /** The lines changed since. */
  outdated?: boolean;
  path: string;
  resolved?: boolean;
  /**
   * The first line, and none for the whole file. For one that is outdated these are the
   * lines as they were.
   */
  start?: number | null;
  /** The same for a comment and the replies to it. */
  thread: string;
}

/** The name of a file: see `SessionOps::complete`. */
export interface CompleteFile {
  kind: "file";
  /** What was typed after the `@`, without the quotes around it. */
  typed: string;
}

/**
 * What the project numbers: see
 * `SessionOps::complete_reference`.
 */
export interface CompleteReference {
  kind: "reference";
  /** The digits typed after the `#`. */
  typed: string;
}

/**
 * Another session: see
 * `SessionOps::complete_session`.
 */
export interface CompleteSession {
  kind: "session";
  /** Whether those of other projects count too. */
  all?: boolean;
  /** What was typed after the `&`, with the quote that opens a title. */
  typed: string;
}

/** The arguments of a slash command, as the command offers them. */
export interface CompleteArguments {
  kind: "arguments";
  /** The name or an alias, without the slash. */
  command: string;
  /** Everything typed after the name. */
  typed: string;
}

/**
 * Ask for the ways to finish what the person at this client types. It changes nothing,
 * so a client asks again as they go on typing, and reads only the last answer.
 *
 * What `State` says already is not asked for: the commands and the skills there are.
 */
export type Complete =
  | CompleteFile
  | CompleteReference
  | CompleteSession
  | CompleteArguments;

/**
 * One way to finish what a person types: the arguments of a `SlashCommand`, or the
 * name of a file.
 */
export interface Completion {
  /** What the row says about it. */
  detail?: string;
  /** What it is, when it is not what the list is of. */
  kind?: CompletionKind | null;
  /** What the row shows, when the value is not what a person reads. */
  label?: string | null;
  /** How the issue or the pull request it names stands, for the color of its number. */
  state?: GithubState | null;
  /**
   * What replaces what was typed: everything after the command's name, or everything
   * after the `@` of a file, the `#` of a number, or the `&` of a session.
   */
  value: string;
}

/** What a `Completion` names among the files. */
export type CompletionKind =
  /** An agent the session can start, by the name of its definition. */
  | "agent"
  /** An input that the command takes as `name=value`. The row shows the name with its `=`. */
  | "input"
  /** A file that is the value of an input. The row shows it with an `@`. */
  | "file"
  /** Not a name, but that sessions of other projects match too. Its detail says how many. */
  | "elsewhere"
  | NewerWord;

/** The ways to finish what a person types, best first. */
export interface Completions {
  /** Whether there is nothing here that could be named like that, so that no list opens. */
  absent?: boolean;
  /** Why nobody can say what there is, for the list to show in place of rows. */
  problem?: string | null;
  /** Whether the files or a server are still being read, so that asking again can find more. */
  reading?: boolean;
  rows?: Completion[];
}

/** It applies already. */
export interface ConfigAppliedNow extends ReloadReport {
  when: "now";
}

/** It applies when the work that is running ends. */
export interface ConfigAppliedAfterTurn {
  when: "after_turn";
}

/** When a changed config applies, for `SessionDriver::apply_config`. */
export type ConfigApplied =
  | ConfigAppliedNow
  | ConfigAppliedAfterTurn;

/**
 * When a change to one user-config key reaches a running `servo`.
 *
 * Ordered from soonest to latest, so the latest of several keys is their
 * maximum.
 */
export type ConfigApply =
  /** A running session picks it up on its next `/reload`. */
  | "reload"
  /** Sessions opened from now on read it; a running one keeps what it had. */
  | "next_session"
  /** Read once per process, so only a new `servo` sees it. */
  | "restart"
  | NewerWord;

/** The result of setting or removing one user-config key. */
export interface ConfigChange {
  /** When the change reaches a running `servo`. */
  apply: ConfigApply;
  /** Whether the file changed (false when it already held that state). */
  changed: boolean;
  /** Where the user config was written, when a path is known. */
  config_path?: string | null;
  /** The key path as it is typed. */
  key: string;
}

/** The value that is used in place of the user config file's. */
export interface ConfigOverridden {
  /**
   * What sets it: the path of a project's file, a variable such as `$SERVO_MODEL`, or
   * `-c`.
   */
  source: string;
  value: JsonValue;
}

/** Where a configuration file sits in the lookup order. */
export type ConfigScope =
  /** The user's own configuration file. */
  | "user"
  /** A `.servo.json` in the project, admitted by project trust. */
  | "project"
  | NewerWord;

/**
 * One setting a person can change, whether or not their config sets it.
 *
 * A map whose names the person chooses, such as `providers`, is one setting.
 */
export interface ConfigSetting {
  /** What it does, as an editor shows it in the config file. */
  about: string;
  /** When a change to it reaches a running `servo`. */
  apply: ConfigApply;
  /**
   * What it is when nothing sets it. `None` when no one value says that, and `about`
   * may then say it in words.
   */
  default?: JsonValue;
  /** The key path as it is typed. */
  key: string;
  kind: ConfigSettingKind;
  /** What wins over the user config file for the session. */
  overridden?: ConfigOverridden | null;
  /** What the user config file sets it to. */
  set?: JsonValue;
}

/** One of these. */
export interface ConfigSettingKindChoice {
  choice: string[];
}

/** What the value of a `ConfigSetting` is, which is how a person is asked for one. */
export type ConfigSettingKind =
  | "number"
  | "text"
  | ConfigSettingKindChoice
  | "switch"
  | "json";

/** One configured provider. */
export interface ConfiguredProvider {
  /** The API it is asked over, or a word for one that is asked over several. */
  api: string;
  /** Where it is asked, without anything that could be a secret. */
  base_url?: string;
  /** The default model, when this provider serves it. */
  default_model?: string | null;
  /** Where its key comes from and whether it is there, in words. Never the key. */
  key: string;
  /**
   * Whether its key is known not to be there. The keychain is only asked for names, which
   * opens no prompt.
   */
  key_missing?: boolean;
  name: string;
  /** The built-in provider it is, if it is one. */
  preset?: string | null;
  /** What it calls itself, for a built-in one. */
  title?: string | null;
}

export type ContentKind =
  | "text"
  | "picture"
  /** It has more than the 4 MiB of a text or the 32 MiB of a picture that are read. */
  | "large"
  /** Neither text nor a picture, or a kind that this build does not know. */
  | "other"
  | NewerWord;

export interface ContentPartText {
  type: "text";
  text: string;
}

export interface ContentPartImage {
  type: "image";
  blob: BlobRef;
  media_type: string;
  /**
   * What the person called it, usually the file name. Absent in a log
   * written before attachments shipped.
   */
  name?: string | null;
}

/** A document the model reads whole, such as a PDF. */
export interface ContentPartDocument {
  type: "document";
  blob: BlobRef;
  media_type: string;
  /** The name the endpoint is told and a surface shows. */
  name: string;
}

/**
 * A recording the model listens to. It mirrors `ContentPart::Document`: the
 * bytes live in the blob store, and the name is what the endpoint is told and
 * a surface shows.
 */
export interface ContentPartAudio {
  type: "audio";
  blob: BlobRef;
  media_type: string;
  name: string;
}

/**
 * A piece of user content.
 *
 * An attachment never carries its bytes: `blob` names a payload in the
 * session's blob store, so the log stays small and a fork or a replay finds the
 * same bytes by hash. A request carries the bytes beside its messages, in
 * `ModelRequest::media`.
 *
 * Non-exhaustive so a provider plugin's wildcard arm is where it reports a
 * part its dialect cannot send, and a later kind of part does not break it.
 */
export type ContentPart =
  | ContentPartText
  | ContentPartImage
  | ContentPartDocument
  | ContentPartAudio;

/**
 * What a context edit does to the model's view of the transcript.
 *
 * The log is never rewritten: an edit is its own record, and the view a policy
 * builds from the log changes while the stored messages stay as they were.
 */
export type ContextOp =
  /** Leave the messages out of the view. */
  | "drop"
  /** Replace the messages in the view with one summary. */
  | "summarize"
  /** Protect the messages from a later `drop` or `summarize`. */
  | "pin"
  /** Withdraw a pin. */
  | "unpin"
  | NewerWord;

/** One kind of thing that the context holds. */
export interface ContextPart {
  /** What a person calls it, such as `System prompt`, `Skills`, or `Conversation`. */
  name: string;
  /** The estimated tokens it takes. */
  tokens: number;
}

/** How full a session's context is. */
export interface ContextUse {
  /**
   * What the context is made of: what every request begins with, then `Conversation` and
   * `Command output` when `used` is known. What came from commands that use an
   * MCP server is in `MCP servers` and not in `Command output`. Empty when the prompt is not.
   */
  parts?: ContextPart[];
  /**
   * The input tokens of the last request, when they are known and nothing was edited
   * since.
   */
  used?: number | null;
  /** The model's context window in tokens, when anything states it. */
  window?: number | null;
}

/** Go on with a pull request that is paused, and count its pushes and its cost anew. */
export interface ContinueAutoMerge {
  number: number;
}

/** What a block adds to the line that stands for folded blocks. What is left out is 0. */
export interface Counts {
  agents_finished?: number;
  agents_started?: number;
  /** Steps in the browser of the app that none of the next two count. */
  browser?: number;
  /** Commands that none of the others count. */
  commands?: number;
  downloads?: number;
  jobs?: number;
  mcp_calls?: number;
  /** What became of memories. */
  memories?: MemoryCounts;
  /** Pictures of a page in the browser, which the model took to look at. */
  pictures?: number;
  /** Questions that a command asked the owner. */
  questions?: number;
  skills?: number;
  /** Time spent thinking. */
  thought_ms?: number;
  /** Web pages that were read with `fetch`. */
  web_pages?: number;
}

/**
 * Write an automation from what a person filled in. One that needs a script, several starts, or
 * other settings is written as a file.
 */
export interface CreateAutomation {
  /** What one run may cost, in millionths of a dollar. */
  cost_micros?: number | null;
  /** The folder that it works in. */
  cwd: string;
  start: NewAutomationStart;
  /** What a run is told to do. Its name and its line in a list come from its first sentence. */
  task: string;
  /** Whether the person also said yes to turning it on. */
  turn_on?: boolean;
  /** Whether each run has a worktree of its own. */
  worktree?: boolean;
}

/**
 * Make the folder of a new project, which is trusted, since nothing is in it.
 *
 * Refused with `exists` when something is at `path`. The folder it is made in has to be
 * there.
 */
export interface CreateWorkspace {
  /** Whether to make it a git repository, which has no commit yet. */
  git?: boolean;
  /** As `SetWorkspace::name`. */
  name?: string | null;
  path: string;
}

/** What a critic was started with. */
export interface CriticFacts {
  added?: number;
  /** The number of the agent that it is, such as `2`. */
  agent: string;
  /** Whether it got the last answer. */
  answer?: boolean;
  /** How many changed files it was told of, and the lines in them. */
  files?: number;
  /** The model that looks, as `provider/model`. */
  model: string;
  removed?: number;
}

export interface DataPrompt {
  source: "prompt";
  report: PromptReport;
}

export interface DataRequest {
  source: "request";
  request: StoredRequest;
}

/** The answer to `ReadData`. */
export type Data =
  | DataPrompt
  | DataRequest;

/** Say what the owner makes of a suggestion. */
export interface DecideSuggestion {
  /** The `Suggested::cwd`. */
  cwd: string;
  decision: SuggestionDecision;
  id: string;
  /**
   * The `SuggestionDetail::seen` that they had in front of them. To accept needs it, and
   * when the change is another by now, nothing is written.
   */
  seen?: string | null;
}

/** The default model was written. */
export interface DefaultModelSet {
  /** The config file that names it. */
  path: string;
}

/** What a definition file says, but for its instructions. */
export interface DefinedAgent {
  description: string;
  /** Whether an app can change it. One in a folder of another tool it cannot. */
  editable?: boolean;
  effort?: ReasoningEffort | null;
  limits?: SpendLimits;
  /**
   * As it is written, so it may be a short name. Absent for the model of the session
   * that starts it.
   */
  model?: string | null;
  name: string;
  path: string;
  read_only?: boolean;
  scope: ConfigScope;
  worktree?: boolean;
}

export interface DefinedAgents {
  /** By name. Of two with one name, only the one that is used. */
  agents: DefinedAgent[];
  /** The other programs that can be agents there. */
  programs?: DefinedProgram[];
  /** The files that could not be read. */
  warnings?: Warning[];
}

/** A program of the owner that is started as an agent is, by its name. */
export interface DefinedProgram {
  /** What a list says of it. */
  description: string;
  name: AgentProgram;
}

/** What a `SKILL.md` says, but for its instructions. */
export interface DefinedSkill {
  /** What to type after `/<name>`. */
  argument_hint?: string | null;
  description: string;
  /** Whether an app can change it. One in a folder of another tool it cannot. */
  editable?: boolean;
  /** How many other files its folder has. */
  files?: number;
  name: string;
  /** Its `SKILL.md`. */
  path: string;
  scope: ConfigScope;
  starts?: SkillStarts;
}

export interface DefinedSkills {
  /** By name. Of two with one name, only the one that is used. */
  skills: DefinedSkill[];
  /** The files that could not be read. */
  warnings?: Warning[];
}

/** Delete a definition that an app can change. */
export interface DeleteAgent {
  cwd?: string | null;
  hash: Sha256Hex;
  path: string;
}

/** Delete a session for good, as the person agreed to. */
export interface DeleteSession {
  /**
   * What the person was shown, as it was given. When something else would go now, nothing
   * is deleted.
   */
  agreed: Deletion;
}

/** Delete the `SKILL.md` of a skill that an app can change, and its folder when nothing else is in it. */
export interface DeleteSkill {
  cwd?: string | null;
  hash: Sha256Hex;
  path: string;
}

/** A session that is deleted. */
export interface Deleted {
  /** What stays for good, though it was to go: a hook blocked its removal. */
  kept: Kept[];
  /** What could not be removed, and is tried again at the next start. */
  left: string[];
}

/** What goes with a session that is deleted, for the person to agree to. */
export interface Deletion {
  /** How many agents go with it. */
  agents: number;
  /** What it takes on disk with its agents. */
  bytes: number;
  id: SessionId;
  /** Whether the person keeps it. */
  kept: boolean;
  /** When it or an agent of it was last used, as RFC 3339 UTC. */
  last_used: string;
  /** How many messages the person and the model wrote in it, without its agents. */
  messages: number;
  /** Whether the only copy of some uncommitted work goes with it, or may. */
  only_copy: boolean;
  stays: Stays[];
  /** What a listing calls it. */
  title?: string | null;
}

/** Where a steered message went. */
export type DeliveryKind =
  /** Into the running turn. */
  | "steered"
  /** Into the queue, as a turn of its own. */
  | "queued"
  | NewerWord;

/** One thing the sandbox refused a command. */
export interface Denial {
  /** The executor's name for the refused operation, e.g. `file-write-create`. */
  operation: string;
  /** The path or address it was refused on. */
  target: string;
}

/**
 * What a session is when a program builds it: nothing of the config, skills, hooks, memory, and
 * MCP servers of the person or of a project is read, and a command is there because it is on a
 * list of this.
 */
export interface DescribedAgent {
  /**
   * The commands of Servo that it has, by name. Those that need to know more are not among
   * them: they come with `memory`, `subagents`, `web`, and `mcp_servers`.
   */
  commands?: string[];
  /** Whether it reads the `AGENTS.md` of its workspace first. */
  context_files?: boolean;
  /**
   * Where the program wants to be asked, with
   * `RunHook`. It holds for the `subagents` too.
   */
  hooks?: DescribedHook[];
  /** What the model reads first, in place of Servo's own introduction. */
  instructions?: string;
  /** The key of its provider. */
  key?: SecretKey | null;
  /** The MCP servers whose tools it has, each as one command. */
  mcp_servers?: GivenServer[];
  /** Whose notes its `memory` command has. */
  memory?: DescribedMemory | null;
  /** The model it runs on, as `provider/model`. */
  model: string;
  /**
   * The commands, its tools among them, that only its `subagents` have. It is not offered them
   * itself.
   */
  only_below?: string[];
  /** Settings by their key, such as `memory.approve`. They are all the config there is. */
  settings?: { [key: string]: JsonValue };
  /** The shell it has, whose folder is an empty one when nothing is said of it. */
  shell?: DescribedShell;
  /** The folders that its skills are in, each with one folder for a skill. */
  skills?: string[];
  /** The agents that it can start with its `agent` command. */
  subagents?: DescribedSubagent[];
  /**
   * The commands of the program, which run in it. The app offers to run them with
   * `OfferCommands`.
   */
  tools?: DescribedTool[];
  /** What it reads of the web with `fetch` and `search`. */
  web?: DescribedWeb | null;
}

/** A place where the program of an agent is asked. */
export type DescribedHook =
  /** A place where the program of an agent is asked. */
  | "tool_before"
  /** A place where the program of an agent is asked. */
  | "tool_after"
  /** A place where the program of an agent is asked. */
  | "model_before"
  | NewerWord;

/**
 * Which notes the `memory` command of an agent has: those of one user, or those that all its
 * sessions share. No session sees any other.
 */
export interface DescribedMemory {
  /**
   * Who the notes are about, by any text that the program knows them by. Without it all
   * sessions share them.
   */
  user?: string | null;
}

export interface DescribedSearchExa {
  service: "exa";
  key: SecretKey;
}

export interface DescribedSearchFirecrawl {
  service: "firecrawl";
  key: SecretKey;
}

export interface DescribedSearchTavily {
  service: "tavily";
  key: SecretKey;
}

/** A server of the program's own. */
export interface DescribedSearchSearxng {
  service: "searxng";
  url: string;
}

/** A service that searches the web. */
export type DescribedSearch =
  | DescribedSearchExa
  | DescribedSearchFirecrawl
  | DescribedSearchTavily
  | DescribedSearchSearxng;

/**
 * What a shell of an agent reaches: the programs of the system, the folder it works in, and one
 * for temporary files.
 */
export interface DescribedShell {
  /** The hosts it reaches, as `example.com`, `example.com:443`, or `*.example.com`. */
  allow_hosts?: string[];
  /**
   * The home folder of whoever runs the program, where keys and the like stay closed also
   * when the workspace is above them.
   */
  home?: string | null;
  /** Whether it cannot write there. */
  read_only?: boolean;
  /** Whether it runs without a sandbox, with everything that the user of the program can do. */
  unsandboxed?: boolean;
  /**
   * The folder it works in, which is also that of the session. Without one the session is a
   * chat, with an empty folder of its own.
   */
  workspace?: string | null;
}

/**
 * An agent that another one can start. It works with the tools and the shell of the one that
 * starts it, in a conversation of its own.
 */
export interface DescribedSubagent {
  /** What it is for, which the model reads to choose one. */
  about: string;
  /** The commands it has of those that the agent above it has. Absent for all but `agent`. */
  commands?: string[] | null;
  /** What it reads first. */
  instructions: string;
  /** The most that each may use. The limits of the run hold for all agents together. */
  limits?: SpendLimits;
  /** The model it runs on, as `provider/model`, when it is another one. */
  model?: string | null;
  /** What the model starts it by. */
  name: string;
  /** Whether its shell cannot write in the workspace. */
  read_only?: boolean;
}

/** A command that runs in the program that described the agent. */
export interface DescribedTool {
  /** What it is for, in one line for the list and the rest for its help. */
  about: string;
  /** Whether the user is asked before each call. */
  asks?: boolean;
  /** The JSON Schema of what it takes, which is an object. */
  input?: { [key: string]: JsonValue };
  /** Its name in `bash`: `^[a-z][a-z0-9-]{1,31}$`. */
  name: string;
  /**
   * Whether it changes nothing, so that nobody has to be asked about it and a read-only
   * session has it too.
   */
  reads?: boolean;
  /** Its subcommands. With any, it takes nothing itself. */
  subtools?: DescribedTool[];
}

/** What an agent reads of the web. */
export interface DescribedWeb {
  /**
   * The hosts that `fetch` opens, as `example.com`, `example.com:443`, or `*.example.com`.
   * Absent for every public one.
   */
  allow_hosts?: string[] | null;
  /** Who answers `search`. Without it there is no such command. */
  search?: DescribedSearch | null;
}

/** The text behind a row. */
export interface DetailText {
  /** What is behind a row of a browser. */
  parts?: PagePart[];
  /** What is behind a row of a table. */
  text?: string;
}

/** What a `PageContent::Diagram` draws. */
export interface Diagram {
  /** What can be done whatever box the person is on. */
  actions?: PageAction[];
  boxes: DiagramBox[];
  groups?: DiagramGroup[];
  links?: DiagramLink[];
  /**
   * The box the page opens on, by its place. When the page is shown anew, one other than
   * the first takes the person there.
   */
  start?: number;
  /** The workflow that the title of its page begins with, as it is written there. */
  workflow?: string | null;
}

/** One box. */
export interface DiagramBox {
  /** What is said of it under the diagram while the person is on it. */
  about?: BrowserCell;
  /** What can be done to it, the most likely first. */
  actions?: PageAction[];
  /**
   * What stays the same when the page is shown anew, and what
   * `PageAct::rows` calls it.
   */
  id: string;
  /** The group that it is in, by its place. */
  inside?: number | null;
  /** What does its work, which its Mermaid shows by the shape. */
  kind?: DiagramKind;
  /** The line at its top. */
  name: string;
  /** The line under that, such as how it stands. A space goes between two cells. */
  state?: BrowserCell[];
}

export interface DiagramEndBox {
  box: number;
}

export interface DiagramEndGroup {
  group: number;
}

/** What an arrow begins or ends at, by its place. */
export type DiagramEnd =
  | DiagramEndBox
  | DiagramEndGroup;

/** A frame around boxes that belong together. */
export interface DiagramGroup {
  /** The group that it is in, by its place, which is before its own. */
  inside?: number | null;
  /** What stands in its edge. */
  title: string;
}

/** What does the work of a box. */
export type DiagramKind =
  | "agent"
  | "command"
  /** It asks the owner. */
  | "question"
  | NewerWord;

/** An arrow. */
export interface DiagramLink {
  from: DiagramEnd;
  to: DiagramEnd;
}

/**
 * The places the wire format of one API varies between endpoints, as the encoder
 * sees them.
 *
 * The default is the encoder's original behavior, so a request that sets none of
 * these encodes to the same bytes as before.
 */
export interface Dialect {
  /**
   * Whether a structured answer is asked for with the `responseFormat` of
   * Google's own Generate Content API, and not the older `responseJsonSchema`.
   */
  google_response_format?: boolean;
  reasoning_echo?: ReasoningEcho;
  /**
   * Whether each tool schema is rewritten to the strict form the endpoint
   * validates arguments against.
   */
  strict_tools?: boolean;
  system_role?: SystemRole;
}

/** One line of a comparison. */
export interface DiffLine {
  side: LineSide;
  /** Without its line break, and otherwise as it is in the file. */
  text: string;
  /** Whether the file ends here without a line break. */
  unended?: boolean;
}

export interface DoctorCheck {
  /** What to do about it. */
  hint?: string | null;
  /** Which check it is, such as `credentials`. */
  id: string;
  status: CheckStatus;
  /** What was found, on one line. */
  summary: string;
}

export interface DoctorReport {
  checks: DoctorCheck[];
  /** The worst of all checks. */
  status: CheckStatus;
  /** What `servo --version` prints. */
  version: string;
}

/** Show this version of a canvas, and answer once it is drawn. */
export interface DrawCanvas {
  name: string;
  version: number;
}

/** Drop a message that nobody has read yet, or that was not sent. */
export interface DropQueued {
  queue_id: QueueId;
}

/** How keys edit the line in the prompt field. */
export type EditingMode =
  /** A plain character is always text. */
  | "default"
  /** Vim-style modes: a plain character is text in INSERT and a command in NORMAL. */
  | "vim"
  | NewerWord;

/** The result of a method that answers only that it was done. */
export interface EmptyResult {
}

/** How a session that was open came to an end. */
export type Ending =
  /** It ended in order: somebody stopped it, or there was nothing left for it to do. */
  | "ended"
  /** Its host was lost. */
  | "crashed"
  | NewerWord;

export type EntryKind =
  | "folder"
  | "file"
  /** It is not followed, wherever it leads. */
  | "link"
  /** Something else, such as a socket, or a kind that this build does not know. */
  | "other"
  | NewerWord;

/**
 * A stable, wire-facing classification for an `Error`.
 *
 * Unlike the Rust enum it is open to new variants without breaking existing
 * matches: consumers serialize the code and keep the message for people.
 */
export type ErrorCode =
  /** Endpoint unreachable. */
  | "connect"
  /** Deadline exceeded. */
  | "timeout"
  /** Provider returned a non-success status. */
  | "provider_status"
  /** Provider refused the request before sending it. */
  | "provider_refused"
  /** Stream broke or ended early. */
  | "stream"
  /** Body or arguments did not decode. */
  | "decode"
  /** Child process failure. */
  | "process"
  /** Request rejected before work. */
  | "invalid"
  /** Turn asked within its own turn. */
  | "reentrant"
  /** Session writer lock held elsewhere. */
  | "locked"
  /** Secret-store failure. */
  | "secret"
  /** Plugin failure. */
  | "plugin"
  /** An app named a session that it does not have open. */
  | "not_open"
  /** An app has as many of these under way as it may. */
  | "too_many"
  /** There is no session by that name. */
  | "not_found"
  /** Something is there already. */
  | "exists"
  /** Servo keeps it from being read. */
  | "denied"
  /** It is not any more as it was read. */
  | "changed"
  /** It takes a project that its owner trusts as it is. */
  | "untrusted"
  /** Something is under way that this would get in the way of. */
  | "busy"
  /** It is off, not installed, or not for whoever asked. */
  | "not_available"
  /** Unclassified failure, including codes from a newer peer. */
  | "other"
  | NewerWord;

/**
 * The serializable wire shape of an `Error`.
 *
 * Safe to log freely: it never carries a secret value. The code is serialized
 * as a string, so a future classification reads as an unknown string rather
 * than failing the log.
 */
export interface ErrorEnvelope {
  /** What the provider said of its refusal, beside the message. */
  api_error?: ApiError | null;
  /** Stable classification. */
  code: ErrorCode;
  /** What the person can do about it, when the error knows. */
  hint?: string | null;
  /** Human-readable explanation, already safe to record. */
  message: string;
  /** The plugin that failed, for a failure of one. */
  plugin?: FailedPlugin | null;
  /** The earliest time worth another try, when the provider named one. */
  retry_after_ms?: number | null;
  /** Whether retrying the same operation could help. */
  retryable: boolean;
  /** HTTP status, for a provider refusal. */
  status?: number | null;
}

/**
 * The class of a model-endpoint failure. The spec does not enumerate these, so
 * it is an open string: a new class must not break stored logs.
 */
export type ErrorKind = string;

/** Why a rerun is being asked about. */
export interface Escalation {
  denials: Denial[];
  /** How the denied run ended. */
  exit_code?: number | null;
  /**
   * The narrow grant on offer. Absent when only an unsandboxed run would
   * get past the denials.
   */
  grant?: Capabilities | null;
  /**
   * One of the denials is a file the owner's entries refuse. A run without the
   * sandbox would touch it, so that choice is not on offer either.
   */
  guarded?: boolean;
}

/** The part of what was used that no provider counted, because a request was cut off. */
export interface Estimated {
  /**
   * What that cost, in trillionths of a US dollar. Absent when some of it has no known
   * price.
   */
  cost?: number | null;
  /** How many times a request was cut off. One that was tried again can be several. */
  requests: number;
}

export interface EventSessionCreated {
  type: "session.created";
  /** The encoder implementation serving `provider`. */
  api: string;
  /** The automation that started this session. A fork of it was started by a person. */
  automation?: AutomationRun | null;
  /** Whether it began as a chat, in a folder of its own that is no project. */
  chat?: boolean;
  cwd: string;
  /** How many spawns separate this session from one a person started. */
  depth?: number;
  executor: string;
  /**
   * The session and turn this one was copied from, when it is a fork.
   * Absent for a session started from nothing.
   */
  forked_from?: ForkedFrom | null;
  /**
   * The session whose `/handoff` wrote the first message of this one, for the owner
   * to edit. Nothing else of that session is here. A fork of this one has none.
   */
  handed_off_from?: SessionId | null;
  model: string;
  parent_id?: SessionId | null;
  plugins: PluginRef[];
  /** The configured endpoint name, not the encoder. */
  provider: string;
  /**
   * What a plugin opened it for, whose [commands for that](crate::Command::purpose) it
   * has. A fork of it has none.
   */
  purpose?: string | null;
  /**
   * The effort the session started on, when its model supports effort
   * control. Absent means the model's default or no control at all.
   */
  reasoning_effort?: ReasoningEffort | null;
  schema_version: number;
  servo_version: string;
  session_id: SessionId;
  /**
   * What the person or program used that started it. Absent for one from before this
   * was recorded, and for an agent's.
   */
  source?: SessionSource | null;
  system_prompt_blob: BlobRef;
  /**
   * What the prompt was put together from. Absent where a reader finds it in an
   * earlier record of the same prompt, and in a log written before it was kept.
   */
  system_prompt_layout?: PromptLayout | null;
  system_prompt_sha256: Sha256Hex;
}

export interface EventSessionResumed {
  type: "session.resumed";
  /** Bytes dropped from a torn tail, so a reader can say a line was lost. */
  dropped_bytes: number;
  /**
   * The executor commands run under from here on. Absent in a log written before it
   * was kept.
   */
  executor?: string | null;
  /**
   * Present only when this run's model differs from the one the log
   * recorded, which is what `-m` on a resume does.
   */
  model?: string | null;
  provider?: string | null;
  /**
   * The effort this run resumed on, when it differs from what the log
   * recorded because `--effort` named one. Absent leaves the recorded
   * effort in place.
   */
  reasoning_effort?: ReasoningEffort | null;
  /**
   * Committed events the log held when it was opened, including the ones
   * recovery synthesized.
   */
  recovered_events: number;
  /**
   * The event-log schema version that wrote this record. A resumed run's
   * `--json` stream starts here, so it is the stream's schema version too.
   * A record written before this field existed reads as the current schema.
   */
  schema_version?: number;
  servo_version: string;
  system_prompt_blob: BlobRef;
  /**
   * What the prompt was put together from. Absent where a reader finds it in an
   * earlier record of the same prompt, and in a log written before it was kept.
   */
  system_prompt_layout?: PromptLayout | null;
  system_prompt_sha256: Sha256Hex;
}

export interface EventModelChanged {
  type: "model.changed";
  /**
   * The encoder implementation serving `provider`. A switch may cross
   * encoders, and the transcript is servo's own, so it re-encodes.
   */
  api: string;
  /** For a backup, how that model failed. */
  error_kind?: ErrorKind | null;
  /** For a backup, the model that could not be reached. */
  from?: ModelRef | null;
  model: string;
  /** The configured endpoint name, not the encoder. */
  provider: string;
  /** Who or what chose it. Absent means the owner did. */
  reason?: ModelChangeReason;
}

export interface EventModelBackupSkipped {
  type: "model.backup_skipped";
  model: string;
  provider: string;
  /** Why, as the owner is told. */
  reason: string;
}

export interface EventSessionReloaded {
  type: "session.reloaded";
  /**
   * The encoder serving the session's provider from here on. A reload
   * keeps the provider and model names, and the config behind them may
   * have changed. Absent leaves the recorded one in place.
   */
  api?: string | null;
  /** The executor commands run under from here on, on the same terms. */
  executor?: string | null;
  /** The enabled plugins after the reload. */
  plugins: PluginRef[];
  /**
   * The reload also withdrew the effort override, because the reloaded
   * model does not declare it. Part of this record rather than a
   * `reasoning.changed` after it, so a log never holds the reload
   * without the withdrawal.
   */
  reasoning_effort_cleared?: boolean;
  /** That prompt's blob. */
  system_prompt_blob: BlobRef;
  /**
   * What the prompt was put together from. Absent where a reader finds it in an
   * earlier record of the same prompt, and in a log written before it was kept.
   */
  system_prompt_layout?: PromptLayout | null;
  /**
   * The sha256 of the prompt the session goes on with, which is the one it had
   * where the model can be told what changed instead.
   */
  system_prompt_sha256: Sha256Hex;
}

export interface EventPromptRenewed {
  type: "prompt.renewed";
  system_prompt_blob: BlobRef;
  system_prompt_layout: PromptLayout;
  system_prompt_sha256: Sha256Hex;
}

export interface EventReasoningChanged {
  type: "reasoning.changed";
  /**
   * The effort the next request carries, or absent to return to the
   * model's own default (or no effort control at all).
   */
  reasoning_effort?: ReasoningEffort | null;
}

export interface EventSessionRenamed {
  type: "session.renamed";
  /** The name came from the summarizer model, not from a person. */
  generated?: boolean;
  /**
   * The name as it is shown: trimmed, with no control characters, and cut
   * to the length a title is shown at.
   */
  title: string;
}

export interface EventSessionAsked {
  type: "session.asked";
  duration_ms: number;
  from: SessionId;
  /** Why there was no answer, when there was none. */
  problem?: string | null;
  question: string;
  /** What that session was called then. */
  title?: string | null;
}

export interface EventSessionQuestioned {
  type: "session.questioned";
  to: SessionId;
}

export interface EventSessionHeld {
  type: "session.held";
  from: SessionId;
  /**
   * The permission mode that the one in `limits` takes the place of, when that is
   * stricter.
   */
  instead_of?: PermissionMode | null;
  limits: SessionLimits;
  /** What that session was called then. */
  title?: string | null;
}

export interface EventSessionSent {
  type: "session.sent";
  to: SessionId;
}

export interface EventSessionReleased {
  type: "session.released";
  /** The permission mode that is in force from here on. */
  mode: PermissionMode;
}

export interface EventSessionMoved {
  type: "session.moved";
  /** Where a fork went when it was made. Absent when the owner moved the session. */
  fork?: ForkWorkspace | null;
  /** The folder it had, absolute. */
  from: string;
  /** The folder it has now, absolute. */
  to: string;
}

export interface EventForkTaken {
  type: "fork.taken";
  /** The files that were changed, by their paths in it. */
  files: string[];
  /** The commit that holds the files of the fork as they were. */
  snapshot: string;
  /** The top of the checkout they went into, absolute. */
  to: string;
}

export interface EventForkUntaken {
  type: "fork.untaken";
  /** The commit that take had. */
  snapshot: string;
}

export interface EventSessionReadOnly {
  type: "session.read_only";
}

export interface EventSessionOnlyCommand {
  type: "session.only_command";
  command: string;
}

export interface EventProjectHeld {
  type: "project.held";
  /** Whether a sandbox enforces it. */
  enforced: boolean;
  /**
   * The folders of the project that stay writable because git ignores them, relative
   * to the session's folder where they are below it.
   */
  folders: string[];
  /** Where it can write instead, before the folders. */
  places: string[];
  plugin: string;
  /** What a command that cannot write there is told. */
  why: string;
}

export interface EventProjectReleased {
  type: "project.released";
  plugin: string;
}

export interface EventUserMessage {
  type: "user.message";
  content: ContentPart[];
  /**
   * Whether the content began as a handoff that a model wrote and the owner sent.
   * `typed` is then what they asked for with it, which can be nothing, and only that
   * counts as their word.
   */
  drafted?: boolean;
  /**
   * Which bytes of `typed`, or of the text when that is absent, came from the owner's
   * keyboard or from Servo's own voice input. Absent for a message of a program and in
   * a log from before this was kept, and then nothing says that the words are theirs.
   */
  keyed?: Range_of_uint[];
  msg_id: MsgId;
  /**
   * What the message was queued as, when `message.queued` recorded it. It is no
   * longer queued from here on, and a record of its own would leave a crash
   * between the two in which the message is sent twice.
   */
  queue_id?: QueueId | null;
  /**
   * Delivered into a turn that was already running, rather than opening
   * one. Absent for the message that starts a turn, so a log written before
   * steering existed reads as it always did.
   */
  steered?: boolean;
  /**
   * What the owner typed, before hooks and expansion added to it. Absent when
   * that is all the content is, or nobody typed it.
   */
  typed?: string | null;
}

export interface EventOutsideMessage {
  type: "outside.message";
  /**
   * As the model reads it. The first and the last part are Servo's: they say where
   * the text came from, and hold a token that it cannot know. Between them are the
   * files and the text, which `outside_words` reads.
   */
  content: ContentPart[];
  /** What the sender calls the place it came from. */
  from: string;
  msg_id: MsgId;
  /** What it was queued as, as in `user.message`. */
  queue_id?: QueueId | null;
  /** Delivered into a turn that was already running, rather than opening one. */
  steered?: boolean;
}

export interface EventMessageQueued {
  type: "message.queued";
  /** The files that came with it. */
  attachments?: ContentPart[];
  /**
   * What came with it and is not its sender's, redacted. Each is an
   * `outside.message` once the message is read.
   */
  beside?: OutsideText[];
  /** Lines of files that the person selected, redacted. */
  excerpts?: Excerpt[];
  /**
   * Where in `text` the person typed the name of a file or a skill, in bytes. What
   * they name is read when the turn that carries the message starts, so only
   * `user.message` holds it.
   */
  expand?: Range_of_uint[];
  /**
   * Where the text came from, when it is not the sender's own. The model then reads
   * it as an `outside.message`.
   */
  from?: string | null;
  /** It went ahead of the turns that waited, rather than behind them. */
  front?: boolean;
  /** What came from the keyboard, as in `user.message`. */
  keyed?: Range_of_uint[];
  queue_id: QueueId;
  /**
   * The turn that was to read it, when its sender chose the `queue_id`. A sender that
   * heard no answer asks again with the same one, also after the session was closed.
   */
  reader?: TurnId | null;
  /**
   * It was left for the turn that was running, which reads it at its next round,
   * rather than for a turn of its own.
   */
  steering?: boolean;
  /** As it was typed, redacted. */
  text: string;
  /** The line as the person typed it, when `text` is not that. */
  typed?: string | null;
}

export interface EventMessageWithdrawn {
  type: "message.withdrawn";
  queue_id: QueueId;
  why: Withdrawal;
}

export interface EventSteerRefused {
  type: "steer.refused";
  turn_id: TurnId;
}

export interface EventDeveloperMessage {
  type: "developer.message";
  content: string;
  msg_id: MsgId;
  /** What it says is no longer as the system prompt has it. */
  prompt_changes?: PromptPart[];
  /**
   * Whether only the model needs it, because the owner sees what it says in another
   * way. A surface shows no line for it.
   */
  quiet?: boolean;
  /**
   * Whether it reached a turn that was already running, rather than
   * opening one.
   */
  steered?: boolean;
  trigger?: WakeTrigger | null;
}

export interface EventAgentReport {
  type: "agent.report";
  agents: ReportedAgent[];
  content: string;
  msg_id: MsgId;
}

export interface EventHookContext {
  type: "hook.context";
  /**
   * The text between two lines with a token, which
   * `hook_words` reads.
   */
  content: string;
  /** The point the hook ran at. */
  event: HookPoint;
  /** `<type>#<index>`, as `hook.completed` names it. */
  handler: string;
  msg_id: MsgId;
  /** What a person knows the hook by, such as the name of its script. */
  name: string;
  /**
   * Whether only the model needs it, because the owner sees what it is about in
   * another way. A surface shows no line for it.
   */
  quiet?: boolean;
}

export interface EventAgentDirected {
  type: "agent.directed";
  id: string;
  label: string;
  /** Whether it was started, rather than told something. */
  started: boolean;
  /** What the agent was told, redacted. */
  text: string;
}

export interface EventAgentDirections {
  type: "agent.directions";
  /** One part for each record in `directed`, in that order. */
  content: ContentPart[];
  /** The `seq` of each `agent.directed` it tells of. */
  directed: number[];
  msg_id: MsgId;
}

export interface EventTurnStarted {
  type: "turn.started";
  turn_id: TurnId;
}

export interface EventModelRequest {
  type: "model.request";
  api: string;
  attempt: number;
  body_len: number;
  body_sha256: Sha256Hex;
  /**
   * The conversation whose prompt cache the request was sent under: this
   * session's, or that of the session it was forked from or started by.
   * Recorded for an API that takes such a key.
   */
  cache_key?: string | null;
  /**
   * Whether the encoder marked the request for the provider's prompt
   * cache. Only the fact is recorded: the markers themselves are part of
   * the wire bytes and never of the transcript. Absent means no markers.
   */
  cache_markers?: boolean;
  /**
   * How long the provider keeps the cache entries `cache_markers` asked
   * for. Absent means its default.
   */
  cache_ttl?: CacheTtl | null;
  /** How many context edits were in force when the view was built. */
  context_edits?: number;
  /** The context policy that shaped the request's message view. */
  context_policy?: string | null;
  /**
   * The wire dialect the encoder wrote the request in, kept so a replay
   * builds the same bytes without asking config or the catalog again.
   * Absent means the default, which is how every earlier log reads.
   */
  dialect?: Dialect;
  encoder_version: number;
  /**
   * The output limit sent when `params` sets none, for an API that
   * requires one.
   */
  max_output_tokens?: number | null;
  /**
   * How many identified messages the transcript held when the request was
   * built.
   */
  message_count?: number;
  /**
   * The transcript message ids this request cites, as schema v1-v3
   * recorded them. Schema v4 records `message_count` and
   * `message_ids_hash` instead; old logs remain readable.
   */
  message_ids?: MsgId[];
  /** A rolling hash of the identified message ids in transcript order. */
  message_ids_hash?: number;
  /**
   * What differs between the messages sent and the ones the log gives, as
   * `{"changes":[{"at":N,"removed":N,"messages":[...]}]}`. Each change
   * puts its messages where the log's view has `removed` messages from
   * index `at` on.
   *
   * The transcript the count and hash cite is what was sent unless a
   * hook, redaction, or a context policy that cannot be replayed changed
   * it. Absent means the transcript and `context_policy` fully determine
   * the message list. Older logs cite the JSON array of every message
   * sent instead.
   */
  messages_blob?: BlobRef | null;
  model: string;
  params: { [key: string]: JsonValue };
  provider: string;
  /** The effort the request asked for, when one was in force. */
  reasoning_effort?: ReasoningEffort | null;
  req_id: ReqId;
  /**
   * How many bytes of the system prompt were marked to be cached on their
   * own, since sessions in other folders send them too. Recorded only with
   * `cache_markers`.
   */
  shared_prompt?: number | null;
  system_prompt_sha256: Sha256Hex;
  /**
   * A digest of the conversation as sent: the system prompt, the tools,
   * every message, and which reasoning went back. A later request sends
   * this reply's reasoning only where it matches. Recorded for an API that
   * rejects reasoning when anything before it changed.
   */
  thinking_digest?: Sha256Hex | null;
  /**
   * The tool list a hook left in the request, as the JSON array of the
   * `ToolDefinition` list, when the hook changed it. Absent means the
   * built-in `bash` schema.
   */
  tools_blob?: BlobRef | null;
  turn_id: TurnId;
}

export interface EventThinkingDropped {
  type: "thinking.dropped";
  req_id: ReqId;
  through: MsgId;
}

export interface EventModelRetry {
  type: "model.retry";
  /** The attempt that failed, counting from 1. */
  attempt: number;
  error_kind: ErrorKind;
  /**
   * How many attempts the request gets, counting the first. Absent on a log
   * written before it was recorded.
   */
  max_attempts?: number | null;
  /**
   * Why the attempt failed, in the words `model.error` would use. Absent on a
   * log written before it was recorded.
   */
  message?: string | null;
  req_id: ReqId;
  retry_in_ms: number;
  status?: number | null;
}

export interface EventModelResponse {
  type: "model.response";
  /** The reply's ordered blocks, with any provider metadata each carries. */
  blocks: AssistantBlock[];
  finish_reason: FinishReason;
  interrupted: boolean;
  latency_ms: number;
  msg_id: MsgId;
  /**
   * The structured entries of this reply's reasoning, verbatim, for an
   * endpoint that sends them. The next request echoes them back unchanged
   * where its dialect asks for that, so they are recorded rather than
   * rebuilt from the reasoning blocks.
   */
  reasoning_details?: JsonValue[] | null;
  /**
   * The field the reasoning arrived in, when not `reasoning_content`, so a
   * resumed session echoes it the way the live one did.
   */
  reasoning_field?: ReasoningField | null;
  /**
   * The blob holding Servo's decoded reply shape, written by schema
   * v1-v3. Schema v4 records only `reply_sha256`: the inline blocks,
   * finish reason, and usage already hold the reply, so storing it twice
   * spent a file and an fsync per round. The alias keeps old `raw_blob`
   * logs readable.
   */
  reply_blob?: BlobRef | null;
  /**
   * The sha256 of the canonical parsed reply (`ParsedReply` JSON bytes),
   * recorded without storing those bytes a second time.
   */
  reply_sha256?: Sha256Hex | null;
  req_id: ReqId;
  /**
   * Who the endpoint says served this reply. Event-only: it is a fact
   * about the wire reply, not part of what the transcript replays.
   */
  served?: ServedBy | null;
  /**
   * How long the model spent reasoning, in milliseconds: the window
   * between its first thought and the first thing it said after thinking.
   * `None` when the reply carried no reasoning at all, or when it was read
   * back from a log that predates the measurement.
   *
   * One field records one window. A turn that thinks, answers and thinks
   * again spends more windows than this, and the ones after the first are
   * only ever seen live: a resumed surface draws the first, which is the
   * answer to how long this reply's reasoning took.
   */
  thought_ms?: number | null;
  usage: Usage;
}

export interface EventModelSideRequest {
  type: "model.side_request";
  /** How long the provider was asked to keep what the request wrote to its cache. */
  cache_ttl?: CacheTtl | null;
  finish_reason: FinishReason;
  latency_ms: number;
  model: string;
  provider: string;
  /** What it was for, such as `compaction`. */
  purpose: string;
  req_id: ReqId;
  usage: Usage;
}

export interface EventModelUnfinished {
  type: "model.unfinished";
  cache_ttl?: CacheTtl | null;
  model: string;
  provider: string;
  /** As in `model.side_request`. Absent for a request of the conversation. */
  purpose?: string | null;
  /**
   * That of the `model.request`, or a new one for a request beside the
   * conversation.
   */
  req_id: ReqId;
  /** An estimate, except for what the provider had already said. */
  usage: Usage;
}

export interface EventModelError {
  type: "model.error";
  error_kind: ErrorKind;
  message: string;
  req_id: ReqId;
  status?: number | null;
}

export interface EventToolStarted {
  type: "tool.started";
  /**
   * Why it was let run. Absent when a plugin answered the question about it, and in
   * a log that was written before this was recorded.
   */
  allowed?: Allowance | null;
  call_id: CallId;
  command: string;
  /**
   * The model's one-line, human-readable label for the command. It is what
   * a person reads instead of the command text.
   */
  description: string;
  shell?: string | null;
  timeout_s: number;
}

/** How a command ended, shared by `tool.finished` and `shell.finished`. */
export interface EventToolFinished {
  type: "tool.finished";
  /** What hooks recorded about the result, after redaction. */
  annotations?: OutputAnnotation[];
  binary: boolean;
  call_id: CallId;
  cwd?: string | null;
  duration_ms: number;
  exit_code?: number | null;
  interrupted: boolean;
  /**
   * The background job the command goes on as, when it reached the default time
   * limit. It has not ended, so it has neither an exit code nor a signal.
   */
  job?: string | null;
  output_bytes: number;
  output_inline: string;
  output_lines: number;
  output_path?: string | null;
  /**
   * The pictures that its commands handed to the model, which reads them after the
   * output.
   */
  parts?: ContentPart[];
  /** Its name. */
  shell?: string | null;
  /** The folder its next command starts in. */
  shell_cwd?: string | null;
  /** The shell that was dropped to make room for this one. */
  shell_replaced?: string | null;
  /**
   * The named shell the call ran in started clean, because the session
   * held nothing under that name.
   */
  shell_reset: boolean;
  /** Why the command's folder and variables were not kept, when they were not. */
  shell_unsaved?: string | null;
  /** POSIX signal number when the command was killed. */
  signal?: number | null;
  timed_out: boolean;
}

export interface EventToolVetoed {
  type: "tool.vetoed";
  call_id: CallId;
  /**
   * What the model reads of it, which starts with `Not run:`. A log from before this
   * was written down has none, and there the model read
   * `denied by <plugin>: <reason>`.
   */
  content?: string | null;
  /** The plugin that refused it, by id. */
  plugin: string;
  /** Why, in the plugin's own words. */
  reason: string;
}

export interface EventShellStarted {
  type: "shell.started";
  command: string;
  shell_id: CallId;
  timeout_s: number;
}

/** How a command ended, shared by `tool.finished` and `shell.finished`. */
export interface EventShellFinished {
  type: "shell.finished";
  binary: boolean;
  /** The command as it was recorded, after redaction. */
  command: string;
  duration_ms: number;
  exit_code?: number | null;
  interrupted: boolean;
  /**
   * The background job the command goes on as, when it reached the default time
   * limit. It has not ended, so it has neither an exit code nor a signal.
   */
  job?: string | null;
  /**
   * The message this result folds to, so `context.edit` can drop or
   * summarize it.
   */
  msg_id: MsgId;
  output_bytes: number;
  output_inline: string;
  output_lines: number;
  output_path?: string | null;
  shell_id: CallId;
  /** POSIX signal number when the command was killed. */
  signal?: number | null;
  timed_out: boolean;
}

export interface EventPluginError {
  type: "plugin.error";
  message: string;
  plugin: string;
  point: HookPoint;
}

export interface EventHookCompleted {
  type: "hook.completed";
  duration_ms: number;
  event: HookPoint;
  handler: string;
  outcome: string;
  reason?: string | null;
}

export interface EventMcpElicitationRequested {
  type: "mcp.elicitation.requested";
  message: string;
  mode: string;
  request_id: string;
  server: string;
}

export interface EventMcpElicitationResolved {
  type: "mcp.elicitation.resolved";
  action: string;
  mode: string;
  reason?: string | null;
  request_id: string;
  server: string;
  source: string;
}

export interface EventChildSpawned {
  type: "child.spawned";
  /** The id of the agent this session belongs to, when it is one. */
  agent_id?: string | null;
  child_id: SessionId;
  kind: ChildKind;
  /**
   * The spec it was started with, typed so readers do not parse an
   * unvalidated JSON value.
   */
  spec: ChildSpawnSpec;
}

export interface EventAgentQueued {
  type: "agent.queued";
  id: string;
  label: string;
  spec: ChildSpawnSpec;
}

export interface EventAgentEnded {
  type: "agent.ended";
  /** Its session. Absent for an agent that never got one. */
  child_id?: SessionId | null;
  id: string;
  /**
   * Whether nothing is owed to this session about it: the call that started
   * it printed the answer, or this session stopped it itself. Otherwise an
   * `agent.report` that names it has to follow.
   */
  reported: boolean;
  state: AgentState;
  /** The turn that ended. Absent when none ran. */
  turn?: TurnId | null;
}

/** One `context.edit` the log recorded, in the shape a context policy reads it. */
export interface EventContextEdit {
  type: "context.edit";
  msg_ids: MsgId[];
  op: ContextOp;
  /**
   * The plugin whose pin it sets or withdraws. Only that plugin can withdraw one, and
   * `text` then says what the pinned messages have, for whoever tries to.
   */
  owner?: string | null;
  /** The summary, for `ContextOp::Summarize`, or what a pin of a plugin is for. */
  text?: string | null;
}

export interface EventTurnFinished {
  type: "turn.finished";
  reason: TurnReason;
  stopped_by?: StoppedBy | null;
  turn_id: TurnId;
}

export interface EventCommandReaped {
  type: "command.reaped";
  outcome: ReapOutcome;
  /** The process group the record named. */
  pid: number;
  /** Why nothing was signalled. Present exactly when `unverified`. */
  reason?: string | null;
  /**
   * The descendant session the group belonged to. Present only when the
   * group was one a resumed session settled on behalf of a descendant;
   * absent means the command was this session's own.
   */
  session_id?: SessionId | null;
}

export interface EventCommandInvoked {
  type: "command.invoked";
  argv: string[];
  call_id?: CallId | null;
  invocation_id: InvocationId;
  name: string;
}

export interface EventCommandFinished {
  type: "command.finished";
  duration_ms: number;
  exit_code: number;
  invocation_id: InvocationId;
}

export interface EventApprovalRequested {
  type: "approval.requested";
  approval_id: ApprovalId;
  call_id: CallId;
  /** What is being asked, typed rather than an open string. */
  detail: Escalation;
}

export interface EventApprovalResolved {
  type: "approval.resolved";
  approval_id: ApprovalId;
  by: ApprovalBy;
  decision: ApprovalDecision;
}

export interface EventPermissionReviewed {
  type: "permission.reviewed";
  /** Empty when the review failed or none was made. */
  answers?: ReviewAnswer[];
  /** The call the line belongs to. Absent for a job. */
  call_id?: CallId | null;
  /** How much the reviewer was shown. */
  context: ReviewContext;
  /** What went wrong, for a review that failed. */
  error?: string | null;
  /** The probability from which a decision model's answer counted as a yes. */
  flag_above?: number | null;
  latency_ms: number;
  /** The whole line, after redaction. */
  line: string;
  /** Why it was flagged. */
  reason?: string | null;
  /** The `model.side_request` records of the review. */
  req_ids?: ReqId[];
  result: ReviewResult;
  /** The version of the questions' wording. 0 when none was asked. */
  wording?: number;
}

export interface EventPermissionRequested {
  type: "permission.requested";
  /**
   * The agent that asks, when the question comes from one below the session
   * that records it.
   */
  agent?: AskingAgent | null;
  /**
   * The call the line belongs to. Absent for a Servo command that was
   * invoked outside a call the session is still running.
   */
  call_id?: CallId | null;
  /**
   * The commands and files that raised the question. For a line that could
   * not be read, the ones that were found in it, which may be none.
   */
  items?: PermissionItem[];
  /** The whole line, after redaction. */
  line: string;
  permission_id: PermissionId;
  /**
   * The line already ran once and was stopped at a guarded file, so
   * allowing it runs the whole of it again.
   */
  rerun?: boolean;
  /** The named shell the line runs in. */
  shell?: AskingShell | null;
  /**
   * Why the line could not be read. It can then only be refused or run
   * once, because no glob describes it.
   */
  unreadable?: string | null;
  /** The view of an MCP server that asks, when one does. */
  view?: AskingView | null;
}

export interface EventPermissionResolved {
  type: "permission.resolved";
  answer: PermissionDecision;
  by: ApprovalBy;
  /** Which bytes of `reason` came from the owner's keyboard, as in `user.message`. */
  keyed?: Range_of_uint[];
  permission_id: PermissionId;
  /** Why it was refused, in the words of whoever refused it. */
  reason?: string | null;
}

export interface EventPermissionRemembered {
  type: "permission.remembered";
  access?: PermissionAccess | null;
  kind: PermissionKind;
  pattern: string;
}

export interface EventPermissionForgotten {
  type: "permission.forgotten";
  access?: PermissionAccess | null;
  /** Absent when everything was taken back. */
  kind?: PermissionKind | null;
  /** Absent when everything was taken back. */
  pattern?: string | null;
}

export interface EventPermissionModeChanged {
  type: "permission.mode_changed";
  mode: PermissionMode;
}

export interface EventBudgetChanged {
  type: "budget.changed";
  /** Millionths of a US dollar. Absent for no limit. */
  cost_micros?: number | null;
}

export interface EventGrantRequested {
  type: "grant.requested";
  /**
   * The agent that asks, when it comes from one below the session that
   * records it.
   */
  agent?: AskingAgent | null;
  /** The call that asked, when a live model call did. */
  call_id?: CallId | null;
  grant_id: GrantId;
  request: GrantRequest;
}

export interface EventGrantResolved {
  type: "grant.resolved";
  by: ApprovalBy;
  decision: GrantDecision;
  grant_id: GrantId;
}

export interface EventGrantForgotten {
  type: "grant.forgotten";
  /** Absent, as `site` is then, when every session grant was taken back. */
  port?: number | null;
  site?: string | null;
}

/** What a surface shows of a question beside its words. */
export interface EventQuestionRequested {
  type: "question.requested";
  /** What each choice does, in the order of the choices. Empty when they say it themselves. */
  about?: string[];
  /**
   * The agent that asks, when it comes from one below the session that
   * records it.
   */
  agent?: AskingAgent | null;
  /** Whether a free-form answer may be empty or whitespace-only. */
  allow_blank?: boolean;
  /**
   * The sentence of the question that asks, word for word, when more stands around it than
   * a person reads at once. Only what wrote the question says it, so that no text from
   * elsewhere in it can pass for what is asked.
   */
  asks?: string | null;
  /**
   * The call that asks. For an agent's it is the agent's number and its call, such as
   * `2/call_7`, which is no call of the session that records it.
   */
  call_id: CallId;
  choices?: string[];
  /** What the key that refuses does, such as `Back`. */
  decline?: string | null;
  /** What to say of each choice while the owner is on it, in the order of the choices. */
  details?: string[];
  /** The choice that is selected first, counted from 0. */
  first?: number;
  /**
   * The heading that each choice stands under, in the order of the choices. Choices that
   * follow each other under the same one share it, and an empty one is none.
   */
  groups?: string[];
  /**
   * Whether it waits on when the turn that runs beside it ends, because no call of that
   * turn asked it. The host says so.
   */
  is_beside?: boolean;
  /**
   * Whether the model works on while it waits. It then outlives its call, its turn,
   * and the process.
   */
  later?: boolean;
  /** What there is to know before answering, under the question's words. */
  lines?: QuestionLine[];
  /**
   * Whether the words of the question, its `details`, and its `previews` are Markdown as
   * GitHub reads it in a comment, which keeps line breaks, with `mermaid` fences for
   * diagrams. Otherwise they are plain text.
   */
  markdown?: boolean;
  multiple?: boolean;
  /** Whether a free-form answer is one line. */
  one_line?: boolean;
  /** Whether the choices are all there is to answer, so that no field offers more. */
  only_choices?: boolean;
  /** Whether the owner may answer in their own words instead of with a choice. */
  own_words?: boolean;
  page?: QuestionPage | null;
  /**
   * The choices that are picked before the owner changes anything, counted from 0. Only a
   * question that takes several has any.
   */
  picked?: number[];
  /**
   * What each choice looks like, such as code or a layout, in the order of the choices.
   * An empty one is none. It is Markdown where `markdown` says so, and
   * otherwise shown exactly as it is, but for a [fence](preview_of) around all of it.
   */
  previews?: string[];
  question: string;
  question_id: QuestionId;
  /**
   * The choice that the asker would take, counted from 0. It only sets a label: where the
   * selection starts is `first`.
   */
  recommended?: number | null;
  /** Whether the warning says what was wrong with the answer before. */
  refused?: boolean;
  /**
   * Whether the answer is a secret, so that the field shows only how much was typed. A
   * surface that cannot hide it does not show the question.
   */
  secret?: boolean;
  /** The questions that are asked together, when it is several. */
  steps?: QuestionStep[];
  /** What the key that answers does, in a word or two, such as `Check`. */
  submit?: string | null;
  title?: string | null;
  /** One line on what is not as usual about it, which stands out. */
  warning?: string | null;
  /** The workflow that the title begins with, as it is written there. */
  workflow?: string | null;
}

/**
 * What the owner said to a question that [waited](QuestionRequest::later), as the model
 * reads it and as a person is shown it. It has no secret that Servo knows.
 */
export interface EventQuestionAnswered {
  type: "question.answered";
  /** The answer. `None` when there is none, as when the owner declined. */
  answer?: string | null;
  /** The words of the question, which are the model's. */
  asked: string;
  /** What the model reads, which names the question. */
  content: string;
  msg_id: MsgId;
  question_id: QuestionId;
  /** What the question is called. */
  title?: string | null;
  /** Whether nobody was there to answer, so that the owner said nothing. */
  unattended?: boolean;
}

export interface EventQuestionResolved {
  type: "question.resolved";
  outcome: QuestionOutcome;
  question_id: QuestionId;
  /**
   * For one that waited while the model worked: what the model is told with its next
   * request, in a `question.answered`. A log without that still owes it to the model.
   */
  said?: LateAnswer | null;
}

export interface EventSessionWarning {
  type: "session.warning";
  code: string;
  /**
   * How to resolve it. Absent only on a warning written before hints
   * became required; read such a record as a plain remark.
   */
  hint?: string | null;
  message: string;
}

export interface EventSessionNotice {
  type: "session.notice";
  kind: string;
  message: string;
  /**
   * The ids of the models that `message` names, of the provider that is asked. A
   * surface can show the names a person knows them by instead.
   */
  models?: string[];
}

/** The checked answer of a run: its value, or why it does not fit. */
export interface EventRunResult {
  type: "run.result";
  /** What the model said instead, when it does not fit: empty when it said nothing. */
  answer?: string | null;
  /** Why it does not fit. */
  errors?: AnswerError[];
  /** Whether the answer fits the schema. */
  valid: boolean;
  /** The answer, when it fits. An answer of `null` is one too. */
  value?: JsonValue;
}

/**
 * What a run holds its session to until it ends. After that the session has what its
 * config says again.
 */
export interface EventRunStarted {
  type: "run.started";
  /**
   * How requests to go past the sandbox are answered, when whoever started the run
   * said so.
   */
  approve?: ApprovalPolicy | null;
  /** How long a question waits before it is refused, also while somebody is there. */
  ask_timeout_ms?: number | null;
  /** The automation whose run it is, when one started it. */
  automation?: AutomationRun | null;
  /** What started the run, in the words of whoever did. */
  from?: string | null;
  /** What the session and everything below it may spend. */
  limits?: SpendLimits;
  /**
   * How long the run may work, without the time in which a question of it
   * waits for the owner. After a crash it starts over with the session.
   */
  max_active_ms?: number | null;
  /** How long the run may take, counted from when it began. */
  max_time_ms?: number | null;
  /**
   * Whether its commands get no network, whatever the config allows. A sandbox has to be
   * there to hold them to it.
   */
  offline?: boolean;
  /** What becomes of a question. Absent when whoever started the run did not say. */
  on_ask?: OnAsk | null;
  /** The JSON Schema the answer has to fit. */
  output_schema?: { [key: string]: JsonValue } | null;
  /**
   * The mode of the run, in a session that has one of its own: the stricter of the two
   * holds. What the owner allowed in the session before the run does not count in it, and
   * neither does what they said there.
   */
  permissions?: PermissionMode | null;
  /** Which ends the owner is told of. Absent for what their config says. */
  tells?: RunTells | null;
}

export interface EventRunEnded {
  type: "run.ended";
  reason: TurnReason;
  /** Whether its answer fits the schema it was given. */
  result?: AnswerResult | null;
  /** What stopped it, when something did. */
  stopped_by?: StoppedBy | null;
  /** Its last turn. Absent when it had none. */
  turn_id?: TurnId | null;
}

export interface EventPluginEvent {
  type: "plugin.event";
  data: JsonValue;
  kind: string;
  plugin: string;
}

/**
 * Broadcast only: input steered into `from_turn` was not read by it and now
 * opens `turn_id` as the next turn.
 */
export interface EventSteeringRequeued {
  type: "steering.requeued";
  from_turn: TurnId;
  turn_id: TurnId;
}

/** Broadcast only: the streamed reasoning, text, and tool-call fragments. */
export interface EventModelDelta {
  type: "model.delta";
  /**
   * Which block of the reply `reasoning` or `text` belongs to, for an
   * endpoint that says: pieces of one kind with the same number join.
   */
  block?: number | null;
  /** Provider metadata for the chunk that carried this delta. */
  opaque?: ProviderOpaque | null;
  /** What the model is thinking before it answers. */
  reasoning?: string | null;
  req_id: ReqId;
  text?: string | null;
  tool_call_delta?: ToolCallDelta | null;
}

/** Broadcast only: output as it arrives. */
export interface EventToolOutput {
  type: "tool.output";
  call_id: CallId;
  data: string;
}

/** Broadcast only: a command's output as it arrives, already redacted. */
export interface EventShellOutput {
  type: "shell.output";
  data: string;
  shell_id: CallId;
}

/**
 * Broadcast only: something a plugin is busy with now. The `session.notice` or
 * warning that says how it went takes its place, so it is never logged: a log
 * must not say that something is running which no longer is.
 */
export interface EventSessionProgress {
  type: "session.progress";
  kind: string;
  message: string;
}

/**
 * Broadcast only: the messages that wait to be read, whole, each time the list
 * changes.
 */
export interface EventQueueChanged {
  type: "queue.changed";
  queue: QueuedInput[];
  /** Those left from when the session was last open, which wait for a person. */
  unsent?: UnsentInput[];
}

/**
 * Broadcast only: the session needs its owner, stopped with an error, or has
 * finished. A session with nobody to tell, such as a headless run's, sends none.
 */
export interface EventSessionAttention {
  type: "session.attention";
  /** How many agents of the session ended during the work, on `finished`. */
  agents?: number | null;
  kind: string;
  /**
   * What to show, which is one of a few fixed lines and never holds a command, a
   * question, or an answer.
   */
  line: string;
  /**
   * How long the work took, on `finished`: from the owner's last message that was
   * read, by the session or by an agent, or from the last agent they started.
   */
  work_ms?: number | null;
}

/** What every form of Event has. */
export interface EventCommon {
  seq?: number | null;
  /**
   * RFC 3339 UTC with millisecond precision. The core stamps it, so this
   * crate stays clock-free.
   */
  ts?: string | null;
}

/**
 * One line of `events.jsonl` and of the live broadcast.
 *
 * `seq` is present exactly when the event was committed to the log, so a
 * transient delta carries neither `seq` nor `ts`.
 */
export type Event = EventCommon & (
  | EventSessionCreated
  | EventSessionResumed
  | EventModelChanged
  | EventModelBackupSkipped
  | EventSessionReloaded
  | EventPromptRenewed
  | EventReasoningChanged
  | EventSessionRenamed
  | EventSessionAsked
  | EventSessionQuestioned
  | EventSessionHeld
  | EventSessionSent
  | EventSessionReleased
  | EventSessionMoved
  | EventForkTaken
  | EventForkUntaken
  | EventSessionReadOnly
  | EventSessionOnlyCommand
  | EventProjectHeld
  | EventProjectReleased
  | EventUserMessage
  | EventOutsideMessage
  | EventMessageQueued
  | EventMessageWithdrawn
  | EventSteerRefused
  | EventDeveloperMessage
  | EventAgentReport
  | EventHookContext
  | EventAgentDirected
  | EventAgentDirections
  | EventTurnStarted
  | EventModelRequest
  | EventThinkingDropped
  | EventModelRetry
  | EventModelResponse
  | EventModelSideRequest
  | EventModelUnfinished
  | EventModelError
  | EventToolStarted
  | EventToolFinished
  | EventToolVetoed
  | EventShellStarted
  | EventShellFinished
  | EventPluginError
  | EventHookCompleted
  | EventMcpElicitationRequested
  | EventMcpElicitationResolved
  | EventChildSpawned
  | EventAgentQueued
  | EventAgentEnded
  | EventContextEdit
  | EventTurnFinished
  | EventCommandReaped
  | EventCommandInvoked
  | EventCommandFinished
  | EventApprovalRequested
  | EventApprovalResolved
  | EventPermissionReviewed
  | EventPermissionRequested
  | EventPermissionResolved
  | EventPermissionRemembered
  | EventPermissionForgotten
  | EventPermissionModeChanged
  | EventBudgetChanged
  | EventGrantRequested
  | EventGrantResolved
  | EventGrantForgotten
  | EventQuestionRequested
  | EventQuestionAnswered
  | EventQuestionResolved
  | EventSessionWarning
  | EventSessionNotice
  | EventRunResult
  | EventRunStarted
  | EventRunEnded
  | EventPluginEvent
  | EventSteeringRequeued
  | EventModelDelta
  | EventToolOutput
  | EventShellOutput
  | EventSessionProgress
  | EventQueueChanged
  | EventSessionAttention
);

/**
 * Lines of a text file, or of a change to one, that a person selected and sends with a
 * message. The session puts them after the text of the message.
 */
export interface Excerpt {
  /** The number of the first line, from 1. */
  first: number;
  last: number;
  /** Whether a change removed them, so that the file does not have them. */
  old?: boolean;
  /**
   * Whether `text` is only a part of those lines, in the words that the person saw. A
   * formatted file shows them without its marks.
   */
  part?: boolean;
  /**
   * The file, inside the folder the session works in. Absolute for a text from outside of it
   * that the person gave whole.
   */
  path: string;
  /**
   * The lines as the person saw them. The session opens the file only to tell the model
   * if it has other ones there by now.
   */
  text: string;
}

/** What a session is written down as. */
export type ExportFormat =
  /** The conversation, for reading. */
  | "markdown"
  /** The session's log, one event on each line. */
  | "json"
  | NewerWord;

/**
 * Write a session down in a new file that only the owner can read. Secrets that Servo knows
 * are taken out. Others can still be in it, which the app has to say.
 */
export interface ExportSession {
  format?: ExportFormat;
  id: SessionId;
  /**
   * The file, which must not exist. One that is not absolute is in the exports of Servo's
   * home. Left out, it is named after the title, there too.
   */
  out?: string | null;
  /** Whether Markdown has what the model thought. The log always has it. */
  thinking?: boolean;
}

/** The picture of somebody on GitHub. It is empty when there is none to show. */
export interface Face {
  data_b64?: string | null;
  /** What the bytes are: `image/png`, `image/jpeg`, `image/gif`, or `image/webp`. */
  media_type?: string | null;
}

/** Which plugin an `ErrorEnvelope` is of, and where it failed. */
export interface FailedPlugin {
  id: string;
  /** The point or command, when known. */
  point?: string | null;
}

/** What to do about the failure that `Block::text` has. */
export interface FailureBlock {
  /**
   * What went wrong with the model, in the words of `error_kind` in `model.error`:
   * `invalid_key`, `quota`, `rate_limit`, `overloaded`, `connect`, `context_length`,
   * `no_model`, and others. Absent when it was not the model that failed.
   */
  cause?: ErrorKind | null;
  hint?: string | null;
  model?: string | null;
  /** The provider and the model that it is about. */
  provider?: string | null;
  /** Whether the same message can go through when it is sent again as it is. */
  retryable?: boolean;
}

/** What is in a file, when an app can show it. */
export interface FileContent {
  bytes: number;
  /** Base64 of a `ContentKind::Picture` and every file to upload. */
  data_b64?: string | null;
  kind: ContentKind;
  /** How many lines the text has. */
  lines?: number | null;
  /** Such as `image/png`, for a `ContentKind::Picture` and every file to upload. */
  media_type?: string | null;
  /** The hash of its bytes in lower-case hex, for a text or a picture. */
  sha256?: string | null;
  /** All of it, for a `ContentKind::Text`. */
  text?: string | null;
}

/** By these lines. None when only its name or its permissions changed. */
export interface FileDiffHunks {
  kind: "hunks";
  hunks: Hunk[];
}

/** It has no lines to compare. */
export interface FileDiffBinary {
  kind: "binary";
}

/** Its [filter](ChangedFile::filtered) is not run. */
export interface FileDiffFiltered {
  kind: "filtered";
}

/** It is longer than `MOST_BYTES`, or more than `MOST_LINES` of it changed. */
export interface FileDiffTooLarge {
  kind: "too_large";
}

/** How one file differs. */
export type FileDiff =
  | FileDiffHunks
  | FileDiffBinary
  | FileDiffFiltered
  | FileDiffTooLarge;

export interface FileEntry {
  /** How large a file is. */
  bytes?: number | null;
  /** Whether it is one of those that Servo keeps from being read. */
  denied?: boolean;
  /** Whether git ignores it. */
  ignored?: boolean;
  kind: EntryKind;
  name: string;
}

/** What is in a folder: folders first, and at most 1,000 in one answer. */
export interface FileList {
  entries: FileEntry[];
  /** Whether others come after these. */
  more?: boolean;
}

/** A stretch of a file of a project. */
export interface FilePart {
  /** How many bytes the whole file has. */
  bytes: number;
  /** Base64 of this part alone. It is empty from the end of the file on. */
  data_b64: string;
  /** Another one once the file changes. It says nothing else. */
  version: string;
}

/** A file that a message can carry. */
export interface FileToAttach {
  /**
   * A text, which a message names with an `@`. All others, a PDF and a recording among them,
   * have their `media_type` and `data_b64`, to upload.
   */
  content: FileContent;
  name: string;
  /** Where it is: from the folder on, or absolute for one outside of it. */
  path: string;
}

/** These of the watched files and folders changed. */
export interface FilesChanged {
  paths: string[];
  root: string;
}

/**
 * Show a form that a slash command needs filled in, and answer with what the person made
 * of it.
 */
export interface FillIn {
  form: InputForm;
}

/**
 * Put `text` in the field the person types in, as if they had typed it, unless something is
 * in it. It comes once the command has succeeded.
 */
export interface FillPrompt {
  /** Whether it counts as pasted, so that a `!`, a `/`, or an `@` in it is only a character. */
  pasted?: boolean;
  text: string;
}

/** What the person made of an `InputForm`. */
export interface FilledInputs {
  /** Whether they sent it. They backed out otherwise, and `values` is how far they were. */
  sent: boolean;
  /** The values of each input that has any, by its name. */
  values?: { [key: string]: string[] };
}

/** Find files and folders of a project by their names. */
export interface FindFiles {
  /**
   * Find files alone, hidden ones too, first by their own names and then by those of
   * their folders.
   */
  by_name?: boolean;
  /** Also find what git ignores, after the rest. */
  ignored?: boolean;
  /** As `ListFiles::root`. */
  root: string;
  text: string;
}

/** Look for text in everything behind the rows of a browser. */
export interface FindInPage {
  page_id: number;
  text: string;
}

/**
 * Find out which of `names` are files, folders, commits, or branches of the project around
 * `folder`, as a reply writes them. Nothing that they name is read or run.
 *
 * `folder` is one that `ListBranches` takes.
 */
export interface FindNamed {
  folder: string;
  /** At most 200, and none with the lines of a file after it. */
  names: string[];
}

/** Fetch what `source` names, for the owner to look at. Nothing of it runs. */
export interface FindPackage {
  /** The folder that a source like `./mine` is in. */
  cwd?: string | null;
  /** Which one of a list. */
  name?: string | null;
  /** As `servo plugin add` takes it: a repository, an address, or a folder. */
  source: string;
}

/**
 * Look for the version that an installed Agent Plugin may have now. One whose files were
 * changed gets those back that were approved.
 */
export interface FindPackageUpdate {
  /** The newest one, whatever the days that a version has to have been known. */
  latest?: boolean;
  name: string;
}

/** Look for text in everything behind the rows, whatever its case. */
export interface FindRecords {
  inspect: string;
  text: string;
}

/**
 * Find the issues and pull requests that finish a number, as `complete` does in a session, for
 * a message that starts one. It answers at once with what is known: an app asks again while
 * `reading` says that more is on its way.
 */
export interface FindReferences {
  /** As `Workspace::root` has it, or a worktree of one. */
  root: string;
  /** The digits typed after the `#`. */
  typed: string;
}

/**
 * Why the model stopped. Providers report reasons servo does not enumerate, so
 * this is an open string rather than an enum that would reject them.
 */
export type FinishReason = string;

/** The first message of a session that a command opens. */
export interface FirstMessage {
  text: string;
  /** The part of it that the owner wrote. The rest is not taken for their word. */
  typed?: string;
}

/** Folders, without hidden ones and without any file. */
export interface FolderList {
  folders: ListedFolder[];
  /** Whether there are more than the 1,000 that are listed. */
  more?: boolean;
}

/** A folder that the calls about files take from here on. */
export interface FolderRoot {
  /** The folder as it really is, with every link followed. */
  root: string;
}

/** What came of `TrustFolder`. */
export interface FolderTrust {
  /** What the owner has to be asked. Without it a session can be opened there. */
  needs?: TrustNeed | null;
}

/** Take back that the browser may open a site for a project. */
export interface ForgetBrowserSite {
  project: string;
  site: string;
}

export interface ForkAnswerMade extends NewFork {
  kind: "made";
}

/**
 * Nothing was made. The files are not those of that turn, so the person chooses, and the
 * app asks again with `files`.
 */
export interface ForkAnswerChoose extends ForkStart {
  kind: "choose";
}

/** What came of asking for a fork. */
export type ForkAnswer =
  | ForkAnswerMade
  | ForkAnswerChoose;

/**
 * What is new in a fork that has a worktree of its own, for a person to look at before it
 * is taken.
 */
export interface ForkChanges {
  /** The branch it works on. */
  branch: string;
  /** What still runs in either session and may be writing files, as a sentence. */
  busy?: string | null;
  /**
   * What differs from what the fork started with, or from what was taken last. Empty when
   * nothing is new.
   */
  files: ChangedFile[];
  /** What changed and is never taken: submodules, and files that configure Servo. */
  left_out: string[];
  /** The files that do not fit what is in `to` now. With any, nothing can be taken. */
  misfits: string[];
  /** What a take is told that the person saw. Only whoever made it knows what it means. */
  seen: string;
  /** The fork. */
  session: SessionId;
  /** The checkout it was forked from, which the changes go into. */
  to: string;
}

/** Which files a fork starts with. */
export type ForkFiles =
  /** As they were at the end of the turn it is forked at. */
  | "turn"
  /** As they are now. */
  | "now"
  | NewerWord;

/**
 * Copy a session up to a turn that finished into a new one, with a worktree of its own where
 * there can be one.
 */
export interface ForkSession {
  /** Which files it starts with, once the person has chosen. */
  files?: ForkFiles | null;
  /** Work in the same folder, and make no worktree. */
  here?: boolean;
  id: SessionId;
  /** The turn it ends on, counted from 1. Left out, it is the latest that finished. */
  turn?: number | null;
}

/** What a person chooses between when a session went on after the turn it is forked at. */
export interface ForkStart {
  /**
   * The files that are not as that turn left them. With none, and `unknown` absent, there
   * is nothing to choose.
   */
  changed: ChangedFile[];
  /** The turn the fork ends on, counted from 1. */
  turn: number;
  /**
   * Why the files as that turn left them are not known, as the end of a sentence. The
   * fork can then only start with the files as they are now.
   */
  unknown?: string | null;
}

/** They were brought into the files the fork was made from, as `fork.taken` says. */
export interface ForkTakeTaken {
  kind: "taken";
  files: string[];
  snapshot: string;
  to: string;
}

/** The take of `snapshot` was reversed, as `fork.untaken` says. */
export interface ForkTakeUntaken {
  kind: "untaken";
  snapshot: string;
}

/** What became of the changes of a fork, for the log of that fork. */
export type ForkTake =
  | ForkTakeTaken
  | ForkTakeUntaken;

/** The files that were taken from a fork, or put back. */
export interface ForkTaken {
  /** The branch of the fork. */
  branch: string;
  files: string[];
  /** What else the person should know, such as what was left out. */
  notes?: string[];
  /** The checkout they are in, or were. */
  to: string;
}

/** Where a fork works, and what its files started as. */
export interface ForkWorkspace {
  /**
   * The source's `HEAD`, when `start` is a commit Servo made of the changes that were not
   * committed there. Absent when the branch started at `HEAD`.
   */
  base?: string | null;
  /** The branch of that worktree. */
  branch?: string | null;
  /** Which files it started with. */
  files: ForkedFiles;
  /**
   * The files that git ignores and that were copied all the same, or the folders they are
   * in when they are many.
   */
  included?: string[];
  /** The folder its source worked in, absolute. */
  source: string;
  /** The commit that branch started at. */
  start?: string | null;
  /**
   * The root of the git worktree that was made for it, absolute. The session itself
   * can work in a folder below it.
   */
  worktree?: string | null;
}

/** Which files a fork started with. */
export type ForkedFiles =
  /** A copy of its source's as the turn it was forked at left them. */
  | "turn"
  /** A copy of its source's as they were when the fork was made. */
  | "now"
  /** None of its own: it works in its source's folder. */
  | "here"
  | NewerWord;

/**
 * Where a fork was cut from: the session it copied and the turn it ends on.
 *
 * The fork holds its own copy of everything before the cut, so this is lineage
 * to show a person, not a reference a resume follows: a fork whose source is
 * gone still resumes.
 */
export interface ForkedFrom {
  /** The session the whole line of forks began with, when the source is a fork too. */
  first?: SessionId | null;
  /** The `seq` of the last record copied from the source. */
  seq: number;
  /** The session the fork was copied from. */
  session_id: SessionId;
  /** The turn the fork ends on, counted from 1 in the source's log. */
  turn: number;
  /**
   * Where the fork works and what its files started as. Absent for a fork made
   * before Servo recorded it, and for an agent that began as a copy of its parent.
   */
  workspace?: ForkWorkspace | null;
}

/** What one form of a slash command does. See `CommandActivity`. */
export interface FormActivity {
  /** The first word of its arguments: `kill`. */
  form: string;
  /** What it does. `{}` stands for the words after the form. */
  text: string;
}

/** One of several lines to type in. */
export interface FormField {
  /** What could be typed, shown while it is empty. */
  example?: string;
  /** What there is to know of it, while the person is on it. */
  hint?: string;
  name: string;
  /** Whether something has to be typed, which it says while it is empty. */
  needed?: boolean;
  /** What it holds to begin with. */
  text?: string;
}

export interface FormInputText {
  takes: "text";
}

export interface FormInputNumber {
  takes: "number";
}

/** The path of a file, which may have an `@` before it. */
export interface FormInputFile {
  takes: "file";
}

/** One of these words. */
export interface FormInputChoice {
  takes: "choice";
  choices: string[];
}

/** Any number of texts. */
export interface FormInputSeveral {
  takes: "several";
}

/** What every form of FormInput has. */
export interface FormInputCommon {
  /** One line on what it is. */
  about?: string;
  /** What it is when it is left empty, for the person to see. */
  default?: string | null;
  name: string;
  /** Whether it can be left empty. */
  optional?: boolean;
  /** What it has already. Only one of [several](InputTakes::Several) has more than one. */
  values?: string[];
  /** What is wrong with `values`. */
  wrong?: string | null;
}

/**
 * One input of an `InputForm`.
 *
 * Every text of it may come from a file, so a frontend makes it safe to show.
 */
export type FormInput = FormInputCommon & (
  | FormInputText
  | FormInputNumber
  | FormInputFile
  | FormInputChoice
  | FormInputSeveral
);

/** One thing to pick. */
export interface FormItem {
  /** What it is called for short, such as `#312`. */
  name: BrowserCell;
  /** What else there is to know, at the end of its line where there is room. */
  note?: string;
  picked?: boolean;
  text: string;
}

/** One value of a setting that has several. */
export interface FormLevel {
  /** What is said after that while the switches at `while_on` are on. */
  also?: string;
  label: string;
  /** What it means. */
  note: string;
  tone: Role;
  while_on?: number[];
}

/** A setting that is on or off. */
export interface FormSwitch {
  label: string;
  on?: boolean;
  /**
   * The switch before it that it is part of, by its place. It does nothing while that
   * one is off.
   */
  under?: number | null;
}

/** Paths, from the root of the project on, the best match first. */
export interface FoundFiles {
  /** Those of `paths` that git ignores. */
  ignored?: string[];
  /**
   * At most 100, each folder with a `/` at its end. What is hidden or ignored is only
   * among them when asked for, and in a very large project not every file is looked at.
   */
  paths: string[];
}

/** What a line that was found is. */
export type FoundKind =
  /** The title of the session. */
  | "title"
  /** What the owner typed, or the task an agent was given. */
  | "prompt"
  /** What the model said. */
  | "reply"
  /** A command, or its description. */
  | "command"
  | NewerWord;

/** A line of a session that matches. */
export interface FoundLine {
  /** When it was said, as RFC 3339 UTC. */
  at: string;
  kind: FoundKind;
  /** The number of its event in the log of `session`. It is 0 for a title. */
  seq: number;
  /** The session that it was said in, which is an agent's when an agent said it. */
  session: SessionId;
  /**
   * The words around the match, on one line. They hold no secret that is known, and
   * nothing a terminal would act on.
   */
  text: string;
}

/** Those of the names that are something. The others are missing. */
export interface FoundNamed {
  found: Named[];
  /** The top of the project. */
  root: string;
}

/** A session in which something matches. */
export interface FoundRow {
  /** The title when that matches, then the newest lines first, at most three. */
  matches: FoundLine[];
  /** How many more lines match. */
  more: number;
  session: SessionRow;
}

/** The rows that say it, in ascending order. */
export interface FoundRows {
  rows: number[];
}

export interface FoundSessions {
  /** Whether another search ended it, so that there can be more. */
  cut?: boolean;
  /** The last used first. */
  sessions: FoundRow[];
  /** The sessions that could not be read. */
  skipped?: Skipped[];
}

export interface FunctionDefinition {
  description: string;
  name: string;
  /** A JSON Schema object. */
  parameters: JsonValue;
}

/** What the owner enters on GitHub, and where. */
export interface GitHubCode {
  code: string;
  /** For how many seconds it is good. */
  expires_in: number;
  /** The page of GitHub that takes it, for the app to open. */
  url: string;
}

/** Why nobody is signed in after a `SignInToGitHub`. */
export type GitHubSignInProblem =
  | "unreachable"
  /** The code was not entered in time. */
  | "expired"
  /** The owner said no on GitHub. */
  | "denied"
  /** The sign-in could not be put in the keychain. The `reason` has more. */
  | "not_kept"
  | NewerWord;

/** A sign-in is over: `login` is signed in, or it `failed`. */
export interface GitHubSignedIn {
  failed?: GitHubSignInProblem | null;
  login?: string | null;
  /** What went wrong, in words. */
  reason?: string | null;
}

/** How Servo stands with GitHub. */
export interface GitHubStanding {
  /** Where the owner picks the private repositories that Servo's sign-in may reach. */
  choose_url: string;
  /** The name of the account, when it is known. */
  login?: string | null;
  via: GitHubVia;
}

/** Whose login is used for `github.com`. */
export type GitHubVia =
  | "none"
  /** The sign-in that Servo keeps. */
  | "servo"
  /** The one of the `gh` program. */
  | "gh"
  | NewerWord;

/** How an issue or a pull request stands on GitHub. */
export type GithubState =
  | "open"
  | "merged"
  /** A pull request that is not ready for review. */
  | "draft"
  /** A pull request that was closed and not merged. */
  | "closed"
  /** An issue that was closed because it is done. */
  | "completed"
  /** An issue that was closed for another reason. */
  | "not_planned"
  | NewerWord;

/**
 * Give the session `servers` in place of those that a client gave it before. They are in use
 * once no turn runs, and stay when the client leaves, except for those on this machine's
 * loopback.
 */
export interface GiveServers {
  servers: GivenServer[];
}

/** A program that speaks on its standard input and output. */
export interface GivenServerStdio {
  transport: "stdio";
  args?: string[];
  command: string;
  env?: { [key: string]: string };
}

export interface GivenServerHttp {
  transport: "http";
  headers?: { [key: string]: string };
  url: string;
}

export interface GivenServerSse {
  transport: "sse";
  headers?: { [key: string]: string };
  url: string;
}

/** What every form of GivenServer has. */
export interface GivenServerCommon {
  /** What the client calls it. The session makes a name for its command from that. */
  name: string;
}

/**
 * An MCP server that a client knows and the session has for as long as its host runs. It is
 * the owner's, and in no config.
 */
export type GivenServer = GivenServerCommon & (
  | GivenServerStdio
  | GivenServerHttp
  | GivenServerSse
);

/** How a glob stands to one item of a permission question. */
export interface GlobCheck {
  /**
   * Whether the item would run without a question once the glob is allowed. A glob that
   * does not cover it can still be remembered, for other commands.
   */
  covers: boolean;
  /** Why it is not a glob that an answer takes. */
  problem?: string | null;
}

/** A goal, and how far it is. */
export interface GoalFacts {
  /** The command that has to succeed before it is met. */
  check?: string | null;
  /** Whether that command succeeded when it last ran. */
  checked?: boolean | null;
  /** What it cost, in millionths of a dollar. Absent when the price of the model is not known. */
  cost_micros?: number | null;
  goal: string;
  most_cost_micros?: number;
  /** How many Servo may start for it. */
  most_turns?: number;
  state?: GoalState;
  /** How many turns worked on it, the one that runs included. */
  turns?: number;
}

/** How a goal stands. */
export type GoalState =
  | "working"
  | "paused"
  | "met"
  /** Something else starts the next turn, such as a job that ends. */
  | "waiting"
  /** The owner's next message goes on with it. */
  | "needs_input"
  /** The owner gave it up, or another one took its place. */
  | "ended"
  /** One that this build does not know. */
  | "unknown"
  | NewerWord;

/** What a `BlockKind::Grant` asks for. */
export interface GrantBlock {
  agent?: AskingAgent | null;
  /** Absent while it waits, and when it was dropped with its turn. */
  answer?: GrantDecision | null;
  by?: ApprovalBy | null;
  call_id?: CallId | null;
  grant_id: GrantId;
  request: GrantRequest;
}

/** What the owner answered about a grant request. */
export type GrantDecision =
  /** No. */
  | "deny"
  /** Yes, for this one use. */
  | "once"
  /** Yes, for this session. */
  | "session"
  /** Yes, and kept for this project. */
  | "project"
  | NewerWord;

/**
 * Identifies one grant request, so an answer applies to that request and no
 * other.
 */
export type GrantId = string;

/** This job may listen on these ports of this computer. */
export interface GrantRequestListen {
  type: "listen";
  /** The job's command, as it is shown to the owner, already redacted. */
  command: string;
  /** The ports the job named, in order. */
  ports: number[];
}

/** The model may read, click, and type on this site in the browser of an app. */
export interface GrantRequestSite {
  type: "site";
  /** Where the model wants to go there. */
  address: string;
  /** The host, with its port when that is not the usual one. */
  site: string;
}

/** The model may run this script in a page of this site. */
export interface GrantRequestScript {
  type: "script";
  script: string;
  site: string;
}

/** The model may give these files to a page of this site. */
export interface GrantRequestUpload {
  type: "upload";
  files: string[];
  site: string;
}

/** A page that the model made may load from this site, and send there what it holds. */
export interface GrantRequestPageSite {
  type: "page_site";
  /** The title of the page. */
  page: string;
  /** The host, which is reached with `https`. */
  site: string;
}

/** A page of this site may put this file into the folder of the session. */
export interface GrantRequestDownload {
  type: "download";
  /** Where the file comes from. */
  address: string;
  name: string;
  site: string;
  /** How many bytes it has, when the site says so. */
  size?: number | null;
}

/** What the owner is asked to grant. */
export type GrantRequest =
  | GrantRequestListen
  | GrantRequestSite
  | GrantRequestScript
  | GrantRequestUpload
  | GrantRequestPageSite
  | GrantRequestDownload;

/** What confines the session's commands, and who approves an exception. */
export interface GuardState {
  approvals?: ApprovalReport | null;
  sandbox?: SandboxPosture | null;
}

/** A handoff as the model wrote it, for the owner to edit. */
export interface HandoffDraft {
  /** Whether the model was cut off at its output limit, so that the end is missing. */
  cut_off?: boolean;
  text: string;
}

export interface HandoffToNewSession {
  kind: "new_session";
}

export interface HandoffToAgent {
  kind: "agent";
  /** What its definition says of it. */
  about?: string;
  name: string;
}

export interface HandoffToWorkflow {
  kind: "workflow";
  /** What its file says of it. */
  about?: string;
  name: string;
}

/** Who gets the work, which the model that writes the message is told. */
export type HandoffTo =
  | HandoffToNewSession
  | HandoffToAgent
  | HandoffToWorkflow;

/** Something that a `PackageHarness` can do in sessions. */
export type HarnessPower =
  /** Something that a `PackageHarness` can do in sessions. */
  | "commands_before"
  /** Something that a `PackageHarness` can do in sessions. */
  | "commands_after"
  /** Something that a `PackageHarness` can do in sessions. */
  | "requests_before"
  /** Something that a `PackageHarness` can do in sessions. */
  | "turns"
  /** Something that a `PackageHarness` can do in sessions. */
  | "conversation"
  /** Something that a `PackageHarness` can do in sessions. */
  | "agents"
  /** Something that a `PackageHarness` can do in sessions. */
  | "shell"
  /** Something that a `PackageHarness` can do in sessions. */
  | "context"
  /** Something that a `PackageHarness` can do in sessions. */
  | "servo"
  | NewerWord;

/** The first call of an app. Nothing else is answered before it. */
export interface Hello {
  client: App;
  /** Whether the person who uses it is at this machine, so that its microphone is theirs. */
  local_voice?: boolean;
  /** The `PROTOCOL` the app speaks. */
  protocol: number;
  /** Whether it draws what the owner's widgets show. None runs for an app that does not. */
  widgets?: boolean;
}

/** One thing in a `HelpSection`. */
export interface HelpEntry {
  /** What is known of it, each as a label and what it says: `Model`, `openai/gpt-5`. */
  facts?: ([string, string])[];
  /** The heading that it stands under, apart from the others and below them. */
  group?: string;
  /** How it takes a message that `/handoff` wrote, when it is something that does work. */
  handoff?: TakesHandoff | null;
  /** What choosing it writes in the prompt, for the person to finish and send. */
  insert?: string;
  name: string;
  /** One line on what it is for. */
  summary: string;
  /** The Markdown it consists of, such as the instructions of an agent. */
  text?: string;
}

/**
 * A named list that a command adds to `/help`. See `SlashCommand::help_section`.
 *
 * Every text of it may come from a file, so a frontend makes it safe to show.
 */
export interface HelpSection {
  /** A sentence or two on what they are and how to use one. */
  about: string;
  /** Markdown shown when there are no entries: how to set the first one up. */
  empty?: string;
  entries?: HelpEntry[];
  /** What the entries are, capitalised and plural: `Agents`. */
  name: string;
}

/** What a command is for, which is what `/help` groups it by. */
export type HelpTopic =
  /** Starting, finding, naming, and leaving sessions. */
  | "sessions"
  /** The conversation the person is in. */
  | "conversation"
  /** The model, its provider, and its settings. */
  | "model"
  /** The files of the checkout, and git. */
  | "files"
  /** Agents, jobs, and whatever else goes on while the person does something else. */
  | "background"
  /** What Servo remembers, and what it learns from past sessions. */
  | "memory"
  /** What may run, and what it can reach. */
  | "permissions"
  /** Settings, colours, keys, plugins, and Servo itself. */
  | "setup"
  /** None of these, including a topic from a newer peer. */
  | "other"
  | NewerWord;

/** Read the page before one the client has. */
export interface History {
  /** The `seq` the page ends just before. */
  before: number;
  limit?: number | null;
}

/** Some consecutive committed events, cut where no call is still open. */
export interface HistoryPage {
  /** The events, oldest first. */
  events: Event[];
  /** Whether the log holds events before these. */
  more: boolean;
}

/** The process that has a session. */
export interface Holder {
  /** Nothing when it has not said which it is. */
  pid?: number | null;
}

/** Go on as it is. */
export interface HookAnswerContinue {
  answer: "continue";
}

/** Go on with this line, or have the model read this text. */
export interface HookAnswerChange {
  answer: "change";
  text: string;
}

/** Do not run the line, or end the run before the request. */
export interface HookAnswerRefuse {
  answer: "refuse";
  reason: string;
}

/** What a hook of a program says. */
export type HookAnswer =
  | HookAnswerContinue
  | HookAnswerChange
  | HookAnswerRefuse;

/** Before a line of `bash` runs, and before anybody is asked about it. */
export interface HookAtToolBefore {
  point: "tool_before";
  /** What it does, in the model's words. */
  about: string;
  line: string;
}

/** After it ran, and before the model reads what it printed. */
export interface HookAtToolAfter {
  point: "tool_after";
  /** Absent for one that was stopped. */
  exit_code?: number | null;
  /** Empty when it is not known. */
  line: string;
  text: string;
}

/** Before a request goes to the model. */
export interface HookAtModelBefore {
  point: "model_before";
  /** How many messages the request has. */
  messages: number;
  /** As `provider/model`. */
  model: string;
}

/** Where a hook of a program is asked, and about what. */
export type HookAt =
  | HookAtToolBefore
  | HookAtToolAfter
  | HookAtModelBefore;

/** The text of a `BlockKind::Hook`. */
export interface HookBlock {
  message: string;
  /** What a person knows it by, such as the name of its script. */
  name: string;
  /** The point it ran at. At `pre_turn_end`, it kept the turn going. */
  point: HookPoint;
}

/**
 * The points a session offers a plugin a hook at.
 *
 * The order is the order a session reaches them in: session boundaries first
 * and last, turn and tool points inside a turn, and the operation points where
 * the operation happens. `SessionStart` and `SessionEnd` happen once per
 * session; every other point happens when its operation does, which can be once
 * per session, once per turn, or once per call.
 */
export type HookPoint =
  /** Before the session's first turn. */
  | "session_start"
  /** After the last one, however the session ended. */
  | "session_end"
  /** The turn's record is open and its user message is about to be committed. */
  | "turn_start"
  /** The input about to be committed as the turn's `user.message` or `outside.message`. */
  | "user_message"
  /** The request about to be encoded and sent. */
  | "model_request"
  /** The reply that came back, before its tool calls run. */
  | "model_response"
  /** A `bash` call that is about to run. */
  | "tool_before"
  /** The output of a `bash` call that ran. */
  | "tool_after"
  /** A headless session is starting without a person to ask. */
  | "headless"
  /** Instructions were loaded for the model. */
  | "instructions_loaded"
  /**
   * The model has finished its answer and nothing waits to be read, so the turn is
   * about to end.
   */
  | "pre_turn_end"
  /** A turn ended, however it ended. */
  | "turn_end"
  /** A running turn was interrupted. */
  | "interrupt"
  /** A compaction is about to summarize the transcript. */
  | "pre_compaction"
  /** A compaction committed. */
  | "post_compaction"
  /** An approval request is about to be offered. */
  | "permission_request"
  /** A worktree is about to be created. */
  | "worktree_create"
  /** A worktree is about to be removed. */
  | "worktree_remove"
  /** A model switch is about to commit. */
  | "pre_model_switch"
  /** A model switch committed. */
  | "post_model_switch"
  /** An MCP server asked for elicitation. */
  | "mcp_elicitation"
  /** An MCP elicitation was resolved. */
  | "mcp_elicitation_result"
  | NewerWord;

/** One host and port a network allow or deny rule names. */
export interface HostPort {
  /** Lower-case hostname or IP literal. A leading `*.` matches subdomains. */
  host: string;
  /** Destination port; absent means every port. */
  port?: number | null;
}

/** Lines that changed close to each other, with a few that did not around them. */
export interface Hunk {
  /** The number of its first line in the newer file. */
  after: number;
  /** The number of its first line in the older file, counted from one. */
  before: number;
  lines: DiffLine[];
  /**
   * The line the change is under, such as the head of a function. Empty when there is
   * none.
   */
  under?: string;
}

/** What the person is asked to fill in, all of it at once. */
export interface InputForm {
  inputs: FormInput[];
  /** What kind of thing takes the inputs, capitalised and plural: `Workflows`. */
  kind: string;
  /** Which of them it is, as a person reads it. */
  title: string;
}

/**
 * Download what voice input needs. The answer comes once it is there, and `VoiceProgress`
 * on the way.
 */
export interface InstallVoice {
}

/** Every installed Agent Plugin, by name. */
export interface InstalledPackages {
  packages: PackageListing[];
}

/** Stop the turn or command that is running. An idle session is unchanged. */
export interface Interrupt {
  /** Whether every background job is stopped too. */
  jobs?: boolean;
  /**
   * Whether the run that began with a message's [terms](MessageBody::terms) ends too, with
   * the agents and jobs that it started. It can wait for those while no turn is running.
   */
  run?: boolean;
}

/**
 * Identifies one plugin command invocation. It is minted per invocation, so
 * two calls of the same command stay apart in the log.
 */
export type InvocationId = string;

/** One background job. Its texts are redacted. */
export interface JobInfo {
  command: string;
  /** In milliseconds since the Unix epoch. */
  ended_at_ms?: number | null;
  exit_code?: number | null;
  id: string;
  /** What it was called when it was started. */
  name?: string | null;
  /** Why Servo ended it, or why it is not known how it stands. */
  reason?: string | null;
  signal?: number | null;
  /** In milliseconds since the Unix epoch. */
  started_at_ms: number;
  state: JobState;
}

/** The background jobs of a session, ended ones too. */
export interface JobList {
  /** Those that run come first, and the newest first among each. */
  jobs: JobInfo[];
}

/** The end of what a background job printed. */
export interface JobLog {
  /** Whether it printed more before this. */
  more?: boolean;
  /** Redacted, and without the codes that color a terminal. */
  text: string;
  /** Whether the log reached its size limit, so that what came later was not kept. */
  truncated?: boolean;
}

/** A port of this computer that a job of the session was allowed to listen on. */
export interface JobPort {
  /** The process of the job. What listens there has to belong to it. */
  pid: number;
  port: number;
}

/** How a background job stands. */
export type JobState =
  | "running"
  | "failed"
  /** It ended by itself, without a problem. */
  | "finished"
  /** Somebody stopped it. */
  | "stopped"
  /** It was started before Servo was opened again, and whether it still runs could not be found out. */
  | "unknown"
  | NewerWord;

/** Keep the tabs that a session has, in place of those before. */
export interface KeepBrowserTabs {
  id: SessionId;
  kept: BrowserTabs;
}

/** Keep a diagram that the app drew for a canvas, so that it stays as it is. */
export interface KeepDrawing {
  name: string;
  svg: string;
  /** What the diagram was drawn from. */
  text: string;
}

/** Keep what a page wants to have the next time it is shown. Nothing drops it. */
export interface KeepForCanvas {
  name: string;
  saved?: JsonValue;
}

/** Keep the files of a session and its agents from every cleanup, or stop that. */
export interface KeepSession {
  id: SessionId;
  kept: boolean;
}

/** A worktree of a deleted session that a `worktree_remove` hook kept. */
export interface Kept {
  /** Where the worktree is. */
  place: string;
  /** Why the hook blocked its removal. */
  reason: string;
}

/** How the terminal names the keys it teaches. */
export type KeyNames =
  /** The way the keyboards of the platform have it: symbols on a Mac, else words. */
  | "auto"
  /** Modifiers as Apple's symbols, such as `⌃O`. A key held with Shift stays in words. */
  | "symbols"
  /** Modifiers in words, such as `Ctrl+Shift+Up`. */
  | "words"
  | NewerWord;

/** Something that the owner of a session should hear of. */
export interface LastEvent {
  /** When it happened, as RFC 3339 UTC. */
  at: string;
  kind: LastEventKind;
  line: string;
}

/** What kind of thing happened. */
export type LastEventKind =
  /** What kind of thing happened. */
  | "needs_you"
  /** What kind of thing happened. */
  | "error"
  /** What kind of thing happened. */
  | "finished"
  | NewerWord;

/**
 * What the owner said to a question that [waited](QuestionRequest::later), as the model
 * reads it and as a person is shown it. It has no secret that Servo knows.
 */
export interface LateAnswer {
  /** The answer. `None` when there is none, as when the owner declined. */
  answer?: string | null;
  /** The words of the question, which are the model's. */
  asked: string;
  /** What the model reads, which names the question. */
  content: string;
  /** What the question is called. */
  title?: string | null;
  /** Whether nobody was there to answer, so that the owner said nothing. */
  unattended?: boolean;
}

/** What reflection did to a memory. */
export type LearnedChange =
  /** What reflection did to a memory. */
  | "added"
  /** What reflection did to a memory. */
  | "corrected"
  /** What reflection did to a memory. */
  | "removed"
  | NewerWord;

/** A change that reflection made to a memory, which still stands. */
export interface LearnedMemory {
  about: string;
  /** When, in seconds since 1970. */
  at: number;
  cwd: string;
  did: LearnedChange;
  /** The memory, for `ChangeMemory`. */
  name: string;
  session: SessionId;
}

/**
 * Say whether this app has a browser for the sessions that it does not have open. While any app
 * does, a session that had one before keeps its command, and
 * `wants_browser` when it needs to be opened for it.
 */
export interface LendBrowser {
  on: boolean;
}

/** How many lines a file gained and lost. */
export interface LineCounts {
  added: number;
  removed: number;
}

/** Which lines of a file a message carried, when a person selected them. */
export interface LineRange {
  /** Whether the file no longer had them there when the message was sent. */
  changed?: boolean;
  /** The number of the first line, from 1. */
  first: number;
  last: number;
  /** Whether a change removed them. */
  old?: boolean;
  /** Whether the message carried only a part of them. */
  part?: boolean;
}

/** Which side of a comparison a line is on. */
export type LineSide =
  /** Both, as context. */
  | "both"
  /** Only the older one: the line is gone. */
  | "before"
  /** Only the newer one: the line is new. */
  | "after"
  | NewerWord;

/** List the definitions that a session would find. */
export interface ListAgents {
  /** The folder that the session would be in. Left out, only the owner's are listed. */
  cwd?: string | null;
}

/** Ask which automations the owner has. */
export interface ListAutomations {
}

/**
 * List the branches that the checkout around `folder` could switch to.
 *
 * `folder` is in a project of `Workspaces` or in a worktree of one, or it
 * was opened with `OpenFolder`.
 */
export interface ListBranches {
  /** Whether to count the changed files as well, which takes longer in a large project. */
  changes?: boolean;
  folder: string;
}

export interface ListCanvases {
}

/**
 * What can be set up: the built-in providers first, then those of the public catalog. It
 * looks for the servers that run on this machine.
 */
export interface ListChoices {
}

/** List one folder of a project. */
export interface ListFiles {
  /** The name that the page before this one ended with. */
  after?: string | null;
  /** The folder, from `root` on and with `/` between its names. Empty for `root` itself. */
  path?: string;
  /** A `Workspace::root`, one of its worktrees, or a `FolderRoot::root`. */
  root: string;
}

/**
 * List the folders in one, for an owner who looks for a project and an app that cannot show
 * the dialog of the system.
 */
export interface ListFolders {
  /** Left out, the projects and the home folder are listed. */
  path?: string | null;
}

/** Ask which MCP servers a session would have. None is started. */
export interface ListMcpServers {
  /** The project whose servers are listed too, when its owner trusts it. */
  cwd?: string | null;
}

export interface ListMcpViews {
}

/** Ask for the memories of the owner and of their projects. */
export interface ListMemories {
  /**
   * Folders in the projects to look in, besides those for every project. One that is not
   * trusted is passed over.
   */
  cwds?: string[];
}

/**
 * The models that a new session could ask. For a session that is open, its own
 * `session.models` also says what a change would cost.
 */
export interface ListModels {
  /** The folder whose project has a say too. Without it only the owner's own config counts. */
  cwd?: string | null;
  /** Whether to ask every provider again. Otherwise a list that is kept is enough. */
  refresh?: boolean;
}

/** List the open pull requests of a project. */
export interface ListOpenPulls {
  /** Ask GitHub now, and do not take what it said within the last minute. */
  refresh?: boolean;
  root: string;
}

/** Ask which Agent Plugins are installed. */
export interface ListPackages {
}

/** The prompts that the owner sent before, from any surface. */
export interface ListPrompts {
}

/** Which providers the config names. No key is read, and no provider is asked. */
export interface ListProviders {
  /** The folder whose project has a say too. Without it only the owner's own config counts. */
  cwd?: string | null;
}

/** List whom a pull request of a project can ask for a review, and the labels it can have. */
export interface ListPullChoices {
  root: string;
}

/** Find the pull request of each branch of a project. */
export interface ListPulls {
  /** Ask GitHub now, and do not take what it said within the last 5 minutes. */
  refresh?: boolean;
  /** As `Workspace::root` has it, or a worktree of one. */
  root: string;
}

/**
 * List the models that could review commands in the permission mode `auto`. It writes
 * nothing.
 */
export interface ListReviewers {
  /**
   * The first provider, which is not added yet, with the model that new sessions will
   * start on. The answer then has no choices when there is nothing to choose: the config
   * says already how commands are allowed, or nothing can review them.
   */
  setup?: ProviderSetup | null;
}

/** The stored sessions, newest first. An agent's is found through the session that started it. */
export interface ListSessions {
  /** Those that come after this one, which is the last of the page before. */
  after?: SessionId | null;
  /** The archived ones, in place of the others. */
  archived?: boolean;
  /** Only those of the checkout that this folder is in. */
  cwd?: string | null;
  /** How many at most, `LIST_LIMIT` when it is left out. */
  limit?: number | null;
}

/** List every setting, with what it does and what it is set to. */
export interface ListSettings {
  /** The folder that they are for. Left out, only the owner's config is read. */
  cwd?: string | null;
}

/** List the skills that a session would find in folders, without those of Agent Plugins. */
export interface ListSkills {
  /** The folder that the session would be in. Left out, only the owner's are listed. */
  cwd?: string | null;
}

/** List the themes that change the colors of an app. */
export interface ListThemes {
}

/** Ask which widgets the owner has. None is started. */
export interface ListWidgets {
}

/** Ask which workflows there are. */
export interface ListWorkflows {
  /**
   * Folders in the projects to look in, besides the owner's own. One that is not trusted is
   * passed over.
   */
  cwds?: string[];
}

/**
 * List the projects that the owner has worked in.
 *
 * After this the app hears of each `WorkspacesChanged`.
 */
export interface ListWorkspaces {
}

export interface ListedFolder {
  path: string;
  /** Whether a git repository starts there. */
  repository?: boolean;
}

/** One package of a list. */
export interface ListedPackage {
  about: PackageAbout;
  inside: PackageInside;
}

/** Local ports the owner allowed jobs to listen on. */
export interface LocalPortGrants {
  /** Ports allowed for this project, from `grants.json`. */
  project?: number[];
  /** Ports allowed for this session, in the order they were given. */
  session?: number[];
}

/** What an empty conversation has behind it. */
export type Logo =
  /** The mark, swaying and turning. */
  | "moving"
  /** The mark in one pose. */
  | "still"
  /** Nothing. */
  | "off"
  | NewerWord;

/** Read what the owner has to know before an automation is on. */
export interface LookAtAutomation {
  name: string;
}

/** Read what the owner sees in a canvas. */
export interface LookAtCanvas {
  name: string;
}

/** Try a widget, and read what the owner has to know before it is on. */
export interface LookAtWidget {
  name: string;
}

/**
 * Make a chat a project: a new folder with a copy of its files, where the session goes on.
 *
 * A failure leaves the chat as it was. The owner is asked about trust at the next start only
 * when the chat has files that trust is about.
 */
export interface MakeProject {
  /** Whether to make it a git repository, which has no commit yet. */
  git?: boolean;
  id: SessionId;
  /** What the owner calls the project, when that is not the name of the folder. */
  name?: string | null;
  /** The folder to make, which is not there yet. */
  path: string;
}

/** One thing that an `McpPrompt` takes. */
export interface McpArgument {
  description: string;
  name: string;
  required: boolean;
}

/** How a look at an MCP server went. */
export type McpCheckState =
  | "ready"
  /** It wants somebody to sign in first. */
  | "needs_sign_in"
  /** The project has it, and its owner has not approved it, so it was not started. */
  | "needs_approval"
  /** It could not be started or reached. */
  | "failed"
  | NewerWord;

/** What an MCP server offers, or why nobody knows. */
export interface McpChecked {
  /** What went wrong, and what to do about it. */
  problem?: Warning | null;
  prompts?: McpPrompt[];
  resources?: McpResource[];
  state: McpCheckState;
  tools?: McpTool[];
}

/** A request that an MCP server words for the person. */
export interface McpPrompt {
  /** What it takes. */
  arguments?: McpArgument[];
  description: string;
  name: string;
  title?: string | null;
}

/** Something that an MCP server holds and that can be read. */
export interface McpResource {
  description: string;
  /** What a person reads for it. */
  label: string;
  template?: boolean;
  /** Its address, or for a `template` the pattern of many. */
  uri: string;
}

/** One definition of an MCP server. */
export interface McpServerInfo {
  /**
   * As an entry of `mcp.servers` in the config, `disabled` aside. What looks like a secret
   * is hidden in it. Absent when another definition is used.
   */
  definition?: JsonValue;
  /** The file that defines it. */
  file?: string | null;
  /** Whether its file is one that Servo only reads, so that it cannot be changed here. */
  fixed?: boolean;
  name: string;
  /** The file that is used instead. */
  overridden_by?: string | null;
  /** The Agent Plugin that brings it. */
  package?: string | null;
  /** What it offered when it last ran. Its tools are not kept. */
  prompts?: McpPrompt[];
  resources?: McpResource[];
  scope: ConfigScope;
  /** Whether a sign-in is kept for it. It can have run out. */
  signed_in?: boolean;
  state: McpServerState;
  /** The variables of Servo's environment that it reads. */
  variables?: string[];
}

/** An MCP server is out of the config. */
export interface McpServerRemoved {
  /** Why something of it is still in the keychain. */
  warning?: Warning | null;
}

/** Whether a session uses a definition. */
export type McpServerState =
  | "on"
  /** Its entry turns it off. */
  | "off"
  /** The project has it, and its owner has not approved it as it is. */
  | "needs_approval"
  /** The definition in another file is used. */
  | "overridden"
  | NewerWord;

/** The MCP servers of the owner, and of a project. */
export interface McpServers {
  /** By name. One that a nearer definition is used instead of comes after that one. */
  servers: McpServerInfo[];
  /** The folders of projects whose servers are left out because nobody trusts them. */
  untrusted?: string[];
  /** What the config has that is no server, or not all used. */
  warnings?: Warning[];
}

/** Where the owner signs in. */
export interface McpSignInPage {
  /** An `http` or `https` address, for the app to open in a browser on this computer. */
  url: string;
}

/** A sign-in to an MCP server is over. It worked unless there is a `problem`. */
export interface McpSignedIn {
  name: string;
  problem?: Warning | null;
  /** What the server lets Servo do, in its own words. */
  scopes?: string[];
}

/** A tool of an MCP server. */
export interface McpTool {
  description?: string | null;
  name: string;
  title?: string | null;
}

/** What the server answered a view: a `CallToolResult` or a `ReadResourceResult`. */
export interface McpViewAnswered {
  result?: JsonValue;
}

/** A view that stands above the message field: the newest page of one tool. */
export interface McpViewFacts {
  id: string;
  /** What the server is called. */
  server: string;
  title: string;
  /** The tool that it came with. */
  tool: string;
}

/**
 * The page of a view and what it is given, as the server sent them. It runs only in a frame that
 * reaches nothing but the sites that the owner allowed.
 */
export interface McpViewPage {
  /** What the tool was called with. */
  arguments?: { [key: string]: JsonValue };
  html: string;
  /** Whether the page wants an edge and a ground around it. The app decides when it is absent. */
  prefers_border?: boolean | null;
  /** The `CallToolResult` of it. */
  result?: JsonValue;
  /** What it wants to load from elsewhere, when it does. */
  sites?: McpViewSites | null;
  /** The `Tool` as the server lists it. */
  tool?: JsonValue;
}

/**
 * The sites that a view needs, each as a source in a content security policy, such as
 * `https://*.example.com`.
 */
export interface McpViewSites {
  /** Those that its scripts talk to. */
  connect?: string[];
  /** What the owner said, and nothing as long as they have to be asked. */
  is_allowed?: boolean | null;
  /** Those that it has pictures, scripts, styles, and fonts from. */
  resources?: string[];
}

/**
 * The views that the owner pinned, in that order. It is also sent whenever they are not what
 * they were.
 */
export interface McpViews {
  pinned: McpViewFacts[];
}

/** Who wrote a memory. */
export type MemoryAuthor =
  | "owner"
  | "model"
  /** The plugin that learns from finished sessions. */
  | "reflection"
  /** One that this build does not know. */
  | "unknown"
  | NewerWord;

/** How many memories were loaded, saved, changed, and removed. What is left out is 0. */
export interface MemoryCounts {
  asked_to_change?: number;
  asked_to_remove?: number;
  /** Those that wait for the owner to approve that they are saved. */
  asked_to_save?: number;
  changed?: number;
  loaded?: number;
  removed?: number;
  saved?: number;
}

/** What became of a memory. */
export type MemoryDid =
  | "saved"
  | "changed"
  | "removed"
  /** The model read it. */
  | "loaded"
  | NewerWord;

/** Make the change that waits. */
export interface MemoryToApprove {
  do: "approve";
}

/** Drop the change that waits. Nothing suggests it again. */
export interface MemoryToDecline {
  do: "decline";
}

/** Take the last approval or refusal back, so that the change waits again. */
export interface MemoryToAsk {
  do: "ask";
}

/** Save other words in its place, which are the owner's then. */
export interface MemoryToEdit {
  do: "edit";
  about: string;
  details?: string;
}

export interface MemoryToRemove {
  do: "remove";
}

/** Bring back what the last change replaced. */
export interface MemoryToUndo {
  do: "undo";
  /** Only when reflection made that change. */
  learned?: boolean;
}

export interface MemoryToMark {
  do: "mark";
  important: boolean;
}

/** From the project to every project, or the other way. */
export interface MemoryToMove {
  do: "move";
}

/** What becomes of a memory. */
export type MemoryTo =
  | MemoryToApprove
  | MemoryToDecline
  | MemoryToAsk
  | MemoryToEdit
  | MemoryToRemove
  | MemoryToUndo
  | MemoryToMark
  | MemoryToMove;

/** One thing that a command did to a memory. */
export interface MemoryTouch {
  /** The one line that says the fact. */
  about: string;
  did: MemoryDid;
  /** Whether the memory is for every project. */
  everywhere?: boolean;
  name: string;
  /** Whether it only waits for the owner's approval. */
  waits?: boolean;
}

/** What a `NamedFile` is. */
export type MentionKind =
  /** What a `NamedFile` is. */
  | "file"
  /** What a `NamedFile` is. */
  | "resource"
  /** What a `NamedFile` is. */
  | "issue"
  /** What a `NamedFile` is. */
  | "pull_request"
  | NewerWord;

/** Merge a pull request that is ready, whatever its settings say of who merges it. */
export interface MergePull {
  /**
   * The commit that the owner saw, which is `AutoMergePull::head`. With another one there
   * now, nothing is merged.
   */
  head: string;
  number: number;
}

/** Why a session asks another model than before. */
export type ModelChangeReason =
  /**
   * The owner chose it. The last such model is the session's main one, which a
   * resume starts on.
   */
  | "owner"
  /** The model in use could not be reached. */
  | "backup"
  | NewerWord;

/** The models of every provider the config names, as one session sees them. */
export interface ModelOffers {
  /** About how many tokens the conversation holds, which another model reads again. */
  conversation_tokens: number;
  /** The model the session asks now, as `provider/model`. */
  current: string;
  /** The model new sessions start on, when one is set. */
  default?: string | null;
  providers: ProviderOffers[];
  /**
   * What the model is chosen for, such as `Reviewer`, when it is not to hold the
   * conversation. It is then only chosen: no effort, and no default to save.
   */
  role?: string | null;
}

/** The model a person chose. */
export interface ModelPick {
  /** The effort level, or `None` for the model's own choice. */
  effort?: string | null;
  /** As `provider/model`. */
  model: string;
  /** Whether new sessions start on it too. */
  save_default?: boolean;
}

/** The model the person chose, or none when they backed out. */
export interface ModelPicked {
  pick?: ModelPick | null;
}

/**
 * The provider and model a session is asking, as the config names them.
 *
 * The pair is what a price table is keyed by, so a plugin that prices a request
 * looks the table up with exactly these two strings.
 */
export interface ModelRef {
  /** The model id the provider is asked for. */
  model: string;
  /** The provider id, as `providers.<id>` in the config. */
  provider: string;
}

/**
 * Which of the configured model roles a child asks, when its spec names no model.
 *
 * A role is the config's own: `model.summarizer` is the model for summarizing,
 * and falls back to the default role when the config does not set one.
 */
export type ModelRole =
  /** The model the spawning session asks. */
  | "default"
  /** The `model.summarizer` role. */
  | "summarizer"
  | NewerWord;

/** What the next turn asks. */
export interface ModelState {
  /**
   * The model the owner chose, as `provider/model`, while it does not answer and `name` is a
   * backup of it.
   */
  main?: string | null;
  /** The model, as `provider/model`. */
  name: string;
  reasoning: ReasoningInfo;
}

/**
 * A session at one moment, for a surface that joins it.
 *
 * Apply `page`, then `waiting` where the page does not already hold them, then
 * `live`: they are ordinary events, so a surface folds them as it folds the stream.
 */
export interface Moment {
  /**
   * The reply and command output so far that no committed event holds yet, as
   * broadcast events with their pieces joined. Output keeps only its end.
   */
  live: Event[];
  /** The newest committed events, or those after the asked `seq`. */
  page: HistoryPage;
  /** The `seq` of the last committed event, which is where to ask from again. */
  position: number;
  /** Messages sent and not yet read by the model, in the order they will be. */
  queue: QueuedInput[];
  /** Messages left unsent when the session was last open, in the order they had. */
  unsent?: UnsentInput[];
  /** The `approval.requested` and `question.requested` events with no answer yet. */
  waiting: Event[];
  /** What there was to say of how the session started, for a client that did not see it start. */
  warnings?: Warning[];
}

/**
 * Have a session go on in a new worktree of its project, with the files as they are now.
 *
 * What was not committed comes along and still is not committed, and the folder the session
 * leaves stays as it is. A session that is open hears of it as
 * `SessionMoved`.
 */
export interface MoveToWorktree {
  id: SessionId;
}

/**
 * The session that took the place of another. Its host is running, and is found as the one
 * of any session is.
 */
export interface Moved {
  /** The folder it works in. Nothing for one that is not UTF-8. */
  cwd?: string | null;
  session_id: SessionId;
  /** What there is to say of how it was opened. */
  warnings?: Warning[];
}

/** Where a session went on. */
export interface MovedToWorktree {
  branch: string;
  /** The folder in it that the session works in. */
  cwd: string;
  /** What the owner should hear, such as that the worktree is not trusted. */
  notes?: string[];
  /** The top of the new worktree. */
  root: string;
}

/** Identifies a message in the transcript. */
export type MsgId = string;

/** One name, and what it is. */
export interface Named {
  /** As it was asked about. */
  name: string;
  thing: NamedThing;
}

/** Where a branch stands. */
export interface NamedBranch {
  /** When that was made, in RFC 3339. */
  at: string;
  /** Whether the folder is on it. */
  current?: boolean;
  /** Whether there is one here. */
  local?: boolean;
  /** Whether `origin` had one when it was last asked. */
  pushed?: boolean;
  /** The first line of its last commit's message. */
  title: string;
}

/** How much a commit changed. */
export interface NamedChange {
  /** How many lines. */
  added: number;
  /** How many files. */
  files: number;
  removed: number;
}

/** What a commit is about. */
export interface NamedCommit {
  /** When it was made, in RFC 3339. */
  at: string;
  author: string;
  /** What it changed, compared with its first parent. Missing when that is not known. */
  changed?: NamedChange | null;
  /** Its whole hash. */
  id: string;
  /** The first line of its message. */
  title: string;
}

/** Something that a message names and that was sent with it. */
export interface NamedFile {
  kind?: MentionKind;
  /** How many lines of it were sent. 0 when only its name was. */
  lines?: number;
  /**
   * Where it is, or the server and address of a resource, or the `#` and number of an
   * issue or a pull request.
   */
  path: string;
  /** Which lines of a file they are, when a person selected them. */
  range?: LineRange | null;
  /** How an issue or a pull request stood when the message was sent. */
  state?: GithubState | null;
  title?: string | null;
}

/** A file of the project, by its path from the top of it on. */
export interface NamedThingFile {
  is: "file";
  path: string;
}

export interface NamedThingFolder {
  is: "folder";
  path: string;
}

export interface NamedThingCommit extends NamedCommit {
  is: "commit";
}

export interface NamedThingBranch extends NamedBranch {
  is: "branch";
}

/** What a name is. */
export type NamedThing =
  | NamedThingFile
  | NamedThingFolder
  | NamedThingCommit
  | NamedThingBranch;

/** Its project is not trusted. */
export interface NeedTrust extends TrustNeed {
  kind: "trust";
}

/** No model is configured. */
export interface NeedProvider {
  kind: "provider";
}

/** Its host is of a Servo that this one cannot talk to. */
export interface NeedStopOld extends OldHost {
  kind: "stop_old";
}

/** A process that is no host has it, such as `servo run`. */
export interface NeedLocked extends Holder {
  kind: "locked";
}

/** What has to be settled before a session can be opened. */
export type Need =
  | NeedTrust
  | NeedProvider
  | NeedStopOld
  | NeedLocked;

/** These `host:port` destinations, through the egress broker. */
export interface NetworkGrantHosts {
  hosts: string[];
}

/** Network access added to one run. */
export type NetworkGrant =
  | "open"
  | NetworkGrantHosts;

/** How much network a command may use. */
export type NetworkMode =
  /** No outbound network at all. */
  | "off"
  /**
   * Only hosts named by the allowlist, reached through the session's loopback
   * egress broker. Direct egress is denied.
   */
  | "allowlist"
  /** Outbound network with no host filter. User-level configuration only. */
  | "open"
  | NewerWord;

/** The network policy a session runs under. */
export interface NetworkPolicy {
  /** Hosts allowed in `NetworkMode::Allowlist`. */
  allow?: HostPort[];
  /**
   * Ports on this computer that commands may connect to. User configuration
   * only.
   */
  connect?: number[];
  /** Hosts denied before the allowlist is consulted. */
  deny?: HostPort[];
  /**
   * Ports on this computer that jobs may listen on without asking. User
   * configuration only.
   */
  listen?: number[];
  /** The chosen mode. */
  mode?: NetworkMode;
}

/** What happens on GitHub that starts an automation. */
export type NewAutomationEvent =
  /** What happens on GitHub that starts an automation. */
  | "ci_failed"
  /** What happens on GitHub that starts an automation. */
  | "review_requested"
  /** What happens on GitHub that starts an automation. */
  | "assigned"
  /** What happens on GitHub that starts an automation. */
  | "labeled"
  /** What happens on GitHub that starts an automation. */
  | "commented"
  | NewerWord;

/** Each time that a cron line of five fields names, in the time zone of this computer. */
export interface NewAutomationStartCron {
  is: "cron";
  line: string;
}

/** Again and again, such as `1h`. */
export interface NewAutomationStartEvery {
  is: "every";
  every: string;
}

/** Once, at a local time such as `2027-01-04T09:00`. */
export interface NewAutomationStartOnce {
  is: "once";
  at: string;
}

/** New commits on a branch. */
export interface NewAutomationStartGit {
  is: "git";
  branch: string;
}

/** Files that change, as patterns below the folder. */
export interface NewAutomationStartFiles {
  is: "files";
  paths: string[];
}

/** Something in the repository that the folder has on GitHub. */
export interface NewAutomationStartGithub {
  is: "github";
  event: NewAutomationEvent;
  /** Which label, for `NewAutomationEvent::Labeled`. */
  label?: string | null;
  /** Whether only what the owner opened counts. */
  mine?: boolean;
}

/** What starts a `CreateAutomation`. */
export type NewAutomationStart =
  | NewAutomationStartCron
  | NewAutomationStartEvery
  | NewAutomationStartOnce
  | NewAutomationStartGit
  | NewAutomationStartFiles
  | NewAutomationStartGithub;

/** A session that was made by forking another. */
export interface NewFork {
  branch?: string | null;
  files: ForkedFiles;
  id: SessionId;
  /** What the person should know, such as why it has no worktree. */
  notes?: string[];
  /** The turn that it ends on. */
  turn: number;
  /** The root of its worktree, unless it works in the folder of its source. */
  worktree?: string | null;
}

/** A new text for a pull request. */
export interface NewPullText {
  /** Markdown. */
  text: string;
  /**
   * The text that was changed, as `Pull::text` had it. With another one there now, nothing
   * is changed.
   */
  was: string;
}

/** What a command wants a session it asks for to be. */
export interface NewSession {
  /** The directory it works in; `None` is the manager's own. */
  cwd?: string | null;
  effort?: string | null;
  /** What is sent to it once it is shown. */
  first?: FirstMessage | null;
  /** The session whose `/handoff` wrote its first message. */
  handed_off_from?: SessionId | null;
  /** The permission mode it starts in. A session that can't have it isn't opened. */
  mode?: PermissionMode | null;
  /** The model it starts on, as `provider/model`, and otherwise the default. */
  model?: string | null;
  /**
   * The one command that its model can run, such as `mcp-jira`. It has no other, no
   * program, and nothing that plugins add to a session, and the owner is asked before each
   * call that does more than read, whatever their permissions say. A resume keeps it.
   */
  only_command?: string | null;
  /**
   * What a plugin opens it for, in a word that the plugin chose. It has the
   * [commands for that](crate::Command::purpose), which no other session has.
   */
  purpose?: string | null;
  /**
   * Whether it may not write to its project, where the sandbox can hold it to that.
   * Elsewhere it is a session like any other.
   */
  read_only?: boolean;
  /** Whether it gets a worktree of its own. */
  worktree?: WorktreeChoice;
}

/** Why a project's pull requests are not shown. */
export type NoPulls =
  /** The `github` plugin is off there. */
  | "off"
  /** The owner has not trusted the project, whose files say which repository is asked. */
  | "untrusted"
  /** It has no repository on GitHub. */
  | "no_repository"
  /** Nobody is signed in to GitHub. */
  | "signed_out"
  /** GitHub does not show the repository to this sign-in, or it is gone. */
  | "not_visible"
  /** Something else, or a reason that this build does not know. */
  | "failed"
  | NewerWord;

export type NoteAbout =
  | "model"
  | "effort"
  | "mode"
  | "name"
  | "compaction"
  /** What the session may cost. */
  | "budget"
  /** The session started to work by itself, such as after a job ended. */
  | "wake"
  /** A plan of the model's. */
  | "plan"
  /** Something that the owner allowed. */
  | "permission"
  /** The goal that the session works on. */
  | "goal"
  /** Work in the background, such as a job that ended while the model worked. */
  | "job"
  /** Another session, such as one that was started from here or that asked something. */
  | "session"
  /** Anything else, and what this build does not know. */
  | "other"
  | NewerWord;

/** A line about the session itself, which `Block::text` has. */
export interface NoteBlock {
  about: NoteAbout;
  /** The canvas that was shown, when the line says that. */
  canvas?: CanvasNote | null;
  /** The view of an MCP server that came with a call, when the line stands for that. */
  mcp_view?: McpViewFacts | null;
  /** The models that the line names, as `provider/model`. */
  models?: string[];
  /**
   * What became of a plan, when the line says that. What it is called and what there is to
   * say about it stand apart by two spaces.
   */
  plan?: PlanNote | null;
  /**
   * The pull request that was opened, when the line says that and auto-merge could look
   * after it.
   */
  pull?: PullNote | null;
  /**
   * What had the session go on by itself, or what it was told of while it worked, when the
   * line says that: the `kind` of the
   * `WakeTrigger`, or the id of the plugin that did it.
   */
  woken_by?: string | null;
  /** The run of a workflow that the line is about. */
  workflow?: WorkflowNote | null;
}

/** What the owner wants to be told of while they look elsewhere, and how. */
export interface Notifications {
  /** Whether to tell them that a turn failed or was stopped. */
  error?: boolean;
  /** Whether to tell them that their work is over. */
  finished?: boolean;
  /** How the terminal that shows a session says it. */
  method?: NotifyMethod;
  /** How many seconds work without agents takes before its end is worth telling. */
  min_work_s?: number;
  /** Whether to tell them that something waits for them. */
  needs_you?: boolean;
}

/** How a terminal tells its owner about the session it shows. */
export type NotifyMethod =
  /**
   * By a notification of the terminal's own where it is known to have them, and
   * otherwise by its bell.
   */
  | "auto"
  /** By its bell. */
  | "bell"
  /** By nothing. */
  | "off"
  | NewerWord;

/** What a running session does. */
export interface Now {
  /** How many of its agents are at work. */
  agents: number;
  /** Whether any of them has it in view. */
  attended: boolean;
  /** The last thing its owner should hear of. */
  event?: LastEvent | null;
  /** What it does or waits for, in a line. */
  line?: string | null;
  /** When `state` became what it is, as RFC 3339 UTC. */
  since: string;
  state: RunState;
  /** How many surfaces show it. */
  surfaces: number;
  /** Whether a command of it waits for an app with a browser to open it. */
  wants_browser?: boolean;
}

/**
 * This client has a browser that the session's commands can use, for as long as it is
 * connected or until it takes it back.
 */
export interface OfferBrowser {
  /** The browser was turned off, so the commands lose it. */
  is_withdrawn?: boolean;
}

/** This client can show canvases, for as long as it is connected or until it takes that back. */
export interface OfferCanvases {
  is_withdrawn?: boolean;
}

/**
 * This client runs the commands that the session's description has as its tools, for as long as
 * it is connected.
 */
export interface OfferCommands {
}

/** One model a session could ask. */
export interface OfferedModel {
  /** The most tokens a conversation may hold. */
  context_window?: number | null;
  /** What a person calls it, when something says so. */
  display_name?: string | null;
  /** The level it would be asked for: the one last used with it, or its default. */
  effort?: string | null;
  /** The effort levels it takes. An empty list is a model that has none. */
  efforts?: string[] | null;
  /** Whether to show it before anything is searched for. */
  featured?: boolean;
  /** The id a request names it by, without the provider. */
  id: string;
  /** What it reads beside text, `image` and `pdf` among them, when that is known. */
  inputs?: string[] | null;
  price?: OfferedPrice | null;
  /** Why this session cannot use it. */
  unusable?: Unusable | null;
}

/** What a model costs, in millionths of a dollar. */
export interface OfferedPrice {
  /** For reading the conversation as it stands once, with nothing of it cached. */
  conversation_micros: number;
  /** For a million tokens of input. */
  input_micros: number;
  /** For a million tokens of output. */
  output_micros: number;
}

/** The provider's own list. */
export interface OffersStateListed {
  is: "listed";
}

/** The public catalog, which can name a model this key cannot use. */
export interface OffersStateFromCatalog {
  is: "from_catalog";
}

/** Only what the config names. */
export interface OffersStateFromConfig {
  is: "from_config";
}

/** There is no key where the config says it is. */
export interface OffersStateKeyMissing {
  is: "key_missing";
  /** Where, such as `$OPENAI_API_KEY`. */
  key: string;
}

/** The provider refused the key. */
export interface OffersStateKeyRefused {
  is: "key_refused";
  key: string;
}

/** Nothing answers at its address on this machine. */
export interface OffersStateNotRunning {
  is: "not_running";
  address: string;
}

/** It could not be asked for another reason. */
export interface OffersStateUnreachable {
  is: "unreachable";
  why: string;
}

/** Where a provider's models come from, or why it cannot be used now. */
export type OffersState =
  | OffersStateListed
  | OffersStateFromCatalog
  | OffersStateFromConfig
  | OffersStateKeyMissing
  | OffersStateKeyRefused
  | OffersStateNotRunning
  | OffersStateUnreachable;

/** A host of another version. */
export interface OldHost {
  /** What ending it would interrupt. */
  running: Running;
  version: string;
}

/** What becomes of a question when nobody is there to answer it. */
export type OnAsk =
  /** It waits for somebody to come and answer it. */
  | "wait"
  /** It is refused, and the model goes on without what it asked for. */
  | "refuse"
  /** It ends the run. */
  | "fail"
  | NewerWord;

/** What the end of a connection means when nobody said that it would end. */
export type OnLost =
  /** The same as `Leave`. */
  | "detach"
  | NewerWord;

/**
 * Join the session: the answer is one moment of it, and `StreamItem`s follow
 * from exactly there.
 */
export interface Open {
  /**
   * The `Moment::position` or last `seq` of a client that was here before: it
   * gets the committed events since, instead of a page. Where those are more than
   * one message holds it gets the newest, and asks for the others with `History`.
   */
  after?: number | null;
  /**
   * About how many events the newest page holds. The host has its own default
   * and most.
   */
  limit?: number | null;
}

/** The owner opens a canvas, as with the + of the side panel. */
export interface OpenCanvas {
  name: string;
}

/**
 * Let the calls about files read the folder at `path`, which the owner chose in the app.
 *
 * A project of `Workspaces` and the worktrees of one need none of this.
 */
export interface OpenFolder {
  path: string;
}

/**
 * Have the model open a pull request for what the session did, in a turn of its own once the
 * session has nothing else to do.
 */
export interface OpenOwnPull {
  /** Whether it is a draft first. */
  draft?: boolean;
  /** What auto-merge does for it. Without them that stays off. */
  settings?: AutoMergeSettings | null;
}

/** What a list shows of a pull request. */
export interface OpenPull {
  /**
   * Whether it waits for a review by the person who is signed in. One that a team was asked
   * for does not count.
   */
  asks_me?: boolean;
  /** The login of who opened it. There is none when the account is gone. */
  author?: string | null;
  /** The branch that it goes to. */
  base: string;
  /** The branch that it brings in. */
  branch: string;
  checks: PullChecks;
  /** How many comments it has, those on the code and those of reviews included. */
  comments: number;
  /** Whose fork `branch` is in, when it is in one. */
  fork?: string | null;
  number: number;
  state: PullState;
  /** On one line. */
  title: string;
  updated_at?: string | null;
  /** The page of it at the host of the repository. */
  url: string;
}

/** The open pull requests of a project, as they were at most a minute ago. */
export interface OpenPulls {
  /** Whether there are others. */
  more?: boolean;
  /** The one that changed last is first. */
  pulls: OpenPull[];
  /** What went wrong, when `why` is `failed`. */
  reason?: string | null;
  /** `owner/name`, once the project is known to have a repository on GitHub. */
  repository?: string | null;
  /** Why there are none to show, when that is not because there are none. */
  why?: NoPulls | null;
}

/** Open the records of a session, whether it runs or not, as they are now. It starts nothing. */
export interface OpenRecords {
  id: SessionId;
}

/** One that is stored. */
export interface OpenSessionId {
  id: SessionId;
}

export interface OpenSessionNew {
  new: StartSession;
}

/** What every form of OpenSession has. */
export interface OpenSessionCommon {
  /**
   * The agent that the session is, for a program that builds its own. The program gives it
   * each time it opens the session, since only its instructions are stored.
   */
  agent?: DescribedAgent | null;
  /** The replies to what the last answer said it [needs](Need). */
  answers?: Answers;
  /** How much it counts that this app has it open. */
  as?: Shown;
  /**
   * Whether this app has a browser for the model, for a host that starts for this. The app
   * offers it to each host too, with `OfferBrowser`.
   */
  browser?: boolean;
  /**
   * Whether this app can show canvases, for a host that starts for this. The app offers that
   * to each host too, with `OfferCanvases`.
   */
  canvases?: boolean;
  /**
   * MCP servers of the app, for a host that starts for this. To replace those of one that
   * runs, and to hear what came of them, the app gives them again with
   * `GiveServers`.
   */
  mcp_servers?: GivenServer[] | null;
  /**
   * What it means when this app is gone without a word, if not what
   * `session.on_disconnect` says.
   */
  on_lost?: OnLost | null;
  /**
   * Whether this app goes on showing the session when its host has ended, and opens it
   * again when it is needed. Its host then ends as
   * `Present` says.
   */
  reopens?: boolean;
}

/** Open a session, in the host it has or in a new one. */
export type OpenSession = OpenSessionCommon & (
  | OpenSessionId
  | OpenSessionNew
);

/** A session that is open. */
export interface OpenedSession {
  /** What names it from here on. Unlike its ID, it stays when the session moves. */
  handle: string;
  id: SessionId;
  /** What else there is to say of how it opened, such as which worktree it got. */
  notes?: string[];
  warnings?: Warning[];
}

export interface OpeningOpened {
  opened: OpenedSession;
}

/**
 * Nothing was opened. The app asks its owner, and then opens it again with the reply in
 * `OpenSession::answers`.
 */
export interface OpeningNeeds {
  needs: Need;
}

/** What came of `OpenSession`. */
export type Opening =
  | OpeningOpened
  | OpeningNeeds;

/**
 * What a `tool_after` hook records about a result, beside the text the model
 * reads. It is stored with the result and never sent to a provider, so a
 * plugin can rebuild what it knows from the transcript without trusting what a
 * command printed.
 */
export interface OutputAnnotation {
  data: JsonValue;
  /** What `data` describes, in the plugin's own words. */
  kind: string;
  /** The plugin that recorded it. The host sets this. */
  plugin: string;
}

/** A stretch of what a command printed. */
export interface OutputPart {
  /** How many bytes the whole output has. */
  bytes: number;
  /** Where the rest starts. Absent at the end. */
  next?: number | null;
  /** Without the control sequences, so it can have fewer bytes than were read. */
  text: string;
}

/** The text of a `BlockKind::Outside`. */
export interface OutsideBlock {
  attachments?: AttachedFile[];
  /** Where it came from, as whoever sent it says. */
  from: string;
  message: string;
  msg_id?: MsgId | null;
  queue_id?: QueueId | null;
  steered?: boolean;
}

/**
 * Text that goes along with a message and is not its sender's: an issue, say, or what a
 * check found.
 */
export interface OutsideText {
  /** Where it came from, as in `Input::from`. */
  from: string;
  text: string;
}

/** One automation of the owner. */
export interface OwnAutomation {
  /** What it is for. Empty for one whose file can't be read. */
  about?: string;
  /** When it looks again, as RFC 3339. */
  check_at?: string | null;
  /** When it last looked whether there is something for it, as RFC 3339. */
  checked_at?: string | null;
  /** The folder that it works in. */
  cwd?: string | null;
  /**
   * Whether the owner turned it on before, and it is still what they said yes to, so that it
   * can run and be turned on without another look.
   */
  is_approved?: boolean;
  /** Its last run that ended, or what kept one from starting. */
  last?: AutomationRan | null;
  name: string;
  /** Whether it does nothing until the owner looks at it, or answers a run. */
  needs_you?: boolean;
  /** The next times at which it starts, as RFC 3339. */
  next?: string[];
  /** The runs that have not ended. */
  running?: AutomationWork[];
  state: OwnAutomationState;
  today: AutomationDay;
  trigger?: AutomationTrigger;
  /** What keeps one that is on from doing all of its work. */
  trouble?: string | null;
  /** What starts it, in words. */
  when?: string;
  /** Why Servo turned it off, or why its file can't be used. */
  why?: string | null;
  /** The workflow that a run starts, in place of a task. */
  workflow?: string | null;
}

/** Whether an automation is on, or why it is not. */
export type OwnAutomationState =
  | "on"
  | "off"
  /** Its file or a script of it is not the one that the owner said yes to. */
  | "changed"
  /** Its file can't be read. */
  | "broken"
  | NewerWord;

/** The automations of the owner. */
export interface OwnAutomations {
  /** Those that need the owner first, and each part by name. */
  automations: OwnAutomation[];
  /** What all of them together may cost in a day, in millionths of a dollar. */
  day_cost_micros: number;
  /** What all of them came to today, those that are deleted included. */
  today: AutomationDay;
}

/**
 * The memories, those of each project in the order that was asked, and then those for every
 * project.
 */
export interface OwnMemories {
  memories: OwnMemory[];
  /** Changes that the owner has to approve. */
  waiting: WaitingMemory[];
}

/** One memory. */
export interface OwnMemory {
  /** The one line that says the fact. */
  about: string;
  by: MemoryAuthor;
  /**
   * The folder that was asked about, for one of a project. Without one it is for every
   * project.
   */
  cwd?: string | null;
  /** What there is to say beyond that. */
  details?: string;
  important?: boolean;
  name: string;
  /** The day it was saved, such as `2026-12-31`. */
  saved?: string | null;
  /** What tells this text from another, for `ChangeMemory::seen`. */
  seen: string;
  /** The session it came from, which can be deleted. */
  session?: string | null;
}

/** One widget of the owner. */
export interface OwnWidget {
  /** What it is for. Empty for one whose files can't be used. */
  about?: string;
  /** What it shows, reads, reaches, and runs. */
  facts?: QuestionLine[];
  name: string;
  /** Where its line stands, for one that has a line and that the owner has turned on once. */
  place?: WidgetPlace | null;
  /** Why its files can't be used. */
  problem?: string | null;
  state: OwnWidgetState;
  /** Whether the owner said yes to all but their messages and what commands print. */
  without_messages?: boolean;
}

/** Whether a widget is on, or why it is not. */
export type OwnWidgetState =
  | "on"
  | "off"
  /** Its files are not those that the owner said yes to. */
  | "changed"
  /** It never was on. */
  | "new"
  /** Its files can't be used. */
  | "broken"
  | NewerWord;

/** The widgets of the owner. */
export interface OwnWidgets {
  /** Why no widget runs on this machine, when none can. */
  unavailable?: string | null;
  /** Those that were on once, in that order, and then the others by name. */
  widgets: OwnWidget[];
}

/** One workflow that can be started. */
export interface OwnWorkflow {
  /** What it does. Empty for one that can't be read. */
  about?: string;
  /** The folder that was asked about, for one of a project. The owner's own are for all. */
  cwd?: string | null;
  /** Its folder. */
  folder: string;
  /** What a run is given. */
  inputs?: FormInput[];
  limits?: WorkflowLimits;
  /** What it is started by. */
  name: string;
  /** What its agents, commands, and questions are called, in the order of the file. */
  steps?: string[];
  /** Why it can't be used. */
  trouble?: string | null;
  /**
   * When it last started, in milliseconds since 1970. Runs of sessions that are deleted are
   * not known any more.
   */
  used_at_ms?: number | null;
}

/** The workflows of the owner and of their projects. */
export interface OwnWorkflows {
  /**
   * The owner's own first, then those of each project in the order that was asked, and each
   * part by name.
   */
  workflows: OwnWorkflow[];
}

/** What is known of one version of a package. */
export interface PackageAbout {
  agents?: PackagePart[];
  /** The branch or the tag, and the commit, in words. */
  at: string;
  /** Whom it names, or the owner of the repository that it is in. */
  author?: string | null;
  commands?: PackagePart[];
  description?: string | null;
  /** The repository or the folder that it is from. */
  from: string;
  /** The plugin for Servo itself that is in it. */
  harness?: PackageHarness | null;
  name: string;
  /** The npm packages that it needs and does not have. */
  npm?: string[];
  /** The programs that commands in the sandbox find by name. */
  programs?: string[];
  /** What else it runs or connects to outside the sandbox. */
  runs?: PackageRun[];
  skills?: PackagePart[];
  /** What of it is not loaded. */
  skipped?: PackageSkipped[];
  variables?: PackageVariable[];
  version?: string | null;
}

/** What differs between the installed version and another one. */
export interface PackageDifference {
  /** The installed version. Its parts are missing when its files were changed. */
  before: PackageAbout;
  files?: PackageFile[];
  /** Where the package was, when it is somewhere else now. */
  moved_from?: string | null;
  /** Whether it is the approved version again, whose files were changed. */
  restores?: boolean;
}

/** One file that another version has otherwise. */
export interface PackageFile {
  /** Absent when there are too many files to compare the lines of each. */
  diff?: FileDiff | null;
  file: ChangedFile;
}

/** One Agent Plugin, which can be approved. */
export interface PackageFindingOne extends SeenPackage {
  kind: "one";
}

/** A list. Each is found by its name, with the same source. */
export interface PackageFindingSeveral {
  kind: "several";
  packages: ListedPackage[];
}

/** What a source led to. */
export type PackageFinding =
  | PackageFindingOne
  | PackageFindingSeveral;

/** This variable of Servo's own environment. */
export interface PackageGrantEnvironment {
  environment: string;
}

/** The secret stored under this name. */
export interface PackageGrantSecret {
  secret: string;
}

/** Where the value of a `PackageVariable` comes from. */
export type PackageGrant =
  | PackageGrantEnvironment
  | PackageGrantSecret
  | "settings";

/** A plugin for Servo itself: a program beside each session, outside the sandbox. */
export interface PackageHarness {
  /** What it can do in sessions, besides what it adds. */
  can?: HarnessPower[];
  canvases?: string[];
  /** The slash commands, without the slash. */
  commands?: string[];
  /** The command line that starts it. */
  line: string;
  /** What the model reads in every session. */
  prompt?: string | null;
  /** The providers of models, by their `api`. */
  providers?: string[];
  /** The places for commands to run in, by their `sandbox.mode`. */
  sandboxes?: string[];
  /** The commands in the model's shell. */
  tools?: string[];
}

/** It cannot be installed, and why. */
export interface PackageInsideRefused {
  refused: string;
}

/** How much of a `ListedPackage` is known. */
export type PackageInside =
  | "read"
  | "unread"
  | PackageInsideRefused;

/** An installed package. */
export interface PackageListing {
  about: PackageAbout;
  /** Whether it follows a branch, so that it can update by itself. */
  follows?: boolean;
  /** The variables that its servers need and were not given. */
  missing?: string[];
  /** How many bytes its programs have saved. */
  saved: number;
  state: PackageState;
  /** The version that it could have, when a look has found one. */
  update?: PackageNews | null;
  updates_by_itself?: boolean;
  /** For how many days a version has to have been known. */
  wait_days: number;
}

/** A version that Servo knows of and that is not installed. */
export interface PackageNews {
  /** The day Servo first saw it, such as `2026-12-20`. */
  since: string;
  version?: string | null;
  /** Whether it waits for the owner, because of what it changes. */
  waits?: boolean;
}

/** A command, a skill, or an agent. */
export interface PackagePart {
  description?: string | null;
  /** Its whole name, `<package>:<part>`. */
  name: string;
}

/** Something that a package runs, or connects to, outside the sandbox. */
export interface PackageRun {
  /** The command that the model reaches it by, when it is a server. */
  command?: string | null;
  /** The command line, or the address. */
  line: string;
  /** When it runs and what it gets, a sentence each. */
  notes?: string[];
}

export interface PackageSettingEnabled {
  enabled: boolean;
}

export interface PackageSettingUpdatesByItself {
  updates_by_itself: boolean;
}

export interface PackageSettingWaitDays {
  wait_days: number;
}

/**
 * Where the value of the variable `name` comes from, or nothing to keep it from the
 * package.
 */
export interface PackageSettingVariable {
  variable: {
    from?: PackageGrant | null;
    name: string;
  };
}

/** A setting of one package. */
export type PackageSetting =
  | PackageSettingEnabled
  | PackageSettingUpdatesByItself
  | PackageSettingWaitDays
  | PackageSettingVariable;

/** A part of a package that is not loaded. */
export interface PackageSkipped {
  what: string;
  why: string;
}

/** It is on, but for this many parts that were never shown. */
export interface PackageStatePartlyApproved {
  partly_approved: number;
}

/** Whether an installed package loads. */
export type PackageState =
  | "on"
  | "off"
  | "changed"
  | PackageStatePartlyApproved;

/** It has the version it would get. */
export interface PackageUpdateFindingCurrent {
  kind: "current";
}

/** It is held to a tag or a commit. */
export interface PackageUpdateFindingHeld {
  kind: "held";
  at: string;
}

/** There is a newer one, which it may have from this day on, such as `2026-12-20`. */
export interface PackageUpdateFindingTooYoung {
  kind: "too_young";
  from: string;
}

export interface PackageUpdateFindingReady extends SeenPackageUpdate {
  kind: "ready";
}

/** What a look for another version came to. */
export type PackageUpdateFinding =
  | PackageUpdateFindingCurrent
  | PackageUpdateFindingHeld
  | PackageUpdateFindingTooYoung
  | PackageUpdateFindingReady;

/** A variable that the servers of a package name. */
export interface PackageVariable {
  /** What the owner gave it. */
  given?: PackageGrant | null;
  /** Whether the servers do without it. */
  has_default?: boolean;
  /** Whether the environment of Servo has it. */
  in_environment?: boolean;
  name: string;
}

/**
 * One thing that can be done to a row, or on a page.
 *
 * Those of a page are in `Browser::actions` and those of a row
 * in `BrowserRow::actions`.
 */
export interface PageAction {
  /** What `PageAct::action` calls it. */
  id: string;
  /** The key that does it. One without a key is only in the list of all of them. */
  key?: PageKey | null;
  /**
   * Whether it lets something in or run, so that its key has to be pressed: a click on
   * the word for it does nothing. With `read_first` that is so anyway.
   */
  key_only?: boolean;
  /** What it does, in a word or two, such as `Stop`. */
  label: string;
  /**
   * Whether it says yes to what the row's details say, so that the surface does it only
   * while the end of them is on screen.
   */
  read_first?: boolean;
}

/** The choice, by its place. */
export interface PageAnswerChosen {
  chosen: number;
}

/** What the field held, as typed. It can be empty. */
export interface PageAnswerTyped {
  typed: string;
}

/** What the form was left with. */
export interface PageAnswerFilled {
  filled: PageFilled;
}

/** The answer to a `PageQuestion`. */
export type PageAnswer =
  | PageAnswerChosen
  | PageAnswerTyped
  | PageAnswerFilled;

/** The answer to an `AskOnPage`. */
export interface PageAnswered {
  /** Nothing when the person went back. */
  answer?: PageAnswer | null;
}

/** One answer to choose. */
export interface PageChoice {
  /** What an app knows this answer by, for one that it gives itself. The label is only for a person. */
  id?: string;
  label: string;
  /** What there is to know of it, beside it. */
  note?: string;
  /**
   * The `https` address that choosing it opens in the browser. The question stays up then,
   * and the command hears nothing of it.
   */
  opens?: string | null;
}

/**
 * A code for the person to enter somewhere else, such as on a web page.
 *
 * The surface puts it on the clipboard once it shows it, says so beside it, and does it
 * again when the person clicks on it. So it is never a secret.
 */
export interface PageCode {
  text: string;
  /** What there is to know of it, under it. */
  under?: PagePart[];
}

/** A place to type in. */
export interface PageField {
  /** What it says while it is empty. */
  hint?: string;
  /** Whether it takes several lines. A terminal opens the person's own editor on it. */
  lines?: boolean;
  /** Whether what is typed is not to be shown. */
  secret?: boolean;
  /** What it holds to begin with. */
  text?: string;
}

/** What a `PageForm` was left with. */
export interface PageFilled {
  /** The value that is chosen, by its place. */
  level?: number;
  /** Whether each switch is on. One whose own switch is off is off. */
  on?: boolean[];
  /** The items that are picked, by their places. */
  picked?: number[];
  /** What each line holds. */
  typed?: string[];
}

/**
 * Things to pick, and settings: lines to type in, some to turn on or off, and one with
 * several values.
 *
 * With both, the settings stand beside what is picked, or behind it where there is no room.
 */
export interface PageForm {
  /**
   * The line it opens on, by its place in `fields`. An `error` of
   * the question is said under it.
   */
  field?: number;
  /** Lines to type in, which stand before the other settings. */
  fields?: FormField[];
  /** What can be picked, any number of them but one at least. Empty for settings alone. */
  items?: FormItem[];
  /** The value it opens on, by its place in `levels`. */
  level?: number;
  /** What the values of `levels` are of, such as `Merge`. */
  level_name?: string;
  levels?: FormLevel[];
  /** What there is to know of the settings, when they are beside something to pick. */
  note?: string;
  switches?: FormSwitch[];
}

/** The letter itself, without `Ctrl`. */
export interface PageKeyLetter {
  letter: string;
}

/** The letter with `Ctrl`. */
export interface PageKeyCtrl {
  ctrl: string;
}

/**
 * A key that does a `PageAction`.
 *
 * A row's action comes before one of the page with the same key, and either comes before
 * what the surface does with a letter. The surface keeps `j`, `k`, `g` and `/`, and
 * `Ctrl` with `C` and `K`: an action that asks for one of those has no key.
 */
export type PageKey =
  | "enter"
  | PageKeyLetter
  | PageKeyCtrl;

/** What is being read, drawn exactly as given. */
export interface PagePartText {
  type: "text";
  /** The language that it is code in, such as `python`, for a surface that colors code. */
  language?: string | null;
  /**
   * What the part is called, drawn at the right of its first line and again
   * at the top while it is scrolled through.
   */
  marker?: string | null;
  text: string;
}

/** A file, with a number before each of its lines. The person can copy it. */
export interface PagePartSource {
  type: "source";
  /** The language that it is code in, such as `python`. */
  language?: string | null;
  /** The line, counted from 1, that it is opened at. */
  line?: number | null;
  text: string;
}

/** Words about what is being read, drawn dimmed so they are not taken for it. */
export interface PagePartNote {
  type: "note";
  text: string;
}

/**
 * A key of the terminal and what it does here, drawn as a note. A surface with buttons
 * leaves it out.
 */
export interface PagePartKeyHint {
  type: "key_hint";
  text: string;
}

/** Markdown, drawn as a reply is. */
export interface PagePartMarkdown {
  type: "markdown";
  text: string;
}

/** Words of several colours, some of which can lead to an address. */
export interface PagePartSpans {
  type: "spans";
  spans: PromptAdornmentSpan[];
}

/** A line across the page. */
export interface PagePartRule {
  type: "rule";
}

/** What the parts after it are about. */
export interface PagePartHeading {
  type: "heading";
  /** How many lines came and went in what is under it, each in its own colour. */
  counts?: LineCounts | null;
  /** What is said beside it, dimmed. */
  note?: string | null;
  text: string;
  tone?: Role;
}

/** One thing and what it is, its name in a column of its own. */
export interface PagePartField {
  type: "field";
  name: string;
  tone?: Role;
  value: string;
}

/** A command line, drawn as one the agent runs. */
export interface PagePartCommand {
  type: "command";
  text: string;
}

/** What a command printed, dimmed so that it stands apart from what is said of it. */
export interface PagePartOutput {
  type: "output";
  text: string;
}

/** The end of something that goes on elsewhere, in a dim box that has `title` in its edge. */
export interface PagePartPreview {
  type: "preview";
  text: string;
  title: string;
}

/** How much of a whole something is, or when it was. */
export interface PagePartBar {
  type: "bar";
  /**
   * The filled stretches, each where it begins and how long it is, in thousandths
   * of the width.
   */
  fill: ([number, number])[];
  name: string;
  tone: Role;
  value: string;
}

/**
 * Words that lead to another row of the browser, to another sheet of this one, or to
 * a sheet of another row.
 */
export interface PagePartLink {
  type: "link";
  row?: number | null;
  sheet?: Sheet | null;
  text: string;
}

/**
 * One of several things on a line, which the person goes through and takes. The command
 * is told of it with a `PageAct` of `action` and `id`.
 */
export interface PagePartEntry {
  type: "entry";
  action: string;
  id: string;
  /** What taking it does, in a word or two. */
  label: string;
  mark: BrowserCell;
  /** What it is called, in a column of its own, such as when it was. */
  name: string;
  /** What there is to say of it. This gives way when there is no room. */
  text: string;
  /** What is said at the right of the line, such as what it cost. */
  value?: string;
}

/** One record of the log, for a surface to lay out or to show as it is stored. */
export interface PagePartRecord {
  type: "record";
  /** When it was written, as a clock shows it. */
  clock?: string;
  /** The line the log holds for it, or nothing when it holds none. */
  json?: string | null;
  /** Its type, such as `tool.finished`. */
  kind: string;
  seq: number;
}

/** Parts under a line of their own, which the person opens and closes. */
export interface PagePartFold {
  type: "fold";
  name: string;
  /** Whether it is new, which is said beside its size. */
  new?: boolean;
  /** Whether it starts open. */
  open?: boolean;
  parts: PagePart[];
  /** The start of what is inside, for while it is closed. */
  preview?: string;
  /** What is said at the right of the line, such as a size. */
  size?: string;
}

/** One changed file, on a line. */
export interface PagePartFile {
  type: "file";
  /** Absent for a file that has no lines to count. */
  counts?: LineCounts | null;
  /** What became of it, in words. */
  note?: string;
  /** Where it is, from the top of the checkout. */
  path: string;
  status: ChangeStatus;
}

/** How one file differs, drawn as `/diff` draws it. */
export interface PagePartDiff {
  type: "diff";
  diff: FileDiff;
  /**
   * What `changes.file` takes, in a set of its own, for a surface that shows more of
   * the unchanged lines. Absent where the session cannot compare the file again.
   */
  file?: ChangedFile | null;
  /** The file, whose name says which language to colour it as. */
  path: string;
}

/**
 * One part of a page of `PageContent::Parts`, or of what is behind a row of a
 * `PageContent::Browser`.
 */
export type PagePart =
  | PagePartText
  | PagePartSource
  | PagePartNote
  | PagePartKeyHint
  | PagePartMarkdown
  | PagePartSpans
  | PagePartRule
  | PagePartHeading
  | PagePartField
  | PagePartCommand
  | PagePartOutput
  | PagePartPreview
  | PagePartBar
  | PagePartLink
  | PagePartEntry
  | PagePartRecord
  | PagePartFold
  | PagePartFile
  | PagePartDiff;

/**
 * Something to ask on a page.
 *
 * With no title it is a small list beside the row the person is on, with one it is a box
 * over the page, and with a `path` it has the whole page, as one step of
 * several. It has a field to type in, choices, or both, which answer it either way. With
 * a `form` it has that instead.
 */
export interface PageQuestion {
  choices?: PageChoice[];
  /** A code that the person takes somewhere else, under the text. */
  code?: PageCode | null;
  /** Why the last answer was not taken. To refuse one is to ask again with this. */
  error?: string | null;
  field?: PageField | null;
  /**
   * Several things to set at once, which `PageAnswer::Filled` answers. It has the whole
   * page, so the question has a `path`.
   */
  form?: PageForm | null;
  /**
   * What has to be read first. The question is then this with its choices, the last of
   * which changes nothing, and it uses none of the other fields.
   */
  page?: QuestionPage | null;
  /** The way to this step, such as `Permissions`, `Rules`, `Add a rule`. */
  path?: string[];
  /** The choice it opens on. */
  start?: number;
  /** What there is to know before answering. */
  text?: PagePart[];
  title?: string;
  /**
   * What answering does, in a word, such as `Save`. The surface has its own when there
   * is none.
   */
  verb?: string | null;
  /** What goes on while the question is up and can end it, in a line under the choices. */
  waits?: PromptAdornmentSpan[];
}

/** What would be done to a file. */
export type PermissionAccess =
  /** What would be done to a file. */
  | "read"
  /** What would be done to a file. */
  | "write"
  | NewerWord;

/** Do not run it, and tell the model why when there is a reason. */
export interface PermissionAnswerDeny {
  deny: {
    /**
     * Which bytes of `reason` came from the owner's keyboard: see
     * `Input::keyed`.
     */
    keyed?: Range_of_uint[];
    reason?: string | null;
  };
}

/** Run it, and remember these for the session. */
export interface PermissionAnswerSession {
  session: PermissionPattern[];
}

/**
 * Run it. The caller has written an `allow` entry for each of these to the
 * user config, and the session applies them from now on.
 */
export interface PermissionAnswerAlways {
  always: PermissionPattern[];
}

/** How the owner answered a permission question. */
export type PermissionAnswer =
  | PermissionAnswerDeny
  | "once"
  | PermissionAnswerSession
  | PermissionAnswerAlways;

/** The line that a `BlockKind::Permission` asks about. */
export interface PermissionBlock {
  agent?: AskingAgent | null;
  /** Absent while it waits, and when it was dropped with its turn. */
  answer?: PermissionDecision | null;
  by?: ApprovalBy | null;
  call_id?: CallId | null;
  items?: PermissionItem[];
  line: string;
  permission_id: PermissionId;
  reason?: string | null;
  /** Whether it asks to run the whole command again. */
  rerun?: boolean;
  shell?: AskingShell | null;
  /** Why the line could not be read. */
  unreadable?: string | null;
  /** The view of an MCP server that asks, when one does. */
  view?: AskingView | null;
}

/** An entry in config matched it. */
export interface PermissionCauseEntry {
  type: "entry";
  /** The glob, as it is written. */
  entry: string;
  /** The file that holds the entry, or `-c`. */
  source?: string | null;
}

/** No entry matched it, and the mode decided. */
export interface PermissionCauseMode {
  type: "mode";
  mode: PermissionMode;
  source?: string | null;
}

/** Servo refuses it whatever the entries say, for the reason given. */
export interface PermissionCauseGuard {
  type: "guard";
  reason: string;
}

/**
 * The command begins work of its own, such as a workflow, which the owner is asked
 * about in every mode.
 */
export interface PermissionCauseStart {
  type: "start";
  /** What would begin, a line each. */
  about: string[];
  /** What they are asked. */
  question: string;
  /** The same in parts, when it is a workflow. */
  workflow?: WorkflowStart | null;
}

/** The mode is `auto`, and the reviewer did not let it run. */
export interface PermissionCauseReviewer {
  type: "reviewer";
  /** There was no answer to the review, so nothing says the command is risky. */
  failed: boolean;
  /**
   * How many commands were flagged since the owner's last message, this one
   * included.
   */
  flagged: number;
  /** Why it was flagged, or what went wrong with the review. */
  reason: string;
}

/** Why an item was decided the way it was. */
export type PermissionCause =
  | PermissionCauseEntry
  | PermissionCauseMode
  | PermissionCauseGuard
  | PermissionCauseStart
  | PermissionCauseReviewer;

/** What a session would make of a line, which it is told without running it. */
export interface PermissionCheck {
  parts?: PermissionCheckPart[];
  /** The mode is `auto`, and the reviewer would decide. */
  reviewed?: boolean;
  /** Why the line cannot be read, when it would be asked about for that. */
  unreadable?: string | null;
  /** The strictest of its parts. */
  verdict: PermissionVerdict;
}

/** One command of a line, or one file it names. */
export interface PermissionCheckPart {
  /** How a file is used. Absent for a command. */
  access?: PermissionAccess | null;
  /**
   * What decided it. An entry with no source is something the owner allowed for the
   * session. Absent for a command that runs because it only reads, or only touches
   * the session.
   */
  cause?: PermissionCause | null;
  /**
   * The command's words, with `...` for one known only when it runs. For a file, its
   * absolute path.
   */
  text: string;
  verdict: PermissionVerdict;
}

/** How a permission question was answered. */
export type PermissionDecision =
  /** The line does not run. */
  | "deny"
  /** This line runs. */
  | "once"
  /** It runs, and the session remembers what was allowed. */
  | "session"
  /** It runs, and the user config holds an `allow` entry for it. */
  | "always"
  | NewerWord;

/** One entry in force, and where it was written. */
export interface PermissionEntry {
  pattern: PermissionPattern;
  /**
   * The file that holds it, or `-c`. Absent when it is known only to this
   * session.
   */
  source?: string | null;
  verdict: PermissionVerdict;
}

/**
 * Identifies one permission question, so an answer applies to that question
 * and no other.
 */
export type PermissionId = string;

/** One command in a line, or one file it names, and what was decided about it. */
export interface PermissionItem {
  access?: PermissionAccess | null;
  cause: PermissionCause;
  /** Where that part ends. */
  end?: number | null;
  kind: PermissionKind;
  /** The file, absolute. Absent for a command. */
  path?: string | null;
  /**
   * Where the part that raised it starts in the recorded line, in bytes.
   * Absent when the part is not in the line as written, such as a command
   * inside a quoted `bash -c`.
   */
  start?: number | null;
  /**
   * The glob offered for "this session" and "always". Absent when no glob can
   * describe the item.
   */
  suggested?: string | null;
  verdict: PermissionVerdict;
  /**
   * The command's words with quotes removed. A word that is only known when
   * the line runs, such as `$X`, is `null`. Empty for a file.
   */
  words?: (string | null)[];
}

/** What a pattern or an item is about. */
export type PermissionKind =
  /** What a pattern or an item is about. */
  | "command"
  /** What a pattern or an item is about. */
  | "file"
  | NewerWord;

/**
 * What happens to a command that no entry decides.
 *
 * Ordered from loosest to strictest, so the stricter of two is their maximum.
 */
export type PermissionMode =
  /** It runs. */
  | "all"
  /** A model reviews it, and the owner is asked about what it keeps flagging. */
  | "auto"
  /** The owner is asked. */
  | "manual"
  | NewerWord;

/** The config file named, or `-c`. */
export interface PermissionModeSourceConfig {
  config: string;
}

/** Where a session's mode came from. */
export type PermissionModeSource =
  | "default"
  | PermissionModeSourceConfig
  | "session"
  | "parent"
  | "sender";

/** A glob the owner allowed, for a command or for one kind of access to a file. */
export interface PermissionPattern {
  /** Set for a file, absent for a command. */
  access?: PermissionAccess | null;
  kind: PermissionKind;
  pattern: string;
}

/** What decides a session's commands right now. */
export interface PermissionReport {
  /** What Servo refuses by itself in every mode, one kind of command each. */
  always_refused?: string[];
  /** What the owner allowed for this session. */
  answers?: PermissionPattern[];
  entries?: PermissionEntry[];
  /**
   * Whether the sandbox also holds the file rules while a command runs.
   * Without it they are checked only where a command names a path.
   */
  files_enforced: boolean;
  /** Local ports the owner allowed for this session or for this project. */
  local_ports?: LocalPortGrants;
  mode: PermissionMode;
  mode_source: PermissionModeSource;
  /** The mode a project file asks for, when the owner chose another. */
  project_mode?: ProjectMode | null;
  /**
   * The built-in commands that run without a question in `manual`, with the
   * options that only read. Empty when the list is off.
   */
  read_only_commands?: string[];
  /** The model that reviews commands in `auto`, whichever mode the session is in. */
  reviewer?: ReviewerReport | null;
  /** The sites that a browser may open for the model, and those that it may not. */
  sites?: SiteGrants;
}

/**
 * What an entry says about what it matches.
 *
 * Ordered from loosest to strictest: the strictest match wins, whatever order
 * the entries were written in.
 */
export type PermissionVerdict =
  /**
   * What an entry says about what it matches.
   *
   * Ordered from loosest to strictest: the strictest match wins, whatever order
   * the entries were written in.
   */
  | "allow"
  /**
   * What an entry says about what it matches.
   *
   * Ordered from loosest to strictest: the strictest match wins, whatever order
   * the entries were written in.
   */
  | "ask"
  /**
   * What an entry says about what it matches.
   *
   * Ordered from loosest to strictest: the strictest match wins, whatever order
   * the entries were written in.
   */
  | "deny"
  | NewerWord;

/** Whether the session is at work. */
export type Phase =
  | "idle"
  | "working"
  /**
   * The session has ended and the connection closes next. One that closes with no
   * `ended` before it has lost its host.
   */
  | "ended"
  | NewerWord;

/** One row of a picker a slash command asks the frontend to show. */
export interface PickItem {
  /** The second line, when there is something more to say than the label. */
  detail?: string | null;
  /** What the row says: one line, already formatted by the command. */
  label: string;
  /**
   * A column the row is known by, drawn at the right edge and dimmed: the id
   * of what the label names. It gives up width before the label does.
   */
  trailing?: string | null;
}

/** Show the models a slash command offers, and answer with the one the person chose. */
export interface PickModel {
  offers: ModelOffers;
}

/** The parameters of `METHOD_UI_PICK`. */
export interface PickParams {
  items: PickItem[];
  session_id: SessionId;
  title: string;
}

/** The result of `METHOD_UI_PICK`. */
export interface PickResult {
  /** The row chosen, counted from zero; absent when the person backed out. */
  index?: number | null;
}

/**
 * A part of one message that is too long for a line.
 *
 * The parts of a message share an `id` and arrive in order, with other messages
 * between them. Joined, `data` is the message's JSON.
 */
export interface Piece {
  data: string;
  /** The sender's number for the message. */
  id: number;
  /** Whether the message is whole now. */
  last?: boolean;
}

/**
 * The owner pins a view above the message field, or takes it back. It counts for the tool, so
 * its next page takes the place of this one. The model is told.
 */
export interface PinMcpView {
  id: string;
  is_pinned: boolean;
}

/**
 * Pin a session, or stop that. It only says that lists show it first: what keeps its files is
 * `KeepSession`.
 */
export interface PinSession {
  id: SessionId;
  pinned: boolean;
}

/**
 * Settle where the session goes on, which a surface asks right before the first message
 * it sends. A new session can move to a worktree of its own then, as another session of the
 * same host.
 *
 * Whatever else is sent to the session waits until that is settled and goes to the session
 * that is left. Asked again, it answers the same. If it fails, nothing has moved, and the
 * next one that asks tries again.
 */
export interface Place {
  /**
   * The session that the next message of this client was typed in, when this one took its
   * place. What the message names is read there.
   */
  from?: SessionId | null;
}

/** A plan, and how far it is. */
export interface PlanFacts {
  /** Whether it was approved before, so that what waits is a changed copy. */
  changed?: boolean;
  done?: number;
  /** Whether the sandbox keeps the project as it is while it is held. */
  enforced?: boolean;
  failed?: number;
  /** The names of the files that come with it. */
  files?: string[];
  /** Its number in the session, from 1. */
  id: number;
  state?: PlanState;
  tasks?: PlanItem[];
  /** Empty until one was proposed. */
  title?: string;
  /** How many tasks there are, without those that were dropped or have others below them. */
  total?: number;
}

export interface PlanItemTask extends PlanTask {
  type: "task";
}

/** Tasks that don't need each other. */
export interface PlanItemAnyOrder {
  type: "any_order";
  tasks: PlanTask[];
}

/** One entry of a list of tasks. They are done from top to bottom. */
export type PlanItem =
  | PlanItemTask
  | PlanItemAnyOrder;

/**
 * What a notice about the session's plan says.
 *
 * The message is the whole of it. Its first line can end in two spaces and words that matter
 * less, and the lines after it are the owner's notes.
 */
export type PlanNote =
  | "approved"
  | "task_done"
  | "task_failed"
  | "task_waits"
  | "task_dropped"
  | "task_added"
  | "completed"
  /** Plan mode is on. */
  | "mode"
  /** Nothing keeps the model from changing the project in it. */
  | "not_enforced"
  /** Plan mode is off, with no plan. */
  | "off"
  /** The owner is to answer a plan. */
  | "proposed"
  /** The owner sent it back, or kept things as they were. */
  | "kept"
  /** It is to be done again. */
  | "task_open"
  /** One that this build does not know. */
  | "unknown"
  | NewerWord;

/** How a plan stands. */
export type PlanState =
  /** The model looks around and writes it. The project is held. */
  | "planning"
  /** The owner is to answer it, or a changed copy of it. The project is held. */
  | "waiting"
  /** It is approved, and its tasks are worked on. */
  | "working"
  /** No task is left to do. */
  | "completed"
  /** It is not worked on any more, or another session works on it. */
  | "ended"
  /** One that this build does not know. */
  | "unknown"
  | NewerWord;

/** A task of a plan. */
export interface PlanTask {
  below?: PlanItem[];
  change?: TaskChange | null;
  /** Such as `1.2`. It stays with the task, and the order of the list says what comes next. */
  number: string;
  /** With tasks below it, how those stand together. */
  state?: TaskState;
  /** Why it failed, waits, or was dropped. */
  why?: string | null;
  /** One line of Markdown. */
  words: string;
}

/** A step as the file of its workflow has it. */
export interface PlannedStep {
  /** How deep in groups it is. */
  depth: number;
  /** What one entry is called that it runs for, when it runs for each of several. */
  each?: string | null;
  kind: WorkflowStepKind;
  name: string;
  /** What makes it more than one start of one thing, in a few words each. */
  notes?: string[];
  /** Whether it runs again until something holds, or a number of times. */
  repeats?: boolean;
  /** The task, the command line, or the question, with names in `{{ }}`. Empty for a group. */
  text?: string;
}

export interface PluginRef {
  id: string;
  version: string;
}

/** One entry of the policy a reviewer goes by, in the owner's words. */
export interface PolicyEntry {
  /** The file that holds it, or `-c`. */
  source?: string | null;
  text: string;
}

/**
 * Say how much it counts from here on that this client is connected. One that goes from a
 * surface to something else leaves, as with `Leave`, and stays connected.
 */
export interface Present {
  as: ClientKind;
  /** As in `Hello`, for a client that becomes a surface. */
  env?: SurfaceEnv | null;
  /**
   * Whether its owner has the session in view, which only a surface can say. A surface
   * that never said has it in view.
   */
  in_view: boolean;
  /**
   * What it means when the connection ends without a word. `session.on_disconnect` says
   * so when this does not.
   */
  on_lost?: OnLost | null;
  /**
   * Whether it goes on showing the session when its host has ended, and has it opened again
   * when it is needed. A host with nothing to do stays for such a surface only while its
   * owner has the session in view, and not when that surface is of another version of Servo.
   */
  reopens?: boolean;
}

/** Say how much it counts from here on that this app has a session open. */
export interface PresentSession {
  /** A change to `Shown::Preview` is leaving, as closing the session is. */
  as: Shown;
  handle: string;
  /** Whether the owner has the session in view, for a `Shown::Surface`. */
  in_view: boolean;
}

/**
 * How a frontend should present a workspace's session.
 *
 * A resumed session runs where it was stored, so its surface reads the
 * presentation settings of that workspace rather than those of the directory the
 * resume was typed in.
 */
export interface Presentation {
  /** How much of a command the surface shows by default. */
  commands: CommandLevel;
  /** Whether changed lines are filled with a color where they are shown. */
  diff_tint?: boolean;
  /** How keys edit the line in the prompt field. */
  editing_mode: EditingMode;
  /** How the keys that the surface teaches are named. */
  key_names?: KeyNames;
  /** What an empty conversation has behind it. */
  logo?: Logo;
  /** The most options a completion list shows at once, or 0 for no list. */
  max_completions?: number;
  /** The most columns the conversation takes, or `None` for all there are. */
  max_width?: number | null;
  /** Whether new text fades in, and what is only news fades out. */
  motion?: boolean;
  /**
   * What the person is told while they look elsewhere, and how. A host from before it
   * had this says nothing of it.
   */
  notifications?: Notifications;
  /** The lights around the prompt. */
  prompt_lights?: PromptLights;
  /** Whether misspelled words of a message are marked. */
  spelling?: boolean;
  /** What a line sent while a turn runs does by default. */
  submit_while_running: SubmitWhileRunning;
  /** Whether the terminal's tab says how the session stands. */
  tab_status?: boolean;
  /** How much of a thought the surface shows while the model has it. */
  thinking?: ThinkingVerbosity;
  /** Whether an empty conversation shows a tip. */
  tips?: boolean;
  /** How much working the transcript folds into a summary. */
  transcript: TranscriptVerbosity;
}

/** Tell a widget that its button was pressed. */
export interface PressWidget {
  /** The id of the button, as the widget gave it. */
  id: string;
  /** The name of the widget. */
  widget: string;
}

/** Read what a text comes to that is being typed in answer to an `AskOnPage`. */
export interface PreviewAnswer {
  page_id: number;
  text: string;
}

/** Show text in the conversation, for the slash command that is running. */
export interface Print {
  /** What kind of note it is, for one that is styled apart. */
  notice?: string | null;
  /** Markdown, or a plain line when `notice` is set. */
  text: string;
}

/** What went wrong, and what to do about it. */
export interface Problem {
  hint?: string | null;
  message: string;
}

/** A program that is an agent, for whoever lists it. */
export interface ProgramInfo {
  /** The tokens it says it used. Its plan pays for them, so no budget counts them. */
  input_tokens: number;
  name: AgentProgram;
  /** Whether a plan of the owner pays for it, by what it says of its sign-in. */
  on_plan?: boolean;
  output_tokens: number;
  /** What the program calls its conversation, once it has said. */
  session?: string | null;
  version: string;
}

/** A program that is an agent, as the log records it. */
export interface ProgramVersion {
  name: AgentProgram;
  /** Whether a plan of the owner pays for it, by what it says of its sign-in. */
  on_plan?: boolean;
  version: string;
}

/**
 * Show what the slash command that is running is busy with.
 *
 * The line stands until a `Print` with the same `notice` or a warning takes its
 * place, and no longer than the command: the answer to `RunSlash` ends it.
 */
export interface Progress {
  notice: string;
  text: string;
}

/** The mode a project asks for, and where. */
export interface ProjectMode {
  /** The project's file that asks for it. */
  file: string;
  mode: PermissionMode;
}

/**
 * Where a prompt adornment sits around the input field.
 *
 * The two rows adjacent to the prompt are the slots: above it and below it,
 * each with a left edge and a right edge. A frontend draws every adornment for
 * its slot, separated by at least one cell. Within a slot, lower
 * `order` draws to the left of higher orders, and a
 * right-edge group is aligned against its edge. A frontend may shed right-edge
 * adornments on a narrow terminal.
 */
export type PromptAdornmentSlot =
  /** Above the prompt, against the left edge, after any activity readout. */
  | "above-left"
  /** Above the prompt, against the right edge, before the total clock. */
  | "above-right"
  /** Below the prompt, against the left edge. */
  | "below-left"
  /** Below the prompt, against the right edge. */
  | "below-right"
  | NewerWord;

/**
 * One styled span of a prompt adornment.
 *
 * Text is a single line of printable characters. A surface may flatten control
 * characters to spaces so an adornment cannot draw outside the row it was given.
 */
export interface PromptAdornmentSpan {
  /**
   * Whether it begins one of several things that the adornment lists. A surface that
   * lacks the room for all of them can leave out the last ones and say how many.
   */
  item?: boolean;
  /** The `https` address it leads to, for a surface that can open one. */
  link?: string | null;
  /** The semantic palette role it is drawn in. */
  role: Role;
  /** What the span says. */
  text: string;
  /**
   * Whether it is the sign of something that goes on. A surface that has one draws its
   * own turning sign in place of the text.
   */
  turning?: boolean;
}

/** What a system prompt was put together from. */
export interface PromptLayout {
  /** The directory the prompt names as the one to work in. */
  cwd: string;
  /** What the model can be told a change of. */
  parts: PromptPart[];
  /** Where each contribution's block stands in the text. */
  sections: PromptSection[];
}

/** The lights that go around the border of the terminal's prompt. */
export type PromptLights =
  /** A plain border. */
  | "none"
  /** Two lights of one color, with a trail of the same while a turn runs. */
  | "monotone"
  /** The same lights, with a trail in the colors of the rainbow. */
  | "rainbow"
  | NewerWord;

/** One thing a system prompt says, by the hash of how it says it. */
export interface PromptPart {
  /** The contribution it is in, such as `skills.index`. */
  block: string;
  /**
   * The first 16 hex digits of the text's sha256, or `entries` for a block whose
   * text is told apart by its entries. Absent when it is no longer there.
   */
  hash?: string | null;
  /** What it is, such as `skill`. Absent for the block itself. */
  kind?: string | null;
  /** What tells it from the others of its kind. For a block, how its text begins. */
  name: string;
}

/**
 * A session's system prompt and what it costs, for `SessionHandle::system_prompt`.
 *
 * The struct is `#[non_exhaustive]` so that a field added later does not stop a
 * frontend from compiling; the session builds one from `Default` and fills it.
 */
export interface PromptReport {
  /** What the base contribution is held to. */
  base_budget_tokens: number;
  /** The estimated size of the base contribution. */
  base_tokens: number;
  /**
   * One entry per contribution in the order they render. `core.index` is the
   * command index the model reads, and `core.base` is the part every session pays.
   * A secret redacted from the prompt does not change what these measured.
   */
  contributions: PromptSize[];
  /** The definitions `tools` measures, as the model is sent them. */
  definitions?: ToolDefinition[];
  /**
   * Where each contribution's block stands in `Self::text`, in the order they
   * stand, without the blank lines that join them. Empty when a redaction
   * straddled two blocks, which leaves no range to trust, and for an agent that
   * sends its parent's prompt as it was.
   */
  sections?: PromptSection[];
  /** The `budgets.system_prompt_warn_limit` the prompt is measured against. */
  system_prompt_warn_limit: number;
  /** The exact text sent as the system message, after redaction. */
  text: string;
  /**
   * One entry per tool definition sent beside the prompt. Empty for a session
   * that was started without tools.
   */
  tools: PromptSize[];
  /** The estimated size of the whole prompt, tools not included. */
  total_tokens: number;
  /**
   * What a person is told when the prompt is over that limit, and `None` when it
   * is not.
   */
  warning?: string | null;
  /** How to resolve `Self::warning`, and `None` when there is no warning. */
  warning_hint?: string | null;
}

/**
 * Where one contribution's block stands in a system prompt.
 *
 * Built with `PromptSection::new`: the struct is `#[non_exhaustive]` so that a
 * field added later does not stop a frontend from compiling.
 */
export interface PromptSection {
  /** The byte after the block's last. */
  end: number;
  /**
   * The contribution id, such as `core.base`. One that rendered two blocks is
   * named by two sections.
   */
  id: string;
  /** The byte of the text the block begins at. */
  start: number;
}

/**
 * What one named part of the prompt, or of the tool schema, costs.
 *
 * Built with `PromptSize::new`: the struct is `#[non_exhaustive]` so that a field
 * added later does not stop a frontend from compiling.
 */
export interface PromptSize {
  /** Bytes of rendered text, or of the tool's JSON. */
  bytes: number;
  /** What the part is: a contribution id such as `core.base`, or a tool's name. */
  id: string;
  /** The estimated tokens for those bytes. An estimate, not a tokenizer's count. */
  tokens: number;
}

/** What plugins draw around the prompt field. */
export interface PromptState {
  /**
   * The adornments that have something to draw, in registration order. Whatever
   * moves in one is the client's to animate.
   */
  adornments?: Adornment[];
  /** The first status a plugin has to show. */
  status?: string | null;
}

export interface Prompts {
  /** At most 1,000, the newest last. */
  prompts: string[];
}

/** A provider that was added. */
export interface ProviderAdded {
  name: string;
  /** The config file that names it now. */
  path: string;
}

/** What a provider that answered said. */
export interface ProviderChecked {
  /** Its models, newest first, or none when it has no list. */
  models: OfferedModel[];
  /** What the person has to know, such as that the key was not checked. */
  note?: string | null;
}

/** A provider that can be set up. */
export interface ProviderChoice {
  /** The API to ask it over, for one that is not built in. */
  api?: string | null;
  /**
   * Where it is, or empty when that has to be asked. It can hold blanks to fill in,
   * such as `https://${ACCOUNT}.example.com`.
   */
  base_url: string;
  /** The variables its key is usually in. */
  key_env?: string[];
  /** Those of them that are set. */
  key_env_set?: string[];
  /** It is a server on this machine, which needs no key. */
  local?: boolean;
  /** What the config would call it, which is a name that is free. */
  name: string;
  /** The built-in provider it is, if it is one. */
  preset?: string | null;
  /** It answered just now. */
  running?: boolean;
  /**
   * It is reached through a program that is signed in on its own, so it is asked for
   * no key.
   */
  signs_in?: boolean;
  /** What it calls itself. */
  title: string;
  /** It comes from the public catalog, so nobody has tried it with Servo. */
  untested?: boolean;
}

/** What can be set up, and how. */
export interface ProviderChoices {
  /**
   * Whether a key that is typed can be stored. Without it a key has to be in a
   * variable.
   */
  keeps_keys: boolean;
  providers: ProviderChoice[];
}

/**
 * What the config calls the provider that was set up, or nothing when the person backed
 * out.
 */
export interface ProviderChosen {
  name?: string | null;
}

/** The configured providers. */
export interface ProviderList {
  /**
   * Whether no session can start before a provider is set up, because no model is
   * configured that a new one would ask.
   */
  needs_setup: boolean;
  providers: ConfiguredProvider[];
}

/** One provider and what it offers. */
export interface ProviderOffers {
  /** What a person calls it, when something says so. */
  display_name?: string | null;
  /** When it last listed its models, in seconds since 1970. */
  listed_at?: number | null;
  /** Its models, newest first where that is known. */
  models: OfferedModel[];
  /** What the config calls it. */
  name: string;
  state: OffersState;
}

/**
 * Provider-owned metadata attached to one message block.
 *
 * The harness never interprets it: a provider stores whatever its dialect
 * needs to carry a block back on a later request, such as a thinking
 * signature or an encrypted reasoning item, and returns it unchanged. It is
 * part of the log because a resumed session must be able to replay the same
 * bytes the live one sent.
 */
export type ProviderOpaque = JsonValue;

/** A provider that was removed. */
export interface ProviderRemoved {
  path: string;
  /** The stored key that went with it, by name. */
  secret?: string | null;
}

/** A provider to check, and then to add. */
export interface ProviderSetup {
  /** The API, for one that is not built in. */
  api?: string | null;
  /** Where it is, when that is not what its preset says. */
  base_url?: string | null;
  /** The effort that model is asked for, when it is not left to the model. */
  default_effort?: string | null;
  /** The model that new sessions start on from now on. */
  default_model?: string | null;
  key?: SetupKey;
  /** What the config calls it. */
  name: string;
  /** The permission mode that new sessions start in from now on. */
  permissions?: PermissionMode | null;
  preset?: string | null;
  /** The model of it that reviews commands from now on. */
  reviewer?: string | null;
}

/** A provider that answered. */
export interface ProviderTested {
  /** What it answered, and what is known of the models that the config names, in Markdown. */
  markdown: string;
}

/** A pull request with all that its page shows. */
export interface Pull {
  /** Lines. */
  added: number;
  /** What was attached to it, the newest first. */
  artifacts?: PullArtifact[];
  /** Who was asked for a review and has not given it: a login, or the name of a team. */
  asked: string[];
  /** All of them, in the order that GitHub has. */
  checks: PullCheck[];
  /** When it was merged, or closed without that. */
  closed_at?: string | null;
  /** The issues that it closes once it is merged. */
  closes: ClosedIssue[];
  /** The oldest first. */
  comments: PullComment[];
  /** The oldest first. */
  commits: PullCommit[];
  /** Whether it conflicts with its base. GitHub does not always know yet. */
  conflicts?: boolean | null;
  created_at?: string | null;
  files: PullFile[];
  /** The newest commit of its branch. */
  head: string;
  labels: PullLabel[];
  /** How many of each GitHub has more. */
  left_out: PullLeftOut;
  /** The login of who merged it. */
  merged_by?: string | null;
  removed: number;
  /** What the repository's rules still ask of its reviewers, or that they have it. */
  review?: ReviewState | null;
  /** The last one of each person. */
  reviews: PullReview[];
  /** What a list shows of it. */
  summary: OpenPull;
  /** What its author wrote about it, as Markdown. */
  text: PullText;
}

/** One pull request, as it was at most a minute ago. */
export interface PullAnswer {
  pull?: Pull | null;
  /** What went wrong, when `why` is `failed`. */
  reason?: string | null;
  /** `owner/name`, once the project is known to have a repository on GitHub. */
  repository?: string | null;
  /** Why there is no `pull`. A number that GitHub has no pull request for is `not_visible`. */
  why?: NoPulls | null;
}

/** A document or a page that somebody, or a check, attached to a pull request. */
export interface PullArtifact {
  at?: string | null;
  author?: string | null;
  /** The commit that it is about. */
  commit?: string | null;
  name: string;
  number: number;
  /** Whether it is a web page, which only GitHub shows. Its `text` is empty. */
  page?: boolean;
  /** Markdown. */
  text: PullText;
}

/** A check, or a commit status. */
export interface PullCheck {
  ended_at?: string | null;
  /** The job of GitHub Actions that it is, whose log can be read. */
  job?: number | null;
  name: string;
  started_at?: string | null;
  state: CheckState;
  /** The page that tells more. Whoever runs the check chose it. */
  url?: string | null;
}

/** How the checks of a pull request's newest commit stand. */
export interface PullChecks {
  failed: number;
  /** Those that failed, and then those that run. */
  open?: PullCheck[];
  passed: number;
  running: number;
}

/** Whom a pull request can ask, and its labels, as they were at most a minute ago. */
export interface PullChoices {
  labels: PullLabel[];
  /** The logins of who has access to the repository. Teams are not among them. */
  people: string[];
  /** What went wrong, when `why` is `failed`. */
  reason?: string | null;
  /** Why there are none to show, when that is not because there are none. */
  why?: NoPulls | null;
}

/** A comment on the pull request, or on its code. */
export interface PullComment {
  at?: string | null;
  author?: string | null;
  /** What it is about, when that is code. */
  place?: CommentPlace | null;
  /** The review that it came with, which `reviews` need not have. */
  review?: string | null;
  text: PullText;
}

export interface PullCommit {
  at?: string | null;
  /** The login of who wrote it, or the name in the commit where no account has its address. */
  author?: string | null;
  /** How its checks stand together, when it has some. */
  checks?: CheckState | null;
  /** The whole of its ID. */
  id: string;
  message: PullText;
}

export interface PullFile {
  /** Lines. */
  added: number;
  /** What it was called before. */
  from?: string | null;
  /**
   * The hunks of a unified diff. GitHub gives none for a large file and for one that is not
   * text.
   */
  patch?: PullText | null;
  path: string;
  removed: number;
  state: PullFileState;
}

export type PullFileState =
  | "added"
  | "removed"
  | "modified"
  | "renamed"
  | "copied"
  /** One that this build does not know. */
  | "other"
  | NewerWord;

export interface PullLabel {
  /** What it is for. Only `PullChoices` has it. */
  about?: string | null;
  /** Six hexadecimal digits. */
  color?: string | null;
  name: string;
}

/** How many are not in the answer. The page on GitHub has them. */
export interface PullLeftOut {
  checks: number;
  comments: number;
  commits: number;
  files: number;
  reviews: number;
}

/** Which pull request of the session a `NoteBlock` offers to auto-merge. */
export interface PullNote {
  number: number;
}

export interface PullReview {
  at?: string | null;
  author?: string | null;
  /** What `PullComment::review` names it by. */
  id: string;
  /** That of the last one with which the person approved or asked for changes, if any did. */
  state: ReviewState;
  text: PullText;
}

export type PullState =
  | "draft"
  | "open"
  | "merged"
  | "closed"
  /** One that this build does not know. */
  | "other"
  | NewerWord;

/** Push a branch that has accepted suggestions, and open a pull request for it. */
export interface PullSuggestions {
  /** The `SuggestionMade::branch`. */
  branch: string;
  /** The `Suggested::cwd`. */
  cwd: string;
}

/** A text of somebody on GitHub. */
export interface PullText {
  /** Whether its end is missing. */
  cut?: boolean;
  text: string;
}

/**
 * What a `BlockKind::Question` asks the owner. The log has what they answered only for one
 * that waited while the model worked.
 */
export interface QuestionBlock {
  /** What each choice does, in the order of the choices. Empty when they say it themselves. */
  about?: string[];
  /** The agent that asks, when it is not the session itself. */
  agent?: AskingAgent | null;
  allow_blank?: boolean;
  /**
   * The sentence of the question that asks, word for word, when more stands around it than
   * a person reads at once. Only what wrote the question says it, so that no text from
   * elsewhere in it can pass for what is asked.
   */
  asks?: string | null;
  call_id: CallId;
  choices?: string[];
  /** What the key that refuses does, such as `Back`. */
  decline?: string | null;
  /** What to say of each choice while the owner is on it, in the order of the choices. */
  details?: string[];
  /** The choice that is selected first, counted from 0. */
  first?: number;
  /**
   * The heading that each choice stands under, in the order of the choices. Choices that
   * follow each other under the same one share it, and an empty one is none.
   */
  groups?: string[];
  /**
   * Whether it waits on when the turn that runs beside it ends, because no call of that
   * turn asked it. The host says so.
   */
  is_beside?: boolean;
  /** Whether the model works on while it waits. */
  later?: boolean;
  /** What there is to know before answering, under the question's words. */
  lines?: QuestionLine[];
  /**
   * Whether the words of the question, its `details`, and its `previews` are Markdown as
   * GitHub reads it in a comment, which keeps line breaks, with `mermaid` fences for
   * diagrams. Otherwise they are plain text.
   */
  markdown?: boolean;
  multiple?: boolean;
  /** Whether a free-form answer is one line. */
  one_line?: boolean;
  /** Whether the choices are all there is to answer, so that no field offers more. */
  only_choices?: boolean;
  /** Absent while it waits. */
  outcome?: QuestionOutcome | null;
  /** Whether the owner may answer in their own words instead of with a choice. */
  own_words?: boolean;
  /**
   * What has to be read before it can be answered. The last of `choices` then changes
   * nothing.
   */
  page?: QuestionPage | null;
  /**
   * The choices that are picked before the owner changes anything, counted from 0. Only a
   * question that takes several has any.
   */
  picked?: number[];
  /**
   * What each choice looks like, such as code or a layout, in the order of the choices.
   * An empty one is none. It is Markdown where `markdown` says so, and
   * otherwise shown exactly as it is, but for a [fence](preview_of) around all of it.
   */
  previews?: string[];
  question: string;
  question_id: QuestionId;
  /**
   * The choice that the asker would take, counted from 0. It only sets a label: where the
   * selection starts is `first`.
   */
  recommended?: number | null;
  /** Whether the warning says what was wrong with the answer before. */
  refused?: boolean;
  /**
   * Whether the answer is a secret, so that the field shows only how much was typed. A
   * surface that cannot hide it does not show the question.
   */
  secret?: boolean;
  /** The questions that are asked together, when it is several. */
  steps?: QuestionStep[];
  /** What the key that answers does, in a word or two, such as `Check`. */
  submit?: string | null;
  title?: string | null;
  /** One line on what is not as usual about it, which stands out. */
  warning?: string | null;
  /** The workflow that the title begins with, as it is written there. */
  workflow?: string | null;
}

/** Identifies one question from the model, separate from an approval. */
export type QuestionId = string;

/** One thing and what it is. */
export interface QuestionLineField {
  type: "field";
  name: string;
  value: string;
  /** Whether it deserves a second look. */
  warns?: boolean;
}

/** Text exactly as it is, of any number of lines. */
export interface QuestionLineText {
  type: "text";
  /** The language that it is code in, such as `python`, for a surface that colors code. */
  language?: string | null;
  text: string;
}

/** Words of Servo's own about the rest. */
export interface QuestionLineNote {
  type: "note";
  text: string;
}

/** A row like those of widgets. */
export interface QuestionLineRow {
  type: "row";
  row: WidgetPiece[];
  /** The widget that would show it, when it is a line of one. */
  widget?: string | null;
}

/** A line that a change adds. */
export interface QuestionLineAdded {
  type: "added";
  text: string;
}

/** A line that a change takes away. */
export interface QuestionLineRemoved {
  type: "removed";
  text: string;
}

/** Something that this version does not know. */
export interface QuestionLineUnknown {
  type: "unknown";
}

/** What a `QuestionSection` says. */
export type QuestionLine =
  | QuestionLineField
  | QuestionLineText
  | QuestionLineNote
  | QuestionLineRow
  | QuestionLineAdded
  | QuestionLineRemoved
  | QuestionLineUnknown;

/** How the owner answered a question. */
export type QuestionOutcome =
  /**
   * The owner supplied an answer. The answer itself is command output, not
   * part of this record.
   */
  | "answered"
  /** The owner declined to answer. */
  | "declined"
  /** The turn, call, or surface ended before an answer was resolved. */
  | "cancelled"
  /** The model took back a question that waited. */
  | "withdrawn"
  | NewerWord;

/**
 * The page of a question whose choices are only taken once it was read.
 *
 * The last choice is the one that changes nothing. It is selected when the page opens, and
 * it can be taken at once. A surface takes the others only after the end of the page was on
 * screen.
 */
export interface QuestionPage {
  /** What it is about, on one line. */
  about: string;
  /** The way to it, such as `Proposed automation` and then its name. */
  path: string[];
  /**
   * What there is to read on the whole screen, with notes and answers of its own. It takes
   * the place of everything else here, which is for a surface that can't show it. The
   * question's choices are then the labels of its answers.
   */
  review?: QuestionReview | null;
  sections: QuestionSection[];
}

/** The owner's non-blank free-form answer, preserved exactly. */
export interface QuestionReplyAnswered {
  answered: string;
}

/**
 * The owner's chosen offered choices and optional non-blank free-form
 * context. Choices are distinct and in the order submitted. With no choice, the
 * context is the whole answer, which only a question that takes
 * `own_words` accepts.
 */
export interface QuestionReplyAnsweredChoices {
  answered_choices: {
    choices: string[];
    context?: string | null;
  };
}

/**
 * What the owner typed in the masked field of a question that asks for a
 * `secret`. No other question takes it, and that one takes no
 * other answer.
 */
export interface QuestionReplySecret {
  secret: SecretAnswer;
}

/**
 * What became of the `review` of a question that has one. No
 * other question takes it, and that one takes one of its choices too, from a surface that
 * shows no review.
 */
export interface QuestionReplyReviewed {
  reviewed: ReviewReply;
}

/**
 * What the owner says to each of the `steps` of a question, in
 * their order. Each is an `Answered`, an
 * `AnsweredChoices`, or nothing for one that was left out. At
 * least one has an answer.
 */
export interface QuestionReplyAnsweredSteps {
  answered_steps: (QuestionReply | null)[];
}

/** The owner's reply to a pending question. */
export type QuestionReply =
  | QuestionReplyAnswered
  | QuestionReplyAnsweredChoices
  | QuestionReplySecret
  | QuestionReplyReviewed
  | QuestionReplyAnsweredSteps
  | "declined"
  | "unavailable"
  | "cancelled";

/**
 * What the owner reads, in tabs, with a box for their notes under it.
 *
 * The notes are kept while they go from tab to tab. `Enter` turns the box into the answers,
 * with the notes below them. Without answers it sends the notes.
 */
export interface QuestionReview {
  answers?: ReviewChoice[];
  /** What the empty notes box says. */
  hint?: string;
  /** What they wrote before and did not send. */
  notes?: string;
  /** The tab that it opens on, counted from 0. */
  start?: number;
  tabs?: ReviewTab[];
  /** What it says once they chose an answer that needs notes. */
  wanted?: string;
}

/** A part of a `QuestionPage` under a title of its own. */
export interface QuestionSection {
  lines: QuestionLine[];
  title: string;
}

/** One of the questions that a `QuestionRequest` asks together. */
export interface QuestionStep {
  /** What each choice does, in the order of the choices. Empty when they say it themselves. */
  about?: string[];
  /**
   * The sentence of the question that asks, word for word, when more stands around it than
   * a person reads at once. Only what wrote the question says it, so that no text from
   * elsewhere in it can pass for what is asked.
   */
  asks?: string | null;
  choices?: string[];
  /** What the key that refuses does, such as `Back`. */
  decline?: string | null;
  /** What to say of each choice while the owner is on it, in the order of the choices. */
  details?: string[];
  /** The choice that is selected first, counted from 0. */
  first?: number;
  /**
   * The heading that each choice stands under, in the order of the choices. Choices that
   * follow each other under the same one share it, and an empty one is none.
   */
  groups?: string[];
  /**
   * Whether it waits on when the turn that runs beside it ends, because no call of that
   * turn asked it. The host says so.
   */
  is_beside?: boolean;
  /** What there is to know before answering, under the question's words. */
  lines?: QuestionLine[];
  /**
   * Whether the words of the question, its `details`, and its `previews` are Markdown as
   * GitHub reads it in a comment, which keeps line breaks, with `mermaid` fences for
   * diagrams. Otherwise they are plain text.
   */
  markdown?: boolean;
  multiple?: boolean;
  /** Whether a free-form answer is one line. */
  one_line?: boolean;
  /** Whether the choices are all there is to answer, so that no field offers more. */
  only_choices?: boolean;
  /** Whether the owner may answer in their own words instead of with a choice. */
  own_words?: boolean;
  /**
   * The choices that are picked before the owner changes anything, counted from 0. Only a
   * question that takes several has any.
   */
  picked?: number[];
  /**
   * What each choice looks like, such as code or a layout, in the order of the choices.
   * An empty one is none. It is Markdown where `markdown` says so, and
   * otherwise shown exactly as it is, but for a [fence](preview_of) around all of it.
   */
  previews?: string[];
  question: string;
  /**
   * The choice that the asker would take, counted from 0. It only sets a label: where the
   * selection starts is `first`.
   */
  recommended?: number | null;
  /** Whether the warning says what was wrong with the answer before. */
  refused?: boolean;
  /**
   * Whether the answer is a secret, so that the field shows only how much was typed. A
   * surface that cannot hide it does not show the question.
   */
  secret?: boolean;
  /** What the key that answers does, in a word or two, such as `Check`. */
  submit?: string | null;
  /** What it is called among the others, on one line. */
  title: string;
  /** One line on what is not as usual about it, which stands out. */
  warning?: string | null;
  /** The workflow that the title begins with, as it is written there. */
  workflow?: string | null;
}

/** Names one queued message, so it can be taken back. */
export type QueueId = string;

/** A file attached to a message that waits, told without its bytes. */
export interface QueuedFile {
  /** How large it is. 0 when the session no longer has it. */
  bytes?: number;
  /** Its media type, such as `image/png`. */
  kind?: string;
  name: string;
  /** The hash of its bytes in lower-case hex, by which a surface knows a file it sent. */
  sha256?: string;
}

/** One message that waits for the session to read it. */
export interface QueuedInput {
  /** The names of the files attached to it. */
  attachments?: string[];
  /** Which lines of files go with it. */
  excerpts?: NamedFile[];
  /** Where in `text` are the names that are read when it is sent, in bytes. */
  expand?: Range_of_uint[];
  /** The same files in the same order, with what each one is. */
  files?: QueuedFile[];
  id: QueueId;
  /**
   * Whether it was steered into the running turn, which reads it at its next
   * round.
   */
  steering?: boolean;
  /**
   * What it says, redacted. Taking it back gives the text as it was typed. One that came
   * from somewhere else says where first, and cannot be taken back.
   */
  text: string;
  /**
   * The turn that will read it: one of its own, or the running turn when it was
   * steered.
   */
  turn_id: TurnId;
}

export interface Range_of_uint {
  end: number;
  start: number;
}

/** Read one of the `DefinedAgents`, to change it. */
export interface ReadAgent {
  /** As it was listed with. */
  cwd?: string | null;
  path: string;
}

/** Read how much of a conversation the owner wants apps to show. */
export interface ReadAppSettings {
  /** The folder of a session that has not begun, to be told the mode it would start in. */
  cwd?: string | null;
}

/** Ask what waits for the owner that no session has to be open for. */
export interface ReadAttention {
  /**
   * A folder in the project that they work in. Without one it is only what is for every
   * project. Nothing waits in one that is not trusted.
   */
  cwd?: string | null;
}

/**
 * Read how the session's pull requests stand. `AutoMergeStatus` is told from then on,
 * whenever it is another.
 */
export interface ReadAutoMerge {
  /**
   * Ask GitHub before it is answered. Servo asks by itself for as long as a surface shows the
   * session.
   */
  refresh?: boolean;
}

/** Read one automation whole. */
export interface ReadAutomation {
  name: string;
}

/**
 * Ask what ran since this was last asked, by an app or by a terminal that started. Whoever
 * asks is told once.
 */
export interface ReadAutomationNews {
}

/** Asks which automation started a session. */
export interface ReadAutomationOf {
  session: SessionId;
}

/**
 * Read a file that was sent with a message, as
 * `SessionDriver::read_blob` does, a part of at most
 * 2 MiB at a time.
 */
export interface ReadBlob {
  blob: BlobRef;
  /** Where to start, in bytes. */
  offset?: number;
}

/**
 * Which blocks to read, as it is asked for: the newest, or those beside the one block that is
 * named.
 */
export interface ReadBlocks {
  after?: BlockId | null;
  /** The `seq` of an event will do here as well. */
  around?: BlockId | null;
  before?: BlockId | null;
  /** About how many, or `VIEW_LIMIT`. */
  limit?: number | null;
}

/** Ask what the browser holds of some projects. */
export interface ReadBrowserProjects {
  projects: string[];
  /**
   * Sessions that are about to be deleted, which count as gone in
   * `is_unused`.
   */
  without?: SessionId[];
}

/** Read the tabs that a session had, for when the app was started again. */
export interface ReadBrowserTabs {
  id: SessionId;
}

/** Read what a canvas shows. */
export interface ReadCanvas {
  name: string;
  /** An older version of a page. */
  version?: number | null;
}

/**
 * Read what a card about a session says beyond its row. It starts no host and does not mark
 * the session as seen.
 */
export interface ReadCard {
  id: SessionId;
}

/** Read which states of the files can be compared now. */
export interface ReadChangeViews {
}

/**
 * Read a stretch of one file as it was before or after the change, at most 2 MiB at a time,
 * for a surface that shows something else than its lines. One of more than 32 MiB is refused.
 */
export interface ReadChangedContent {
  /** Where to start, in bytes. */
  offset?: number;
  /** What `ReadChanges` answered, with no other file in it. */
  set: ChangeSet;
  side: ChangeSide;
}

/** What changed in each release up to this one. */
export interface ReadChangelog {
}

/** Read which files differ in one view, as they are now. */
export interface ReadChanges {
  view: ChangeView;
}

/** Read the end of the log of a check, by its `PullCheck::job`. */
export interface ReadCheckLog {
  job: number;
  root: string;
}

/** Read what each of some commands changed, for a surface that shows it beside them. */
export interface ReadCommandChanges {
  /** The ids of their calls. */
  calls: string[];
}

/** Read how full the session's context is. */
export interface ReadContextUse {
}

/** The system prompt, its parts, and the tool definitions. */
export interface ReadDataPrompt {
  source: "prompt";
}

/** The request a `model.request` event recorded, encoded again and compared. */
export interface ReadDataRequest {
  source: "request";
  /** The event's `seq`. */
  seq: number;
}

/** Read what a screen shows about the session, by the source's name. */
export type ReadData =
  | ReadDataPrompt
  | ReadDataRequest;

/**
 * Ask what deleting a session with its agents would remove, and what stays. It changes
 * nothing. One that runs cannot be deleted.
 */
export interface ReadDeletion {
  id: SessionId;
}

/** Read what opening a row of a page shows. */
export interface ReadDetail {
  page_id: number;
  /** The row, counted from zero. */
  row: number;
  /** Which of the things behind a row of a browser. A table has only one. */
  sheet?: Sheet | null;
}

/**
 * Read the conversation of a session from its log, as the events that it is made of. Nothing is
 * started or run for it. For a surface that draws events: an app has `ReadSession`.
 */
export interface ReadEvents {
  /** The events around the one with this `seq`. Left out, the newest. */
  around?: number | null;
  id: SessionId;
}

/** Read the picture of somebody whom an answer about the pull requests of `root` named. */
export interface ReadFace {
  /** Their login, as that answer has it. */
  login: string;
  root: string;
}

/** Read a file of a project. */
export interface ReadFile {
  /** As `ListFiles::path`. */
  path: string;
  /** As `ListFiles::root`. */
  root: string;
}

/** Read how one file differs, as it was when the set it is from was made. */
export interface ReadFileChanges {
  /**
   * How many unchanged lines to have before and after each change, 3 when absent. A
   * number larger than any file gives all of its lines.
   */
  around?: number | null;
  /** What `ReadChanges` answered, with no other file in it. */
  set: ChangeSet;
}

/**
 * Read a stretch of a file of a project, whatever is in it and however large it is, so that
 * an app can show a part of it or put it together.
 */
export interface ReadFilePart {
  /** How many bytes to read, at most 2 MiB, which it also is when absent. */
  limit?: number | null;
  /** Where to start, in bytes. */
  offset?: number;
  /** As `ListFiles::path`. */
  path: string;
  /** As `ListFiles::root`. */
  root: string;
  /**
   * The `FilePart::version` of the parts before this one. A file that is another one by
   * now is refused as `changed`.
   */
  version?: string | null;
}

/** A view reads a resource of its server. */
export interface ReadForMcpView {
  id: string;
  uri: string;
}

/** Ask what is new in a fork that has a worktree of its own. */
export interface ReadForkChanges {
  id: SessionId;
}

/** Read how one of the files of a fork differs. */
export interface ReadForkFile {
  id: SessionId;
  /** The `path` of the file, as the changes have it. */
  path: string;
  /** What the changes were `seen` as. When they are others now, it is refused. */
  seen: string;
}

/** Ask whose login Servo reads GitHub with. */
export interface ReadGitHub {
}

/** Read the end of what a background job printed. */
export interface ReadJobLog {
  id: string;
  /** How many of the last lines, or 2,000, which is also the most. */
  lines?: number | null;
}

/**
 * Read the background jobs of the session. The ids of those that run are in its state, so a
 * surface asks again when these change.
 */
export interface ReadJobs {
}

/** What a session may not read. */
export interface ReadLimits {
  /** Paths that are closed with all that is below them. */
  paths?: string[];
  /** The `ask` and `deny` entries about reading files, as they are written. */
  rules?: ReadRule[];
}

/** Read what a view shows. */
export interface ReadMcpView {
  id: string;
}

/**
 * Read the models the session could ask, as
 * `SessionDriver::models` does.
 */
export interface ReadModels {
  /** Whether to ask every provider again. */
  refresh?: boolean;
}

/**
 * Read what a command printed, from the file that all of it was saved in, as
 * `SessionDriver::read_output` does.
 *
 * For a command of which a surface has only the beginning and the end. The answer goes up
 * to the end of a line where it can, so `OutputPart::next` says where to go on.
 */
export interface ReadOutput {
  /** The most bytes to read. There is a default and a most of 256 KiB. */
  limit?: number | null;
  /** Where to start, in bytes. */
  offset?: number;
  /**
   * The event that the command ended with:
   * `CommandOutput::saved`.
   */
  seq: number;
}

/** Read one pull request of a project, whatever its state. */
export interface ReadPull {
  number: number;
  /** Ask GitHub now, and do not take what it said within the last minute. */
  refresh?: boolean;
  root: string;
}

/** Read what is behind a row. */
export interface ReadRecords {
  inspect: string;
  /** Counted from zero. */
  row: number;
  sheet: Sheet;
}

/** Ask what reflection made of the finished sessions. */
export interface ReadReflection {
  /** Folders in the projects to look in. One that is not trusted is passed over. */
  cwds?: string[];
}

/** One entry about reading files. */
export interface ReadRule {
  pattern: string;
  verdict: PermissionVerdict;
}

/**
 * Read the conversation of a session from its log, as [blocks](crate::view). Nothing is started
 * or run for it, so the folder of the session needs no trust.
 */
export interface ReadSession {
  after?: BlockId | null;
  /** The `seq` of an event will do here as well. */
  around?: BlockId | null;
  before?: BlockId | null;
  id: SessionId;
  /** About how many, or `VIEW_LIMIT`. */
  limit?: number | null;
}

/**
 * Read a file that was sent with a message of a session, without opening it, a part of at most
 * 2 MiB at a time.
 */
export interface ReadSessionBlob {
  blob: BlobRef;
  id: SessionId;
  /** Where to start, in bytes. */
  offset?: number;
}

/**
 * Read what commands of a session changed, without opening it, as
 * `ReadCommandChanges` does in one that is open.
 */
export interface ReadSessionChanges {
  /** The ids of their calls. */
  calls: string[];
  id: SessionId;
}

/** Read how one file differs, as it was when `ReadSessionChanges` was answered. */
export interface ReadSessionFile {
  /**
   * How many unchanged lines to have before and after each change, 3 when absent. A
   * number larger than any file gives all of its lines.
   */
  around?: number | null;
  /** One of the files of the command. */
  file: ChangedFile;
  id: SessionId;
}

/** Read one of the `DefinedSkills`, to change it. */
export interface ReadSkill {
  /** As it was listed with. */
  cwd?: string | null;
  path: string;
}

/** Read what the session and everything below it spent. */
export interface ReadSpending {
}

/** Read the sums of what the session and everything below it spent. */
export interface ReadSpendingTotals {
}

/** What the stored sessions take on the disk. */
export interface ReadStorage {
}

/** Read one suggestion whole, with what it would change now. */
export interface ReadSuggestion {
  /** The `Suggested::cwd`. */
  cwd: string;
  id: string;
}

/**
 * Read what is not committed in the checkout around `folder`, where no session has to be.
 *
 * It is refused with `untrusted` in a project that is not trusted, and with `invalid` outside
 * of a repository.
 */
export interface ReadUncommitted {
  folder: string;
}

/**
 * Read a stretch of one of these files as it was before or after the change, at most 2 MiB
 * at a time. One of more than 32 MiB is refused.
 */
export interface ReadUncommittedContent {
  /** One of the files that `ReadUncommitted` answered with. */
  file: ChangedFile;
  folder: string;
  /** Where to start, in bytes. */
  offset?: number;
  side: ChangeSide;
}

/** Read how one file differs, as it was when `ReadUncommitted` was answered. */
export interface ReadUncommittedFile {
  /**
   * How many unchanged lines to have before and after each change, 3 when absent. A
   * number larger than any file gives all of its lines.
   */
  around?: number | null;
  /** One of the files that `ReadUncommitted` answered with. */
  file: ChangedFile;
  folder: string;
}

/**
 * Add up what the stored sessions used, by day and model. It reads every log, which can
 * take seconds.
 */
export interface ReadUsage {
  /** Only the sessions of the project that this folder is in. */
  cwd?: string | null;
}

/** Ask whether a recording could start. */
export interface ReadVoice {
}

/** Read what is on the page of a widget. */
export interface ReadWidgetPage {
  /** The name of the widget. */
  widget: string;
}

/** Read one workflow whole. */
export interface ReadWorkflow {
  /** The `OwnWorkflow::cwd`. */
  cwd?: string | null;
  name: string;
}

/**
 * Read the newest run of a workflow in the session. Nothing says when it changes, so a
 * surface that shows it asks again while it goes on.
 */
export interface ReadWorkflowRun {
}

/** Read one step of the newest run in full. */
export interface ReadWorkflowStep {
  /** The `RunStep::id`. */
  step: string;
}

/** What opening a session did with a process group a dead process left behind. */
export type ReapOutcome =
  /** The group was proven to be the one the record named, and was killed. */
  | "stopped"
  /**
   * The recorded group could not be confirmed stopped, so it may still be
   * running. Nothing was signalled, and the record is kept for a later
   * attempt. This does not establish that a process is running.
   */
  | "unverified"
  | NewerWord;

/** One thought, as one block of an assistant message. */
export interface ReasoningBlock {
  /**
   * Provider metadata for this thought, such as a signature or an
   * encrypted reasoning item.
   */
  opaque?: ProviderOpaque | null;
  text: string;
}

/** The shape in which a request echoes a model's earlier reasoning back to it. */
export type ReasoningEcho =
  /**
   * Neither config nor the catalog names a shape, so only what arrived as
   * `reasoning_content` goes back, under that name, which is what the encoder
   * has always sent. A thought marked with another
   * `ReasoningField` is not echoed: an endpoint that was never sent it may
   * reject a request that carries it.
   */
  | "undeclared"
  /**
   * A plain `reasoning_content` string on the assistant message, whichever
   * field the thought arrived in.
   */
  | "reasoning_content"
  /** A plain `reasoning` string. */
  | "reasoning"
  /** The verbatim `reasoning_details` entries. */
  | "reasoning_details"
  /** Nothing: the endpoint ignores or rejects an echo. */
  | "none"
  | NewerWord;

/**
 * How hard a model should think before answering, when its endpoint offers a
 * control for it.
 *
 * Levels are provider-defined tokens (`low`, `high`, ...): the config decides
 * which ones a model supports and whether one is its default, so a new level
 * never requires a harness change. The value is a single token so it can be
 * written in config, on the command line, and on the wire without quoting.
 */
export type ReasoningEffort = string;

/**
 * Where a reply's reasoning text arrived, recorded only when that was not a
 * `reasoning_content` field. A log written before this existed holds only
 * `reasoning_content` text, so absent means exactly that.
 */
export type ReasoningField =
  /** The `reasoning` field of Chat Completions. */
  | "reasoning"
  /**
   * The form an API other than Chat Completions has for its model's thinking.
   * It has no place in a request to an endpoint that names no shape for it.
   */
  | "native"
  | NewerWord;

/** The reasoning effort a session is asking for and what its model supports. */
export interface ReasoningInfo {
  /** The effort the next request carries, when one is in force. */
  effort?: string | null;
  /**
   * Who listed `supported`, in words such as `your config`. Absent when nothing
   * lists levels for the model, so that any is sent; with a source, an empty
   * `supported` is a model that has none.
   */
  source?: string | null;
  /** The levels the model offers, as its source lists them. */
  supported: string[];
}

export interface RecordsOpened {
  /** A row for each step of the session and of its agents. */
  browser: Browser;
  /** The handle that the other calls name it by. */
  inspect: string;
}

/** What reflection made of the sessions in some projects. */
export interface ReflectionReport {
  /** How many more follow once some are decided. */
  later?: number;
  /** What it changed in the memories by itself, the latest first. */
  memories?: LearnedMemory[];
  /** The sessions that it read, the latest first. */
  read?: SessionRead[];
  settings: ReflectionSettings;
  /** What today cost, over all projects, in millionths of a US dollar. */
  spent_micros: number;
  /** Those that wait first, and then those that the owner accepted, the latest first. */
  suggestions: Suggested[];
}

/** The settings of reflection that the owner sets on its page, all from their own config. */
export interface ReflectionSettings {
  /** Whether Servo reads finished sessions by itself. */
  auto: boolean;
  /** The most that it costs in a day, in millionths of a US dollar. */
  day_micros: number;
  every_minutes: number;
  idle_hours: number;
  /** Without one it is a small model of the provider that the session ran on. */
  model?: string | null;
}

/**
 * Let go of an uploaded file that no message will name. One the host no longer holds
 * changes nothing.
 */
export interface ReleaseAttachment {
  attachment_id: AttachmentId;
}

export interface ReleaseNote {
  /** Whether something that worked before does not any more. */
  breaking?: boolean;
  /** What it is called, as Markdown. One without a headline says its first words. */
  headline: string;
  /** The heading that it stands under, such as `Added`. */
  kind: string;
  /** What it says under the headline, as Markdown. */
  text?: string;
}

export interface ReleaseNotes {
  /** As `YYYY-MM-DD`. */
  date: string;
  entries: ReleaseNote[];
  version: string;
}

/** Load config and plugins again. */
export interface Reload {
}

/**
 * What an explicit session reload refreshed, as data.
 *
 * The live slash commands, prompt adornments, and statuses a reload rebuilt are
 * objects, so they are read from the session's
 * `SessionSurfaces` instead.
 */
export interface ReloadReport {
  /**
   * The `warnings` to show even where the rest are not: how commands are
   * confined changed, a setting is ignored, or the reasoning effort was
   * cleared.
   */
  attention?: Warning[];
  /** The enabled plugins after reload. */
  plugins: PluginRef[];
  /** The names of the rebuilt slash commands. */
  slash_commands: string[];
  /** The new rendered prompt blob reference. */
  system_prompt_blob: BlobRef;
  /** The new rendered prompt hash. */
  system_prompt_sha256: Sha256Hex;
  /**
   * What a person should be told about the reloaded session, one line each:
   * what startup would have warned about, and what the reload changed under
   * them. A warning never stops a reload.
   */
  warnings: Warning[];
}

/** Delete an automation, with its scripts and its log. Its sessions stay. */
export interface RemoveAutomation {
  name: string;
}

/** Take an MCP server out of a config, and forget its sign-in unless another file defines it. */
export interface RemoveMcpServer {
  cwd?: string | null;
  name: string;
  scope?: ConfigScope;
}

/** Remove an Agent Plugin and its settings. */
export interface RemovePackage {
  name: string;
  /** Whether what its programs have saved goes too. */
  saved?: boolean;
}

/**
 * Take a provider out of the owner's config, and its stored key with it. One that a model in
 * the config needs is refused.
 */
export interface RemoveProvider {
  name: string;
}

/** Delete everything that was downloaded for it. */
export interface RemoveVoice {
}

/** Delete a widget with everything that it saved. */
export interface RemoveWidget {
  name: string;
}

/** Give a session a name, also while it runs. */
export interface RenameSession {
  id: SessionId;
  name: string;
}

/** Do something about a step that failed. */
export interface RepairWorkflowStep {
  /** Go on without it, in place of having it run again. */
  skip?: boolean;
  /** The `RunStep::id`. */
  step: string;
}

/** The words of a `BlockKind::Reply`. */
export interface ReplyBlock {
  /**
   * How it ended when that was not the ordinary way: `interrupted`, or what the provider
   * says, such as `length`.
   */
  cut?: string | null;
  markdown: string;
}

/** One agent named by a message that carried its answer. */
export interface ReportedAgent {
  /** Its session. Absent for an agent that failed before it had one. */
  child_id?: SessionId | null;
  /** The agent's id in the session that started it. */
  id: string;
  /** The turn that ended. Absent when none ran. */
  turn?: TurnId | null;
  /**
   * The name of the workflow, when this is a run of one and not an agent. Then `id` is
   * the number of the run among the session's jobs.
   */
  workflow?: string | null;
}

/** Identifies one attempt to call the model. A retry gets a new `req_id`. */
export type ReqId = string;

/** What one request used that another session pays for. */
export interface RequestUsed {
  cache_ttl?: CacheTtl | null;
  /** Why the reply ended. Absent for one that was cut off, whose usage is an estimate. */
  finish?: FinishReason | null;
  latency_ms?: number;
  model: ModelRef;
  usage: Usage;
}

/** Have a check run again, by its `PullCheck::job`. */
export interface RerunCheck {
  job: number;
  root: string;
}

/** Go on with a run that is interrupted or that a limit holds up. */
export interface ResumeWorkflow {
}

/**
 * Go on with the newest turn, which failed, as a turn of its own and without a new message.
 * It asks the model that is chosen now, with what the log has. Refused as `busy` while a turn
 * runs, and as `not_available` when the newest turn did not fail.
 */
export interface RetryTurn {
}

/** How a reviewer answered one question about a line. */
export interface ReviewAnswer {
  /** Names the question, such as `harm.rewrites_history`. */
  id: string;
  /** How likely a yes is, from 0 to 1, when the model says. */
  probability?: number | null;
  yes: boolean;
}

/** One way to answer a `QuestionReview`. */
export interface ReviewChoice {
  /** What `ReviewReply::answer` calls it. */
  id: string;
  label: string;
  /** What can be said about it first, which `Tab` opens. */
  more?: ReviewMore | null;
  /** Whether it is no answer without notes. */
  needs_notes?: boolean;
  /**
   * What it does, while the owner is on it. `{x}` stands for what the `ReviewField` `x`
   * comes to.
   */
  says: string;
  /**
   * A line with a slash command that the surface runs once it gave this answer, for what
   * takes a surface, such as opening a session.
   */
  then?: string | null;
  /** Both of these once there are notes. The ones above when it says nothing. */
  with_notes?: ReviewWords | null;
}

/** How much a reviewer is shown. */
export type ReviewContext =
  /** The line, what the owner typed, and facts about the project. */
  | "minimal"
  /** The earlier commands of the session as well. */
  | "commands"
  /** The text of a script that the line runs as well. */
  | "scripts"
  | NewerWord;

/** One thing to fill in, or to choose from. */
export interface ReviewField {
  /** The values that there are, when it is not typed. */
  choices?: string[];
  /** What it says while it is empty. */
  hint?: string;
  /** What `ReviewReply::given` calls it. */
  id: string;
  label: string;
  /** How the answer's words name it, with `{}` for the value. The value alone without it. */
  said?: string | null;
  /** What it has when nothing is changed. */
  value: string;
}

/** What can be said about an answer before it is given. */
export interface ReviewMore {
  /** What is asked over its fields, when they don't say it. */
  asks?: string;
  fields: ReviewField[];
  /** What the key for it is called, such as `Model`. */
  label: string;
  /** What it is titled once it is open. */
  title: string;
}

/** Markdown, drawn as a reply is. An image or a link that names another tab leads there. */
export interface ReviewPartMarkdown {
  type: "markdown";
  /** Whether it is new or gone since the owner last answered. */
  change?: TaskChange | null;
  text: string;
}

/** Words of the owner or the model about the rest, under a title that stands out. */
export interface ReviewPartSaid {
  type: "said";
  text: string;
  title: string;
}

/** A label for what follows, with what stands out at its end. */
export interface ReviewPartLabel {
  type: "label";
  note?: string;
  text: string;
  warns?: string;
}

export interface ReviewPartTasks {
  type: "tasks";
  tasks: PlanItem[];
}

/** Text exactly as it is. */
export interface ReviewPartCode {
  type: "code";
  /** The language that it is in, such as `sql`. */
  language?: string | null;
  text: string;
}

export interface ReviewPartPicture {
  type: "picture";
  bytes: number;
  height: number;
  name: string;
  /** Where a surface on the same machine reads it. No command can change this file. */
  path: string;
  /** In pixels, and 0 when that is not known. */
  width: number;
}

/** A dim line across. */
export interface ReviewPartRule {
  type: "rule";
}

/** One that this build does not know. */
export interface ReviewPartUnknown {
  type: "unknown";
}

/** A part of what the owner reads. */
export type ReviewPart =
  | ReviewPartMarkdown
  | ReviewPartSaid
  | ReviewPartLabel
  | ReviewPartTasks
  | ReviewPartCode
  | ReviewPartPicture
  | ReviewPartRule
  | ReviewPartUnknown;

/** What became of a `QuestionReview`. */
export interface ReviewReply {
  /** The `ReviewChoice::id`. `None` when the owner closed it to answer later. */
  answer?: string | null;
  /** The `ReviewField`s of the answer that they changed, each with its value. */
  given?: ([string, string])[];
  /** What they wrote, which is kept for the next time when there is no answer. */
  notes?: string;
}

/** What came of a review. */
export type ReviewResult =
  /** The line may run. */
  | "allow"
  /** The line is held back. */
  | "flag"
  /** There was no answer to act on. */
  | "failed"
  | NewerWord;

/** What a review, or all of them together, came to. */
export type ReviewState =
  | "approved"
  | "changes_requested"
  /** Only of one review. */
  | "commented"
  /** Only of one review, which no longer counts. */
  | "dismissed"
  /** Only of all of them: one is needed. */
  | "required"
  /** One that this build does not know. */
  | "other"
  | NewerWord;

/** Say that a session, which was opened for that, is there to talk a suggestion over. */
export interface ReviewSuggestion {
  /** The `Suggested::cwd`. */
  cwd: string;
  id: string;
  session: SessionId;
}

/** One part of a `QuestionReview`, which keeps its place while another is shown. */
export interface ReviewTab {
  /** Its name. For a file it is the name that links in other tabs have. */
  name: string;
  /** What is said beside the name, dimmed, such as how many tasks there are. */
  note?: string;
  parts: ReviewPart[];
  /** The end of that which deserves a second look. */
  warns?: string;
}

/** The words of a `ReviewChoice`. */
export interface ReviewWords {
  label: string;
  says: string;
}

/** One review that was made. */
export interface ReviewedLine {
  answers?: ReviewAnswer[];
  /** When it was made, in milliseconds since 1970. Absent when that is not known. */
  at_unix_ms?: number | null;
  line: string;
  /** Why it was flagged, or what went wrong. */
  reason?: string | null;
  result: ReviewResult;
  /**
   * The glob an entry for its command would have. Absent for a line of several
   * commands, and for one that no glob names.
   */
  suggested?: string | null;
}

/** A model that could review commands, and who is sent them when it does. */
export interface ReviewerChoice {
  /** It is made for decisions: it answers with probabilities and writes no reasons. */
  decides?: boolean;
  /** It is the one that reviews while the config names no reviewer. */
  fallback?: boolean;
  /**
   * The probability from which a decision model's answer counts as a yes, written as a
   * number.
   */
  flag_above?: string | null;
  /** As `provider/model`. */
  model: string;
  /** Those of them who are sent none today. */
  new_to?: string[];
  price?: OfferedPrice | null;
  /** What its provider calls itself. */
  provider: string;
  /**
   * Who is sent the commands, in the order they go through. Nobody when it runs on this
   * machine.
   */
  receives?: string[];
  /** The provider to add before it can be asked. */
  setup?: ProviderChoice | null;
  /** What to call it. */
  title: string;
}

/** The models that could review commands. */
export interface ReviewerChoices {
  choices: ReviewerChoice[];
  /** The same as `ProviderChoices::keeps_keys`. */
  keeps_keys: boolean;
  /** Whether a sandbox confines commands here, without which edits are reviewed too. */
  sandboxed: boolean;
}

/** The model that reviews commands, and what it goes by. */
export interface ReviewerReport {
  allow?: PolicyEntry[];
  /** The setting that chose it, such as `model.permissions`. */
  chosen_by: string;
  context: ReviewContext;
  flag?: PolicyEntry[];
  /**
   * The probability from which a decision model's answer counts as a yes, written
   * as a number. Absent for an ordinary model.
   */
  flag_above?: string | null;
  /** The config sets that number. Otherwise it is an estimate that nobody measured. */
  flag_above_set?: boolean;
  /** As `provider/model`. */
  model: string;
  /** Why it cannot be used. */
  problem?: string | null;
  /** The last reviews, newest last. */
  reviews?: ReviewedLine[];
}

/**
 * A job a colour does on the surface.
 *
 * The list is closed on purpose. A new hue means a new job, and a new job means
 * a decision, not a call site that wanted one more shade of grey.
 */
export type Role =
  /** What the model said, and what you typed. */
  | "prose"
  /** Metadata: a state word, the command under a `$`, a verb in a hint. */
  | "dim"
  /** Metadata fainter than `Role::Dim`: a separator, a count. */
  | "faint"
  /** The accent: `$`, the spinner, inline code. */
  | "accent"
  /** Your own words: the `◆` in front of a turn. */
  | "user"
  /** Work that is waiting: the queued `◆` and the heading over it. */
  | "queued"
  /** The act: the `→` that steers. */
  | "steer"
  /** A failure: the `!` of a problem that stopped what was asked. */
  | "alert"
  /** A warning: a stopped tool, a retry, a `!` the surface carried on past. */
  | "warn"
  /** A heading in a reply. */
  | "heading"
  /** A key in a binding or a shortcut: the keys, without the `+` between them. */
  | "key"
  /** Text held as a paste rather than typed in. */
  | "paste"
  /**
   * What somebody else does or decides: the name of an agent and the mark of its work,
   * the reviewer, and on a page what another level sets.
   */
  | "agent"
  /** Claude Code, as an agent of Servo. */
  | "claude_code"
  /** Codex, as an agent of Servo. */
  | "codex"
  /** Everything that is a workflow: its name, and the mark of each line about it. */
  | "workflow"
  /** Another session of the owner's: the `&` in front of its name. */
  | "session"
  /** What is open on GitHub: the number of an issue or a pull request. */
  | "github_open"
  /** What is merged on GitHub, or closed because it is done. */
  | "github_merged"
  /** A pull request that was closed on GitHub and not merged. */
  | "github_closed"
  /** The field in shell mode, and the control that runs a `!` command. */
  | "shell"
  /** The band behind a turn. A fill, with no ink of its own. */
  | "band"
  /** The row the completion list has under its cursor. A fill. */
  | "selected"
  /**
   * The page the whole surface is drawn on. A fill, and the only role a theme
   * may leave without a tone: then the terminal's own background shows.
   */
  | "page"
  | NewerWord;

/** What a router did with a reply. */
export interface Routed {
  /** The ids of the models it used, each once, in the order they were first used. */
  models: string[];
  /** What a person calls the router, such as `Fusion`. */
  router: string;
}

/** The `error` half of a `Response`. */
export interface RpcError {
  /** One of `Refusal::code`. */
  code: number;
  /** What a session said went wrong, when the failure is a session's own. */
  data?: ErrorEnvelope | null;
  /** One line for the shim's stderr. */
  message: string;
}

/** Start a run of an automation now. */
export interface RunAutomation {
  name: string;
  /**
   * Whether the owner was told that a limit of the day is reached, and goes past it. The
   * limits of the run hold all the same.
   */
  past_limits?: boolean;
}

/** Run one `browser` command in the browser of this client. */
export interface RunBrowser {
  /** The arguments after `browser`. */
  args: string[];
  /** The folder the command was run in. */
  cwd: string;
  /** What the client names it by when it [asks](AskForBrowser) something for it. */
  run: number;
}

/** Run one command in the program of this client. Its arguments fit the schema. */
export interface RunCommand {
  arguments: { [key: string]: JsonValue };
  /** What a `CancelCommand` names it by. */
  call: number;
  command: string;
  subcommand?: string | null;
}

/** Check the install, the config, the credentials, and what else Servo needs. */
export interface RunDoctor {
  /** The folder to check it for. Left out, the home folder. */
  cwd?: string | null;
}

/** Ask the program of this client, where its agent has a hook. */
export interface RunHook {
  at: HookAt;
  /** What a `CancelCommand` names it by. Commands and hooks are counted together. */
  call: number;
  /** Whether it is about an agent that the session started, and not about the session. */
  subagent?: boolean;
}

/** The run of a workflow that an agent was started for. */
export interface RunOfWorkflow {
  /** What the workflow is started by. */
  name: string;
  /** Which run of the session it is, counted from 1. */
  number: number;
}

/** Run a command for the person, outside any turn. */
export interface RunShell {
  command: string;
}

/**
 * Run a slash command for the person at this client. Its answer comes when the
 * command has ended; what it shows comes before that, as `ui.*`.
 */
export interface RunSlash {
  args?: string;
  /** The name or an alias, without the slash. */
  name: string;
}

/** Whether a running session is at work. */
export type RunState =
  | "working"
  | "idle"
  /** Something waits for the owner's answer. */
  | "needs_you"
  | NewerWord;

/**
 * A step of a run as it stands. One that runs for several entries has a row that counts them,
 * with one for each of them below it.
 */
export interface RunStep {
  /** The number of its agent, as the session has it. */
  agent?: string | null;
  depth: number;
  ended_at_ms?: number | null;
  /** Of a row that counts its entries. */
  entries?: WorkflowEntries | null;
  /**
   * Names it for `ReadWorkflowStep` and `RepairWorkflowStep`. Absent while it has not
   * started, and for one that counts entries.
   */
  id?: string | null;
  /** The entry that it works on, in a few words. */
  input?: string | null;
  kind: WorkflowStepKind;
  /** How many entries this one row stands for, when there are too many for one each. */
  many?: number | null;
  name: string;
  /** Whether it failed and waits for a `RepairWorkflowStep`. */
  needs_repair?: boolean;
  /** What it gave or why it failed, in a few words. */
  says?: string | null;
  started_at_ms?: number | null;
  state: WorkflowStepState;
}

/** Which ends of a run the owner is told of. */
export type RunTells =
  | "never"
  /** Each of them. */
  | "always"
  /** The ones that did not go well. */
  | "problems"
  | NewerWord;

/**
 * What a run holds its session to until it ends. After that the session has what its
 * config says again.
 */
export interface RunTerms {
  /**
   * How requests to go past the sandbox are answered, when whoever started the run
   * said so.
   */
  approve?: ApprovalPolicy | null;
  /** How long a question waits before it is refused, also while somebody is there. */
  ask_timeout_ms?: number | null;
  /** The automation whose run it is, when one started it. */
  automation?: AutomationRun | null;
  /** What started the run, in the words of whoever did. */
  from?: string | null;
  /** What the session and everything below it may spend. */
  limits?: SpendLimits;
  /**
   * How long the run may work, without the time in which a question of it
   * waits for the owner. After a crash it starts over with the session.
   */
  max_active_ms?: number | null;
  /** How long the run may take, counted from when it began. */
  max_time_ms?: number | null;
  /**
   * Whether its commands get no network, whatever the config allows. A sandbox has to be
   * there to hold them to it.
   */
  offline?: boolean;
  /** What becomes of a question. Absent when whoever started the run did not say. */
  on_ask?: OnAsk | null;
  /** The JSON Schema the answer has to fit. */
  output_schema?: { [key: string]: JsonValue } | null;
  /**
   * The mode of the run, in a session that has one of its own: the stricter of the two
   * holds. What the owner allowed in the session before the run does not count in it, and
   * neither does what they said there.
   */
  permissions?: PermissionMode | null;
  /** Which ends the owner is told of. Absent for what their config says. */
  tells?: RunTells | null;
}

/** The work a host has under way. */
export interface Running {
  /** How many agents work or wait for a slot. */
  agents?: number;
  /** How many background jobs are running. */
  jobs: number;
  /** How many messages wait to be read. */
  queued: number;
  /** How many slash commands are running, for whichever client. */
  slash?: number;
  /** Whether a turn or a person's command is running. */
  turn: boolean;
}

/** A session that runs. */
export interface RunningRow {
  /** Whether it is a chat, which belongs to no project. */
  chat?: boolean;
  /** The folder it works in. */
  cwd: string;
  /** As `SessionRow::ended`, for one that rests and that no surface shows. */
  ended?: LastEvent | null;
  id: SessionId;
  /** As `SessionRow::root`. */
  root?: string | null;
  running: Now;
  title?: string | null;
  /** As `SessionRow::worked`. */
  worked?: string[];
}

/** The sessions that run. One that nobody has written in yet is not among them. */
export interface RunningSessions {
  sessions: RunningRow[];
}

/** The run that a session has going. */
export interface RunningWorkflow {
  /** Absent before the first step. */
  at?: WorkflowAt | null;
  name: string;
}

/** What a `BlockKind::Sandbox` asks about. */
export interface SandboxBlock {
  /** Absent while it waits, and when it was dropped with its turn. */
  answer?: ApprovalDecision | null;
  approval_id: ApprovalId;
  by?: ApprovalBy | null;
  call_id: CallId;
  detail: Escalation;
}

/** What one executor enforces, for status, the prompt, and diagnostics. */
export interface SandboxPosture {
  /** Whether the executor can start commands on this machine. */
  available: boolean;
  /** The loopback egress broker's address, when allowlist mode is active. */
  egress_broker?: string | null;
  /** Always zero. */
  escalation_grants?: number;
  /** The selected executor id. */
  executor: string;
  /** Hosted plugin commands run outside this executor's containment. */
  hosted_boundary_outside_containment?: boolean;
  /** Whether it can keep a session, or an agent, from writing to the project. */
  keeps_read_only?: boolean;
  /** The effective network policy. */
  network: NetworkPolicy;
  /** Read-denied paths, as shown to a person. */
  protected_paths?: string[];
  /** Whether commands are confined at all. */
  sandboxed: boolean;
  /** One line describing the confinement. */
  summary: string;
  /** The workspace root, when a session context is known. */
  workspace?: string | null;
  /** Writable directories, as shown to a person. */
  writable_paths?: string[];
}

/**
 * Write an MCP server into the owner's config, or into that of a project that they trust. It
 * runs outside the sandbox from the next session on, and one of a project is approved as it is.
 */
export interface SaveMcpServer {
  cwd?: string | null;
  /**
   * As an entry of `mcp.servers` in the config. A variable, a header, or the client secret of
   * a sign-in is also taken as `{"given": value}`, which goes to the keychain. What was
   * hidden in `McpServerInfo::definition` stays as it is when it is sent back.
   */
  definition: JsonValue;
  name: string;
  /** Whether one of this name in this scope is written over. Without it that is refused. */
  replace?: boolean;
  scope?: ConfigScope;
}

/** Keep the workflow of the newest run. */
export interface SaveWorkflow {
  /** For every project of the owner, and not only the one of the session. */
  global?: boolean;
}

/** A workflow is kept. */
export interface SavedWorkflow {
  /** Its folder. */
  folder: string;
}

/** Say something on a page that is `ShowPage::open`. */
export interface SayOnPage {
  page_id: number;
  text: string;
}

/**
 * Look for sessions by what was said in them. Another search ends this one, so an app can ask
 * at each key.
 */
export interface SearchSessions {
  /** How many sessions to find at most, which is 50 when it is left out. */
  limit?: number | null;
  /** Only the sessions of the project that this folder is in. */
  project?: string | null;
  /** Only what was said on this day of UTC or later, as `YYYY-MM-DD`. */
  since?: string | null;
  /**
   * The words that a message has to hold, all of them, in any order and in any case.
   * Quotes keep words together.
   */
  text: string;
}

/**
 * A secret on its way from the owner to the command that asked for it.
 *
 * It is written out only where it is sent, between a surface and the session. `Debug` does
 * not show it.
 */
export type SecretAnswer = string;

/** A key, which no debug output shows. */
export type SecretKey = string;

/** Remember that the owner has seen what the work in a session came to. */
export interface SeeSession {
  id: SessionId;
}

/** A version of an Agent Plugin that Servo fetched and that waits for the owner's yes. */
export interface SeenPackage {
  about: PackageAbout;
  /**
   * Names exactly this version, for an `ApprovePackage`. It is good once, and only for the
   * last few that were found.
   */
  seen: string;
}

/** A newer version that waits for the owner's yes, and what is different in it. */
export interface SeenPackageUpdate {
  about: PackageAbout;
  difference: PackageDifference;
  /** As `SeenPackage::seen`. */
  seen: string;
}

/** Send a message as a turn of its own. */
export interface SendInput {
  /**
   * Files uploaded with `Attach`. They go with the message, also when it is refused: one
   * that is sent again needs them uploaded again.
   */
  attachments?: AttachmentId[];
  /**
   * What is read right after it, as words that are not its sender's: see
   * `Input::beside`.
   */
  beside?: OutsideText[];
  /**
   * Lines of files that the person selected: see
   * `Input::excerpts`. An agent takes none.
   */
  excerpts?: Excerpt[];
  /**
   * Where in `text` the person typed the name of a file or a skill, in bytes: see
   * `Input::expand`. A client that has no person at it sends
   * none.
   */
  expand?: Range_of_uint[];
  /**
   * Where the text came from, when it is not the sender's own: see
   * `Input::from`.
   */
  from?: string | null;
  /**
   * Whether it goes ahead of the messages that already wait, as in
   * `Input::front`: a person who edits the one that is next
   * gets it back where it was. An agent reads its messages in the order they come,
   * and takes no notice of it.
   */
  front?: boolean;
  /**
   * Which bytes of what the person typed came from their keyboard: see
   * `Input::keyed`. A client that cannot tell sends none.
   */
  keyed?: Range_of_uint[];
  /**
   * A name of the client's own for this message: see
   * `Input::send_id`. A client that heard no answer sends the
   * same message again with the same name, and it is sent once.
   */
  send_id?: QueueId | null;
  /**
   * What the session is held to for a run that begins with this message: see
   * `Input::terms`. Refused as `busy` while anything is at work.
   */
  terms?: RunTerms | null;
  text: string;
  /**
   * The line as the person typed it, when `text` is not that: see
   * `Input::typed`.
   */
  typed?: string | null;
}

/** Send a message that was not sent when the session was last open. */
export interface SendUnsent {
  queue_id: QueueId;
}

/** The turn a message will be read in. */
export interface Sent {
  turn_id: TurnId;
}

/** The first and the last event that a block was made from. */
export interface Seqs {
  first: number;
  last: number;
}

/**
 * What the endpoint says served a reply, which can differ from what was asked
 * for: a gateway may route a request to another model, and a dated snapshot
 * answers to an alias.
 */
export interface ServedBy {
  model?: string | null;
  /**
   * The models that a router chose for the reply, when a router is what was asked. It is
   * apart from `model` because none of them is a surprise.
   */
  routed?: Routed | null;
  service_tier?: string | null;
  system_fingerprint?: string | null;
}

/** A local port that a running job of the session may listen on. */
export interface ServedPort {
  job: string;
  /** The process that the job began with. What listens on the port belongs to it. */
  pid: number;
  port: number;
}

/** What came of one `GivenServer`. */
export interface ServerOutcome {
  /** The command it is, or nothing for one that is left out. */
  command?: string | null;
  /** Its program or the address of its host, or why it is left out. */
  detail: string;
  /** What the client calls it. */
  name: string;
}

/** What came of `GiveServers`. */
export interface ServersGiven {
  /**
   * What came of each, in the order they were given. The project's own servers that wait for
   * an approval come after them.
   */
  servers: ServerOutcome[];
  /** Whether the turn that runs has to end first. Nothing is known of them until then. */
  waits: boolean;
}

/** A command that Servo itself has, which a command of the model ran. */
export interface ServoCommand {
  /** Its first word, such as `start`, or the tool of the MCP server. */
  action?: string | null;
  /** Its name, such as `job`. That of an MCP server starts with `mcp-`. */
  name: string;
}

/** What came of `AskSession`. */
export interface SessionAnswer {
  end: AnswerEnd;
  /** The answer, or with `AnswerEnd::Failed` what went wrong. */
  text: string;
  /** What the copy used, one for each request that went out. */
  used?: RequestUsed[];
}

/** What a card about a session says beyond its row. What is not known is left out. */
export interface SessionCard {
  /** How its files differ from when it began. Only a session that runs knows that. */
  changes?: CardChanges | null;
  /** How full its context is, in percent. */
  context?: number | null;
  /** What the session and its agents cost, in trillionths of a US dollar. */
  cost?: number | null;
  /** Left out for the model's own default. */
  effort?: ReasoningEffort | null;
  /** How many of its background jobs run. */
  jobs: number;
  /** As `provider/model`. */
  model: string;
  text?: CardText | null;
}

/** How a session stands that another one waits for. */
export type SessionEnd =
  /** It has nothing left to do. */
  | "finished"
  /** Somebody or something stopped its last turn, or its process ended. */
  | "stopped"
  /** Its last turn or its process ended with an error. */
  | "failed"
  /** It is not done. Also what this build does not know. */
  | "working"
  | NewerWord;

/** An open session is over, or its host is gone. Its handle is good for nothing after. */
export interface SessionEnded {
  handle: string;
  how: Ending;
  /** What went wrong, when something did and is known. */
  problem?: Warning | null;
}

export interface SessionExported {
  bytes: number;
  path: string;
}

/** Identifies a session; also its directory name. */
export type SessionId = string;

/**
 * The limits of a session, as another one is held to them until its owner writes there.
 *
 * Nothing in them loosens anything: they have no `allow` entries, no answers, and nothing that
 * the owner said.
 */
export interface SessionLimits {
  /** The checkout that relative file entries are read against. */
  checkout: string;
  /** Paths that the sandbox closes with all that is below them. */
  closed?: string[];
  /** The entries that ask, flag, or refuse. */
  entries?: PermissionEntry[];
  mode: PermissionMode;
  /** What its commands reach of the network. Absent where nothing holds them to it. */
  network?: NetworkPolicy | null;
  /** Whether its commands have no network at all for now. */
  offline?: boolean;
  /** Whether the commands that only read run without a question. */
  read_only_commands?: boolean;
  /** Whether a sandbox confines its commands. */
  sandboxed?: boolean;
}

/** One page of the stored sessions. */
export interface SessionList {
  /** Whether others come after these. */
  more: boolean;
  sessions: SessionRow[];
  /** What there is to say of sessions that could not be read. */
  warnings?: Warning[];
}

/** Whether a session was not already as it was to be. */
export interface SessionMarked {
  /** Left out by a Servo that did not say it yet, whose word is that it was done. */
  changed?: boolean;
}

/**
 * An open session goes on in another folder: a new one that got a worktree for its first
 * message, as another session, or a chat that was made a project or one that was moved to a
 * worktree, under the same `id`. The handle is now that one's, and the app joins it anew.
 */
export interface SessionMoved {
  /** Nothing for a folder whose name is not UTF-8. */
  cwd?: string | null;
  handle: string;
  id: SessionId;
}

/** A session that reflection read, the last time that it did. */
export interface SessionRead {
  /** When, in seconds since 1970. */
  at: number;
  cost_micros?: number | null;
  cwd: string;
  memories: number;
  session: SessionId;
  suggestions: number;
}

export interface SessionRenamed {
  /** The name as it is kept. */
  title: string;
}

/**
 * The last reply of a session that another one waited for. It is a message to that one, so
 * it comes with what one holds the reader to, as in `TellSession`.
 */
export interface SessionReply {
  /** What the session is held to. */
  limits: SessionLimits;
  /** As `TellSession::message_limit`. */
  message_limit: number;
  /** When the owner last wrote there, as its log says it. */
  owner_wrote?: string | null;
  text: string;
}

/** A stored session. */
export interface SessionRow {
  /** The encoder serving `provider`. */
  api: string;
  archived?: boolean;
  /** The branch that its folder is on now. */
  branch?: string | null;
  /** Whether it is a chat, which belongs to no project. One that was moved is none. */
  chat?: boolean;
  /** RFC 3339 UTC with millisecond precision, like every timestamp servo writes. */
  created_at: string;
  /**
   * The directory the session was started in; `session resume` with no id
   * picks the newest session a person started with this cwd.
   */
  cwd: string;
  /**
   * How many spawns separate a session a plugin started from one a person did:
   * `0` for a session someone started, `1` for its children, and so on. This is
   * what a spawn's `max_depth` is checked against, so a resumed child cannot
   * start deeper than the process it runs in would allow. Absent in a meta
   * written before child sessions existed, and read as `0`.
   */
  depth?: number;
  /** What its work came to while nobody looked, until the owner has seen it. */
  ended?: LastEvent | null;
  /** Set for a session copied from another one at a finished turn. */
  forked_from?: ForkedFrom | null;
  /** The session whose `/handoff` wrote the first message of this one. */
  handed_off_from?: SessionId | null;
  id: SessionId;
  /** Whether the owner keeps its files from every cleanup. */
  kept?: boolean;
  model: string;
  /** Set for a session a plugin spawned under another one. */
  parent_id?: SessionId | null;
  /** Whether lists show it first. */
  pinned?: boolean;
  provider: string;
  /** The project it is part of: the main checkout of its repository, or its folder. */
  root?: string | null;
  /** What it does, when it runs. */
  running?: Now | null;
  servo_version: string;
  /**
   * Where it was started. Absent for a session from before this was recorded, and for an
   * agent's.
   */
  source?: SessionSource | null;
  status: SessionStatus;
  /**
   * The first line of the first user message, shortened for a listing. Absent
   * until the session has been given something to do.
   */
  title?: string | null;
  updated_at: string;
  /**
   * The branches that hold its work, the last one last: that of the pull request it was
   * started from, and those that it or an agent of it committed to, pushed, or opened a
   * pull request for. Their pull requests are the session's.
   */
  worked?: string[];
}

/** Where a session was started. */
export type SessionSource =
  | "terminal"
  | "automation"
  /** An app, over `servo rpc`. */
  | "app"
  /** `servo run`. */
  | "run"
  /** One that this version does not know. */
  | "unknown"
  | NewerWord;

/** Which session this is, and where it works. */
export interface SessionState {
  /** The branch checked out in `cwd`. */
  branch?: string | null;
  cwd?: string | null;
  id: SessionId;
  /**
   * The paths that a file a person attaches may not be read from. Nothing when the host
   * cannot say, and then only files inside `cwd` may be.
   */
  read_denied?: string[] | null;
  title?: string | null;
}

/**
 * Where a session stands, as far as its last turn says.
 *
 * This is a convenience for a listing, not a lock: a process that dies mid-turn
 * leaves `active` behind, and opening the session is what corrects it.
 */
export type SessionStatus =
  /** A turn is in flight. */
  | "active"
  /** The last turn finished. */
  | "idle"
  /** The last turn was interrupted. */
  | "interrupted"
  /** The last turn ended in a model or store failure. */
  | "error"
  | NewerWord;

/** What came of `WaitForSession`. */
export interface SessionWaited {
  how: SessionEnd;
  /** Why its last reply is left out, when it is. */
  left_out?: string | null;
  /** Its last reply, unless it has none or is not done. */
  reply?: SessionReply | null;
}

/** What changed among the sessions that run, after `WatchSessions`. */
export interface SessionsChanged {
  /** Each that is new or does something else, as it is now. */
  changed: RunningRow[];
  /** Those that run no longer. */
  removed: SessionId[];
}

/** The model the next turns ask, as `provider/model`. */
export interface SetModel {
  model: string;
}

/** The effort the next turns ask for; `None` is the model's own default. */
export interface SetEffort {
  effort: string | null;
}

/** What a listing calls the session. */
export interface SetName {
  name: string;
}

/** What happens to the commands no entry decides, from the next one on. */
export interface SetMode {
  mode: PermissionMode;
}

/** Change one thing about the session. */
export type Set =
  | SetModel
  | SetEffort
  | SetName
  | SetMode;

/** Change what auto-merge does for a pull request that it is on for. */
export interface SetAutoMerge {
  number: number;
  settings: AutoMergeSettings;
}

/**
 * Set what this session and its agents may cost in all, in place of
 * `budgeting.limits.cost`. The log keeps it for a resume, and `ReadSpendingTotals` says
 * what it is.
 */
export interface SetBudget {
  /** US dollars, above zero. Absent or `null` for no limit. */
  cost?: number | null;
}

/** The owner gives a canvas another icon. */
export interface SetCanvasIcon {
  /** Without one it has the icon again that the model or its plugin gave it. */
  icon?: string | null;
  name: string;
}

/** Have new sessions start on a model, in the owner's config. */
export interface SetDefaultModel {
  /** The effort it is asked for. Without one that is left to the model. */
  effort?: string | null;
  /** As `provider/model`. */
  model: string;
}

/**
 * Give a configured provider another key, once the provider has taken it. Nothing is written
 * when it refuses the key or does not answer.
 */
export interface SetProviderKey {
  key: SetupKey;
  /** What the config calls the provider. */
  name: string;
}

/**
 * Set one key of the owner's config, or of a trusted project's. Nothing is written when
 * the result would not be read.
 */
export interface SetSetting {
  /** A folder of the project, for `ConfigScope::Project`. */
  cwd?: string | null;
  /** As `ConfigSetting::key` has it, or one below that. */
  key: string;
  scope?: ConfigScope;
  value: JsonValue;
}

/**
 * Lead the person through setting a provider up, for a slash command that offers its models
 * next.
 */
export interface SetUpProvider {
}

/** Change a widget that was on once. What is left out stays as it is. */
export interface SetWidget {
  name: string;
  on?: boolean | null;
  place?: WidgetPlace | null;
}

/** Change what a project is called and how it is shown. What is left out stays as it is. */
export interface SetWorkspace {
  /** As for `icon`. */
  color?: string | null;
  /**
   * Whether it and its sessions are left out of the lists, which ends when a session is
   * started there.
   */
  hidden?: boolean | null;
  /** At most 40 letters, digits, `.`, and `-`. An empty one goes back to the default. */
  icon?: string | null;
  /** At most 80 characters. An empty one goes back to the name of the folder. */
  name?: string | null;
  /** As `Workspace::root` has it. */
  root: string;
}

export interface Settings {
  settings: ConfigSetting[];
  /**
   * What stopped the config of the folder from being read. The owner's own is what is
   * listed then.
   */
  warnings?: Warning[];
}

/** Where the session goes on. */
export interface Settled {
  /** The session that took its place. Nothing when it stays. */
  moved?: Moved | null;
  /** What to tell the person: which worktree it got, or why it got none. */
  note?: string | null;
}

/** The environment variable that holds it. */
export interface SetupKeyEnv {
  env: string;
}

/** The key itself, which is stored in the keychain. */
export interface SetupKeyGiven {
  given: string;
}

/** Where the key of a provider that is being set up comes from. */
export type SetupKey =
  | "none"
  | SetupKeyEnv
  | SetupKeyGiven;

/**
 * Hex-encoded sha256. A stored hash must keep verifying, so this is only ever
 * derived from the bytes themselves.
 */
export type Sha256Hex = string;

/** One of the things there is to read of a row. */
export type Sheet =
  /** What it is, in words. */
  | "details"
  /** The records it was read from, as `PagePart::Record`s. */
  | "records"
  /** The request that went to the model for it. */
  | "request"
  /** The body of that request, exactly as it was sent. */
  | "request_body"
  /** What a reviewer was sent about it. */
  | "review"
  /** The same, exactly as it is kept. */
  | "review_body"
  /** What has the whole page once the row is opened, when that is more than its details. */
  | "whole"
  | NewerWord;

/** The command that started, which its `shell.*` events name. */
export interface ShellStarted {
  shell_id: CallId;
}

/** Show the conversation of an agent, and answer once the person has gone back. */
export interface ShowAgent {
  /** The agent's own session. */
  agent: SessionId;
}

/** Show a page, and answer once the person has closed it. */
export interface ShowPage {
  content: ShownContent;
  /** Whether the command goes on while the page is up, and takes an `ActOnPage`. */
  open?: boolean;
  /** What `ReadDetail` names it by while it is open. */
  page_id: number;
  title: string;
}

/** How a session is shown in an app. */
export type Shown =
  /** Its owner is there. */
  | "surface"
  /** Nobody is said to be there, as for an answer from a notification. */
  | "preview"
  | NewerWord;

export interface ShownContentText {
  type: "text";
  text: string;
}

export interface ShownContentParts {
  type: "parts";
  parts: PagePart[];
}

export interface ShownContentTable {
  type: "table";
  columns: string[];
  rows: ShownRow[];
}

export interface ShownContentBrowser {
  type: "browser";
  browser: Browser;
}

export interface ShownContentDiagram {
  type: "diagram";
  diagram: Diagram;
}

export interface ShownContentReview {
  type: "review";
  review: QuestionReview;
}

/** What a page holds, as `PageContent` does. */
export type ShownContent =
  | ShownContentText
  | ShownContentParts
  | ShownContentTable
  | ShownContentBrowser
  | ShownContentDiagram
  | ShownContentReview;

/** One row of a table page. */
export interface ShownRow {
  cells: string[];
  /** Whether `ReadDetail` has something for it. */
  has_detail?: boolean;
}

/** What a widget shows now. */
export interface ShownWidget {
  /** What it shows beside the model. Empty for one that shows nothing there. */
  entry?: WidgetPiece[];
  /** The rows of its line. Empty for a widget that shows none now. */
  line?: WidgetPiece[][];
  /** Its name, which stands at the right end of its line. */
  name: string;
  /** Its page, when it has one. */
  page?: WidgetTab | null;
  /** Where its line stands. Lines in the same place stand in the order of the list. */
  place: WidgetPlace;
}

/** Begin to sign in. `GitHubSignedIn` says how it went. One that is under way ends without it. */
export interface SignInToGitHub {
}

/**
 * Begin to sign in to an MCP server. `McpSignedIn` says how it went. One for the same server
 * that is under way ends without it.
 */
export interface SignInToMcp {
  cwd?: string | null;
  name: string;
}

/** Forget Servo's sign-in on this computer. The owner withdraws it on GitHub. */
export interface SignOutOfGitHub {
}

/** Forget the sign-in to an MCP server on this computer. */
export interface SignOutOfMcp {
  cwd?: string | null;
  name: string;
}

/** The sites that the owner settled for the browser of an app. */
export interface SiteGrants {
  /** What the config allows and denies. */
  config?: SiteRule[];
  /** Allowed for this project, from `grants.json`. */
  project?: string[];
  /** Allowed for this session, in the order they were given. */
  session?: string[];
}

/** What the config says of a site. */
export interface SiteRule {
  is_allowed: boolean;
  /** Such as `example.com`, `*.example.com`, or `localhost:3000`. */
  site: string;
}

export interface SkillBlock {
  name: string;
}

/** Who can start a skill. */
export type SkillStarts =
  | "both"
  | "model"
  | "nobody"
  /** Only a person, with `/<name>`. */
  | "owner"
  | NewerWord;

export interface SkillText {
  /** Of the file as it was read, for `WriteSkill` and `DeleteSkill`. */
  hash: Sha256Hex;
  /** What the model reads, as Markdown. */
  instructions: string;
  skill: DefinedSkill;
}

export interface SkillWritten {
  /** Of the file as it is now. */
  hash: Sha256Hex;
  path: string;
}

/** A stored session that could not be read. */
export interface Skipped {
  id: SessionId;
  why: string;
}

/** The answer to `RunSlash`. */
export interface SlashEnded {
  /**
   * Whether it said that it did what was asked of it, which it says when nothing else
   * shows that it did.
   */
  done?: boolean;
  outcome: SlashOutcome;
}

/** How a slash command ended, when it did not fail. */
export type SlashOutcome =
  | "done"
  /** It was cancelled, and changed nothing. */
  | "cancelled"
  | NewerWord;

/** One slash command, with what a surface needs before it runs it. */
export interface SlashState {
  /**
   * What it does, for the line that says so while it runs. A host from before there was
   * one says nothing.
   */
  activity?: CommandActivity;
  /** The other spellings it answers to. */
  aliases?: string[];
  /** Whether `CancelSlash` stops it. */
  cancellable: boolean;
  /** What it does in full, for `/help <name>`. */
  details?: string;
  /** Whether the typed line is shown in the conversation. */
  echoed: boolean;
  /** The names of the inputs it takes as `name=value`. */
  inputs?: string[];
  /** What kind of command it is, when it is not an ordinary one. */
  kind?: string | null;
  /** The name, without the slash. */
  name: string;
  /**
   * Whether it opens a page or a list, changes to another session, or acts on the terminal
   * itself, so that a surface without these has no use for it.
   */
  opens?: boolean;
  /** What it adds to `/help` besides itself. */
  section?: HelpSection | null;
  /** The subcommands it takes, each documented like a command of its own. */
  subcommands?: CommandDoc[];
  /** One line, for the listing. */
  summary: string;
  /** What it is for, which is where `/help` lists it. */
  topic?: HelpTopic | null;
  /** The arguments it takes, without the name: `[session-id]`. */
  usage?: string;
}

/** How much one session, with everything below it, may spend. */
export interface SpendLimits {
  /** Millionths of a US dollar. */
  cost_micros?: number | null;
  /** Model requests. */
  requests?: number | null;
  /** Input and output tokens together. */
  tokens?: number | null;
}

/**
 * What requests cost, by what it went on.
 *
 * Every amount is in trillionths of a US dollar (`COST_UNITS_PER_USD`), which add up
 * exactly.
 *
 * `COST_UNITS_PER_USD`: crate::COST_UNITS_PER_USD
 */
export interface SpendingCost {
  /** The input that the provider read from its cache. */
  cache_reads: number;
  /** The input that the provider wrote into its cache. */
  cache_writes: number;
  /** What a provider that names its own charge took, without saying what it went on. */
  charged?: number;
  /** The input that no cache had part in. */
  input: number;
  output: number;
  /**
   * What the cached input would have cost at the plain input price, less what it did.
   * Below zero where writing to the cache cost more than reading it saved.
   */
  saved: number;
}

/** What one session used of one model, for one message and one purpose. */
export interface SpendingEntry {
  /** Absent when the model has no known price. A price of zero is a known one. */
  cost?: SpendingCost | null;
  /** What of all this is an estimate. */
  estimated?: Estimated;
  /**
   * The message of the person that the work was for, in the session the report is
   * about. For an agent it is the one that the agent was working for. Absent for a
   * request made before the first one.
   */
  message?: MsgId | null;
  /** As `provider/model`. */
  model: string;
  /**
   * What a request beside the conversation was for, such as `review` or `compaction`.
   * Absent for the conversation itself.
   */
  purpose?: string | null;
  /** How many were sent. The retries of one are not counted. */
  requests: number;
  /** The session that asked. */
  session: SessionId;
  /** What they used together. */
  usage: Usage;
}

/** One limit, and how much of it is used. */
export interface SpendingLimit {
  kind: SpendingLimitKind;
  limit: number;
  /** The session it is on. */
  session: SessionId;
  /**
   * In the unit of `kind`, as `limit` is. Absent when it is not known, as the cost is
   * with a model that has no known price.
   */
  used?: number | null;
}

/** What a limit counts. */
export type SpendingLimitKind =
  | "requests"
  /** Trillionths of a US dollar. */
  | "cost"
  /** Input and output tokens together. */
  | "tokens"
  /** The turns of the session alone. Every other kind counts what is below it too. */
  | "turns"
  | NewerWord;

/** A message of the person's that the session worked for. */
export interface SpendingMessage {
  id: MsgId;
  /** What they typed, or the beginning of it when it is long. */
  text: string;
}

/** What a session and everything below it spent so far. */
export interface SpendingReport {
  entries: SpendingEntry[];
  limits: SpendingLimit[];
  /** The messages that the entries name, in the order they were sent. */
  messages: SpendingMessage[];
  /**
   * The session the report is about, then each one below it after the one that started
   * it.
   */
  sessions: SpendingSession[];
  /** The models without a known price, as `provider/model`. */
  unpriced_models?: string[];
  /** The sessions whose logs could not be read, so what they used is not in here. */
  unreadable?: SessionId[];
}

/** A session that the report counts. */
export interface SpendingSession {
  /** The session that started it. Absent for the one the report is about. */
  above?: SessionId | null;
  id: SessionId;
  /**
   * What listings call it. Empty for one that a plugin started without a name, and for
   * the one the report is about.
   */
  label?: string;
  /** What it was first told to do. Empty for the one the report is about. */
  task?: string;
}

/**
 * The sums of a `SpendingReport`, which stay small in a long session. Amounts are in
 * trillionths of a US dollar.
 */
export interface SpendingTotals {
  /**
   * What the session and everything below it cost. Absent before the first request, with
   * a model that has no known price, and when a log could not be read.
   */
  cost?: number | null;
  /** The cost limit of the session itself. */
  cost_limit?: number | null;
  /**
   * What each message of the person's cost, with everything the agents did for it. One
   * whose cost is not known is left out, as all are when a log could not be read.
   */
  messages?: { [key: string]: number };
}

/** What the session and everything below it spent. */
export interface Spent {
  /** Absent when no plugin keeps count. */
  report?: SpendingReport | null;
}

/** The sums of what the session and everything below it spent. */
export interface SpentTotals {
  /** Absent when no plugin keeps count. */
  totals?: SpendingTotals | null;
}

/** A file the host holds for this client. */
export interface StagedFile {
  attachment_id: AttachmentId;
  /** How large it is. */
  bytes?: number;
  /** Its media type, read from its first bytes. */
  kind?: string;
  /** The name as the session keeps it. */
  name: string;
  /** The hash of its bytes, in lower-case hex. */
  sha256?: string;
}

/**
 * How a session stands: whether its work is over, and whether anything is left in it.
 *
 * The default claims nothing, so a session that cannot say is never taken for one that
 * is done.
 */
export interface Standing {
  /**
   * Finished, and also no job and no command of the owner's at work.
   *
   * The session does not see the slash commands that a surface or its host runs, so
   * whoever acts on this has to know about those.
   */
  empty?: boolean;
  /**
   * No turn runs, no message is queued, no agent works, no wake is armed, and
   * every agent's result has been read. A question that waits belongs to a turn or an
   * agent, so a session with one is not finished. A job on its own does not count.
   */
  finished?: boolean;
  /**
   * The session has recorded something the owner did: a message, a command, an agent
   * they started, a name, a reload, or a choice of model or permissions.
   */
  used?: boolean;
}

/** Turn auto-merge on. */
export interface StartAutoMerge {
  /** What the owner said yes to, each as `AutoMergeStarted::asks` had it. */
  agreed?: string[];
  /** Which pull request of the session. Without it the model opens one, in a turn of its own. */
  number?: number | null;
  /**
   * What it does. Without them it is the owner's defaults, which are the `auto_merge`
   * settings of the config.
   */
  settings?: AutoMergeSettings | null;
}

/**
 * Say that a session was started from a pull request, which is then its own. Only the app knows
 * that, and the session has to be stored.
 */
export interface StartFromPull {
  /** The branch of the pull request. */
  branch: string;
  id: SessionId;
}

/** A session that is to be made. */
export interface StartSession {
  /**
   * The branch or commit that a new worktree starts from, which is where the folder's
   * checkout is when nothing is said.
   */
  base?: string | null;
  /** Whether it is a chat, which belongs to no project and takes no `cwd` and no worktree. */
  chat?: boolean;
  /** The folder it works in. A chat has one of its own. */
  cwd?: string | null;
  effort?: ReasoningEffort | null;
  /** The session whose `session.handoff` wrote its first message. */
  handed_off_from?: SessionId | null;
  mode?: PermissionMode | null;
  model?: string | null;
  /** The one command that its model can run, as `ui.switch` said. */
  only_command?: string | null;
  /** What a plugin asked for it for, as `ui.switch` said. */
  purpose?: string | null;
  /** Whether it only reads, where the sandbox can hold it to that. */
  read_only?: boolean;
  worktree?: WorktreeChoice;
}

/** Listen, because a person asked for it with a click or a key. */
export interface StartVoice {
}

/**
 * What a surface shows around the conversation.
 *
 * The first one holds every group but `agents`, which follows as soon as they were
 * read. After that a group is sent whole when anything in it changed, and a group that
 * is absent has not changed.
 */
export interface State {
  activity?: ActivityState | null;
  agents?: AgentsState | null;
  /** The slash commands `RunSlash` can run. */
  commands?: SlashState[] | null;
  display?: Presentation | null;
  guard?: GuardState | null;
  /** The ids of the background jobs that are running. */
  jobs?: string[] | null;
  model?: ModelState | null;
  /** What decides the session's commands. Absent for a host that cannot say. */
  permissions?: PermissionReport | null;
  /** The local ports that those jobs may listen on. */
  ports?: ServedPort[] | null;
  prompt?: PromptState | null;
  session?: SessionState | null;
  /** How many clients are a person's screen, this one included if it is. */
  surfaces?: number | null;
  /** What the owner's widgets show, in the order in which they were turned on. */
  widgets?: ShownWidget[] | null;
}

/** Something that is still there once a session is deleted. */
export interface Stays {
  /** Where it is, when it is a folder. */
  place?: string | null;
  /** What it is and why it stays, such as "Its worktree, with uncommitted work". */
  what: string;
}

/**
 * Send a message into the turn that is running, or as a turn of its own when none
 * can read it.
 */
export interface SteerInput {
  /** As for `SendInput::attachments`. */
  attachments?: AttachmentId[];
  /**
   * What is read right after it, as words that are not its sender's: see
   * `Input::beside`.
   */
  beside?: OutsideText[];
  /**
   * Lines of files that the person selected: see
   * `Input::excerpts`. An agent takes none.
   */
  excerpts?: Excerpt[];
  /**
   * Where in `text` the person typed the name of a file or a skill, in bytes: see
   * `Input::expand`. A client that has no person at it sends
   * none.
   */
  expand?: Range_of_uint[];
  /**
   * Where the text came from, when it is not the sender's own: see
   * `Input::from`.
   */
  from?: string | null;
  /**
   * Whether it goes ahead of the messages that already wait, as in
   * `Input::front`: a person who edits the one that is next
   * gets it back where it was. An agent reads its messages in the order they come,
   * and takes no notice of it.
   */
  front?: boolean;
  /**
   * Which bytes of what the person typed came from their keyboard: see
   * `Input::keyed`. A client that cannot tell sends none.
   */
  keyed?: Range_of_uint[];
  /**
   * A name of the client's own for this message: see
   * `Input::send_id`. A client that heard no answer sends the
   * same message again with the same name, and it is sent once.
   */
  send_id?: QueueId | null;
  /**
   * What the session is held to for a run that begins with this message: see
   * `Input::terms`. Refused as `busy` while anything is at work.
   */
  terms?: RunTerms | null;
  text: string;
  /**
   * The line as the person typed it, when `text` is not that: see
   * `Input::typed`.
   */
  typed?: string | null;
}

/** Where a steered message went, and the turn that reads it. */
export interface Steered {
  delivery: DeliveryKind;
  turn_id: TurnId;
}

/** Turn auto-merge off. The turn that Servo started for it ends, and what was pushed stays. */
export interface StopAutoMerge {
  /** Which pull request. Without it that is all of them, and one that the model opens. */
  number?: number | null;
}

/**
 * Stop what this client asked for with `WriteHandoff`, which is then answered with an
 * error. One that is over is left as it is.
 */
export interface StopHandoff {
}

/** Stop a background job. It is answered once the job has ended. */
export interface StopJob {
  id: string;
}

/**
 * What a stop was for, which is what a host decides by: `servo run` maps it to an
 * exit code. An open string like `ErrorKind`, so a new kind does not break a
 * stored log or a host that has not heard of it.
 */
export type StopKind = string;

/** End a session that runs, whether or not this app has it open. */
export interface StopSession {
  id: SessionId;
}

/** Stop listening. The last words still settle before `VoiceEnded`. */
export interface StopVoice {
}

/** End the run, which stops everything that works for it. */
export interface StopWorkflow {
}

export interface StoppedBy {
  /** How a person can go on, in the plugin's own words. */
  hint?: string | null;
  /** What the stop was for, when whoever made it said. */
  kind?: StopKind | null;
  plugin: string;
  reason: string;
}

/** One row of a `StorageReport`. */
export interface StoragePart {
  /** The space it takes, or `None` when that could not be read. */
  bytes?: number | null;
  /** What it is called. */
  name: string;
  /** What there is to say about it, such as how many sessions have some. Often empty. */
  note: string;
}

/** What stored sessions take on disk. */
export interface StorageReport {
  /** The largest sessions, the largest first. */
  largest?: StoredSize[];
  /** The most they may take, when there is a limit. */
  limit?: number | null;
  /** The memory that the running parts of the host use now, which is not on the disk. */
  memory?: StoragePart[];
  /** What the next cleanup removes, or why it removes nothing, in a sentence. */
  next: string;
  /** What the host keeps that the limit does not count. */
  outside?: StoragePart[];
  /** What the total is made of, in the order to show it. */
  parts?: StoragePart[];
  /** The bytes all stored sessions take. */
  total: number;
}

/** Why something of a session stays. */
export interface StoredProblem {
  id: SessionId;
  /** What went wrong, or the work that it holds. */
  why: string;
}

/** A request read back from the log. */
export interface StoredRequest {
  /** The body, absent when it could not be verified. */
  body?: string | null;
  /** What to do about that. */
  hint?: string | null;
  /** Why it could not be verified. */
  reason?: string | null;
  /** The `seq` of its `model.request` event. */
  seq: number;
  /** Whether `body` is, byte for byte, what was sent. */
  verified: boolean;
}

/** Which stored session a command asks for. */
export interface StoredSession {
  /**
   * Its id, or a prefix long enough to name it alone, resolved where the
   * surface runs.
   */
  id: string;
}

/** What one session takes, with its agents. */
export interface StoredSize {
  /** All it takes. */
  bytes: number;
  /** The session. */
  id: SessionId;
  /** Whether the person keeps it. */
  kept: boolean;
  /** When it was last used, as RFC 3339. */
  last_used: string;
  /** The part of that which trimming it would remove, were it neither open nor kept. */
  removable: number;
  /** What it is called, when it has a title. */
  title?: string | null;
}

/** A committed or transient event, in the order the session wrote it. */
export interface StreamItemEvent {
  type: "event";
  /**
   * The event itself. Boxed because an event is mostly payload: a stream
   * carries hundreds of them and they are read one at a time.
   */
  event: Event;
  /**
   * When the session handed this to the stream, in microseconds since the
   * Unix epoch, or `None` for one read back out of the log.
   *
   * A surface measures arrival to render from this, so an event that
   * waited in a queue is timed with the wait in it. An event replayed from
   * the log never waited anywhere, and a surface that timed one as if it
   * had would report a number about the replay rather than the session.
   * The wall clock can step backwards, so a reader treats a wait that
   * comes out negative as zero.
   */
  queued_at_unix_us?: number | null;
}

/**
 * The reader fell behind and this many transient events were dropped.
 *
 * Only events that are not in the log can be dropped: a committed event a
 * subscriber missed is replayed from the log rather than skipped, so a
 * frontend that reconnects with `subscribe` and
 * a `since` loses nothing it could have recorded.
 */
export interface StreamItemLagged {
  type: "lagged";
  /** How many events never reached the reader. */
  dropped: number;
}

/** One item from a `SessionHandle`'s event stream. */
export type StreamItem =
  | StreamItemEvent
  | StreamItemLagged;

/** The parameters of `METHOD_UI_SUBMIT`. */
export interface SubmitParams {
  /** The line that the conversation shows for it, in place of the command's own. */
  line?: string | null;
  session_id: SessionId;
  text: string;
}

/**
 * What a line sent while a turn is running does: join that turn, or wait for the
 * next one.
 *
 * The surface's one setting for it. `Steer` is the default because a person who
 * types over a running turn is usually correcting it, and the words are worth
 * more to the model before the turn is over than after.
 */
export type SubmitWhileRunning =
  /** Deliver it to the running turn (`SessionHandle::steer`). */
  | "steer"
  /** Hold it for the next turn (`SessionHandle::send`). */
  | "queue"
  | NewerWord;

/** A suggestion as a list has it. */
export interface Suggested {
  /** What it does, where the title is only a name. */
  about?: string | null;
  /** When it was made, in seconds since 1970. */
  at: number;
  /** Whether they did by hand what it is for. */
  by_hand?: boolean;
  /** Whether it changes one that is there, where the kind is a file of its own. */
  changes?: boolean;
  /** The folder that was asked about. */
  cwd: string;
  /** When it was accepted. */
  decided_at?: number | null;
  id: string;
  kind: SuggestionKind;
  /** Where an accepted one went, when that was noted. */
  made?: SuggestionMade | null;
  /** The file it is for, or the service that has the ticket. */
  place?: string | null;
  /** How many sessions were read after it was accepted. */
  read_since?: number;
  /** When the owner had to say it again after that. */
  repeated_at?: number | null;
  /** The first thing that the owner said about it. */
  said?: string | null;
  /** The session that showed it, while it is there. */
  session?: SessionId | null;
  state: SuggestionState;
  title: string;
}

/** What became of it. */
export interface SuggestionDecided {
  /** Where an accepted one went. */
  made?: SuggestionMade | null;
}

/** Make the change. */
export interface SuggestionDecisionAccept {
  do: "accept";
  to: SuggestionPlace;
}

/** It is not suggested again. */
export interface SuggestionDecisionDecline {
  do: "decline";
}

/** Take the last decision back, with the change that it made. */
export interface SuggestionDecisionTakeBack {
  do: "take_back";
}

/** Change its words. It still waits then. */
export interface SuggestionDecisionEdit {
  do: "edit";
  text: string;
}

/** What the owner decides. */
export type SuggestionDecision =
  | SuggestionDecisionAccept
  | SuggestionDecisionDecline
  | SuggestionDecisionTakeBack
  | SuggestionDecisionEdit;

/** One suggestion whole. */
export interface SuggestionDetail {
  /** Why it cannot be accepted. */
  cannot?: string | null;
  /** What it changes, one entry for each file. */
  edits?: SuggestionEdit[];
  /** What speaks for it. */
  evidence?: SuggestionEvidence[];
  /** What one run of a workflow may use, in words. */
  limits?: string | null;
  /** The model that wrote it. */
  model?: string | null;
  /** What there is to know before it is accepted. */
  notes?: string[];
  /** Where it can go. Absent for what is no file of a project in git. */
  places?: SuggestionPlaces | null;
  /** The steps of a workflow. */
  plan?: PlannedStep[];
  /** What tells this change from another, for `DecideSuggestion::seen`. */
  seen: string;
  suggestion: Suggested;
  /** The words of it that the owner can change, when there are some. */
  text?: string | null;
}

/** How a suggestion changes one file. */
export interface SuggestionEdit {
  diff: FileDiff;
  is_new?: boolean;
  /** From the top of the project, or what the ticket is called. */
  path: string;
}

/** One thing that speaks for a suggestion. */
export interface SuggestionEvidence {
  /** When the quotes are from, in seconds since 1970. */
  at?: number | null;
  commands?: string[];
  /** What there is to say about it. */
  note?: string | null;
  /** What somebody typed. */
  quotes?: string[];
  /** What the part is called, such as `You said`. */
  title: string;
}

/** What a suggestion is for. */
export type SuggestionKind =
  | "workflow"
  | "agent"
  | "skill"
  /** A line in the files that tell agents how to work in the project. */
  | "instructions"
  /** To take one out of them. */
  | "old_instructions"
  /** A command that is denied, or that the owner is asked about. */
  | "permission"
  /** A command at the end of each turn. */
  | "hook"
  /** A correction of something outside the project, such as a ticket. */
  | "outside"
  /** One that this build does not know. */
  | "unknown"
  | NewerWord;

/** Where an accepted suggestion went. */
export interface SuggestionMade {
  /** The branch that has it as a commit. Without one it is in the files that are open. */
  branch?: string | null;
  /** Whether it can be taken back. */
  can_undo?: boolean;
  /** The pull request that Servo opened for the branch. */
  pull?: SuggestionPull | null;
}

/** Where an accepted suggestion goes. */
export type SuggestionPlace =
  /** A commit on a new branch, beside the files that are open. */
  | "new_branch"
  /** A commit on `SuggestionPlaces::last`. */
  | "last_branch"
  /** The files that are open, without a commit. What is outside the project goes here too. */
  | "open_files"
  | NewerWord;

/** The branches that an accepted suggestion can go to. */
export interface SuggestionPlaces {
  /** What a new branch would be called. */
  branch: string;
  /** Whether Servo can ask GitHub for a pull request. */
  can_pull?: boolean;
  /** The branch that the last accepted one went to, while it has no pull request. */
  last?: string | null;
  /** The branch that is checked out. */
  open?: string | null;
}

/** The pull request of a branch with suggestions. */
export interface SuggestionPull {
  number: number;
  url: string;
}

/** What the owner made of a suggestion. */
export type SuggestionState =
  /** What the owner made of a suggestion. */
  | "waits"
  /** What the owner made of a suggestion. */
  | "accepted"
  /** What the owner made of a suggestion. */
  | "declined"
  | NewerWord;

/**
 * The variables that commands need to reach where the person is: their SSH agent and their
 * screen. There are no others, and `{:?}` shows only which of them are set.
 */
export interface SurfaceEnv {
  DISPLAY?: string | null;
  SSH_AUTH_SOCK?: string | null;
  SSH_CONNECTION?: string | null;
  WAYLAND_DISPLAY?: string | null;
  XAUTHORITY?: string | null;
}

/**
 * Switch the checkout around `folder` to another branch, where it is.
 *
 * It is refused while a session works in that checkout, while files that git knows have
 * changes, and in a project that is not trusted, since its hooks run.
 */
export interface SwitchBranch {
  branch: string;
  folder: string;
  /**
   * Whether to make it, from the commit that the checkout is on. One of that name is then
   * refused, and otherwise one that is not there is.
   */
  new?: boolean;
}

/** A session that is already stored. */
export interface SwitchToStored extends StoredSession {
  type: "stored";
}

/** A session that does not exist yet. */
export interface SwitchToNew extends NewSession {
  type: "new";
}

/**
 * One that does not exist yet and works on a task in the background. The surface goes on
 * showing what it shows, and says when that session needs the person.
 */
export interface SwitchToAside extends AsideSession {
  type: "aside";
}

/**
 * The session a slash command asks the surface to show next.
 *
 * It names the session rather than carrying one, so a command asks the same way
 * whether the sessions are opened in its own process or by another.
 */
export type SwitchTo =
  | SwitchToStored
  | SwitchToNew
  | SwitchToAside;

/** The session `FrontendServices::switch_to` opened. */
export interface Switched {
  /** Where it works, when the session says. */
  cwd?: string | null;
  id: SessionId;
}

/** The role an endpoint gives the instructions at the head of a request. */
export type SystemRole =
  /** The role every OpenAI-compatible endpoint accepts. */
  | "system"
  /** The role newer OpenAI models want in its place. */
  | "developer"
  | NewerWord;

/** Move a file that the browser downloaded for a session to where its commands can read it. */
export interface TakeDownload {
  /** Its name in the folder that the browser downloads into. */
  file: string;
  /**
   * The session whose folder it goes to. Without one it is the owner's own, and goes to their
   * downloads.
   */
  id?: SessionId | null;
  /** What the site calls it. */
  name: string;
}

/** Bring what is new in a fork into the files of the checkout it was forked from. */
export interface TakeFork {
  id: SessionId;
  /** What the person was shown it as. When it is something else now, nothing is taken. */
  seen: string;
}

/** Take back a message nobody has read yet. */
export interface TakeQueued {
  queue_id: QueueId;
}

/** A message that was taken back, as it was typed. */
export interface Taken {
  /** Its files, held for this client so that sending it again uploads nothing. */
  attachments?: StagedFile[];
  /**
   * What is read right after it, as words that are not its sender's: see
   * `Input::beside`.
   */
  beside?: OutsideText[];
  /**
   * Lines of files that the person selected: see
   * `Input::excerpts`. An agent takes none.
   */
  excerpts?: Excerpt[];
  /**
   * Where in `text` the person typed the name of a file or a skill, in bytes: see
   * `Input::expand`. A client that has no person at it sends
   * none.
   */
  expand?: Range_of_uint[];
  /**
   * Where the text came from, when it is not the sender's own: see
   * `Input::from`.
   */
  from?: string | null;
  /**
   * Whether it goes ahead of the messages that already wait, as in
   * `Input::front`: a person who edits the one that is next
   * gets it back where it was. An agent reads its messages in the order they come,
   * and takes no notice of it.
   */
  front?: boolean;
  /**
   * Which bytes of what the person typed came from their keyboard: see
   * `Input::keyed`. A client that cannot tell sends none.
   */
  keyed?: Range_of_uint[];
  /**
   * A name of the client's own for this message: see
   * `Input::send_id`. A client that heard no answer sends the
   * same message again with the same name, and it is sent once.
   */
  send_id?: QueueId | null;
  /**
   * What the session is held to for a run that begins with this message: see
   * `Input::terms`. Refused as `busy` while anything is at work.
   */
  terms?: RunTerms | null;
  text: string;
  /**
   * The line as the person typed it, when `text` is not that: see
   * `Input::typed`.
   */
  typed?: string | null;
}

export interface TakenDownload {
  /** Where it is now. */
  path: string;
}

/** How an agent or a workflow takes a message that `/handoff` wrote. */
export interface TakesHandoff {
  /** What tells it from the others, in a few words: `4 steps, asks for branch`. */
  about?: string;
  /** The effort it asks for when that is not the model's own. */
  effort?: string | null;
  /**
   * For a workflow, the inputs of which the message can fill one. With none, it takes no
   * message.
   */
  inputs?: string[];
  /** The model it asks when that is not the session's, as `provider/model`. */
  model?: string | null;
  /** For a program of the person's own, how it runs. It chooses its model and effort itself. */
  runs?: string | null;
}

/** What a plan that waits for the owner does to a task. */
export type TaskChange =
  /** What a plan that waits for the owner does to a task. */
  | "new"
  /** What a plan that waits for the owner does to a task. */
  | "removed"
  | NewerWord;

/** How a task stands. */
export type TaskState =
  | "open"
  | "done"
  /** It can't go on. */
  | "waiting"
  /** It was tried and did not work. */
  | "failed"
  /** It is not needed or wanted any more. */
  | "dropped"
  | NewerWord;

/**
 * Say whether this app tells the owner what the sessions want of them while they look elsewhere.
 * While any app does, no session shows a notification of the system.
 */
export interface TellOwner {
  on: boolean;
}

/**
 * Have the session take a message from another one of the owner's. It is in the log before
 * the answer, holds the session to `limits` until the owner writes there, and approves
 * nothing. `Steered` says whether the turn that runs reads it.
 */
export interface TellSession {
  /** The session that writes. */
  from: SessionId;
  /** What that one is held to. */
  limits: SessionLimits;
  /**
   * The most messages that go between the two without a word from the owner. The lower
   * one of both sessions counts.
   */
  message_limit: number;
  /** When the owner last wrote there, as its log says it. */
  owner_wrote?: string | null;
  text: string;
  /** What that one is called. */
  title?: string | null;
}

/** Look once what an automation would start for. Nothing starts, and nothing counts as seen. */
export interface TestAutomation {
  /**
   * What the owner saw in its `AutomationOffer`. A script that they have not said yes to
   * only runs with this.
   */
  digest?: string | null;
  name: string;
}

/** Ask a configured provider for its models, for free. */
export interface TestProvider {
  name: string;
}

/** Answer text, as one block of an assistant message. */
export interface TextBlock {
  /** Provider metadata for this text, returned untouched. */
  opaque?: ProviderOpaque | null;
  text: string;
}

/** The colors that a theme has beside those of `dark` or `light`, each as `#rrggbb`. */
export interface ThemeColors {
  /** What only an app has. */
  app?: { [key: string]: string };
  code?: { [key: string]: string };
  /** Why its file cannot be used. Then it has no colors. */
  error?: string | null;
  /** Whether it is for a light page. */
  light?: boolean;
  name: string;
  page?: string | null;
  /** Its file, unless it is built in. */
  path?: string | null;
  roles?: { [key: string]: string };
}

export interface ThemeFiles {
  /** Where the owner's theme files are, whether or not the folder is there. */
  folder?: string | null;
  /** The built-in ones with high contrast, then the owner's by name. */
  themes: ThemeColors[];
}

/** How much of a thought the terminal surface shows while the model has it. */
export type ThinkingVerbosity =
  /** The start of its newest line, on one row. */
  | "line"
  /** All of it as it arrives, in a block of limited height. */
  | "block"
  | NewerWord;

export interface ThoughtBlock {
  markdown: string;
  tokens?: number | null;
  /**
   * How long the model thought. Of several thoughts in one reply, the first has the time
   * of all.
   */
  took_ms?: number | null;
}

/**
 * A tool call the assistant made, with its arguments unparsed on purpose: a
 * parse failure is reported back to the model instead of failing the turn.
 */
export interface ToolCall {
  arguments_raw: string;
  call_id: CallId;
  name: string;
  /** Provider metadata attached to this call, returned untouched. */
  opaque?: ProviderOpaque | null;
}

/**
 * One fragment of a streamed tool call. Providers send the name and arguments
 * as deltas, so every field but the index is optional.
 */
export interface ToolCallDelta {
  arguments?: string | null;
  id?: CallId | null;
  index: number;
  name?: string | null;
}

/** A tool offered to the model, in the shape the Chat Completions wire uses. */
export interface ToolDefinition {
  function: FunctionDefinition;
  type: ToolKind;
}

export type ToolKind =
  | "function"
  | NewerWord;

/**
 * How much of a session's working the terminal surface shows.
 *
 * `Full` draws every block on its own. `Condensed` folds contiguous pure
 * thinking and running commands into one summary row, leaving the newest
 * action on screen until the next one arrives.
 */
export type TranscriptVerbosity =
  /** Every block is drawn on its own, as it always has been. */
  | "full"
  /** Contiguous thinking and command work folds into a summary row. */
  | "condensed"
  | NewerWord;

/** What trimming removed, or would. */
export interface TrimReport {
  /**
   * The sessions that are deleted whole, with their conversations. That happens only when
   * the person has set `session.storage.over_limit` to `delete` and trimming is not enough.
   */
  deleted?: TrimmedSession[];
  /** Sessions something could not be removed from, and why. */
  failed?: StoredProblem[];
  /** The sessions something went from. */
  freed?: TrimmedSession[];
  /** Sessions that would be deleted, and stay because they hold work, with what it is. */
  holding?: StoredProblem[];
  /** The space all stored sessions take after it. */
  total: number;
}

/** What to trim. The default is what the host does by itself. */
export interface TrimRequest {
  /**
   * The sessions that a preview named as `TrimReport::deleted` and that the person has
   * agreed to delete. No other is deleted whole.
   */
  delete?: SessionId[];
  /** What to remove, by name, in place of what the person's settings list. */
  kinds?: string[];
  /**
   * Trim the sessions unused for this many days, whatever the settings say about
   * age and size.
   */
  older_than_days?: number | null;
  /** Remove nothing, and answer what would go. */
  preview?: boolean;
  /** Trim this session and its agents, and no other, however recent it is. */
  session?: SessionId | null;
}

/** The files of one kind that went. */
export interface TrimmedKind {
  bytes: number;
  /** Such as `outputs`, or what a session that is deleted whole is called. */
  kind: string;
}

/** What went from one session and its agents. */
export interface TrimmedSession {
  /** The session. */
  id: SessionId;
  /** The space that was freed, by kind. */
  kinds: TrimmedKind[];
  /** What it is called, when it has a title. */
  title?: string | null;
}

/** Whether the owner trusts a project as they were shown it. */
export interface TrustAnswer {
  accept: boolean;
  /** The `TrustNeed::digest` that was asked about. With another one it is asked again. */
  digest: string;
}

/** Settle whether the project of a folder is trusted, before any session is opened there. */
export interface TrustFolder {
  /** What the owner said to the `FolderTrust::needs` of the call before. */
  answer?: TrustAnswer | null;
  path: string;
}

/** The project that the owner is asked to trust. */
export interface TrustNeed {
  /** What names all of it as it is now. */
  digest: string;
  /**
   * The files that trust covers, from the root, and the `.mcp.json` of the folder, whose
   * servers wait for trust and then for an approval each.
   */
  files: string[];
  /** The keys of its config that need trust. */
  keys: string[];
  /**
   * Whether the session is opened without the project's config when the owner declines, as
   * their config says. Otherwise it is not opened.
   */
  opens_without: boolean;
  root: string;
  /** Why one that seems trusted is not, such as a worktree with other files. */
  why?: string | null;
}

/** How a turn ended. What it said is in its events. */
export interface TurnEnd {
  reason: TurnReason;
  stopped_by?: StoppedBy | null;
  turn_id: TurnId;
}

/** How a turn ended. */
export interface TurnEndBlock {
  /** The tokens of all its requests together. */
  input_tokens?: number;
  /** The messages that it read. What they cost is in the session's spending. */
  messages?: MsgId[];
  output_tokens?: number;
  reason: TurnReason;
  /** The plugin that ended it. */
  stopped_by?: StoppedBy | null;
  took_ms?: number | null;
}

/** Identifies a turn: one user message plus every model round it causes. */
export type TurnId = string;

/** Turn an automation off. A run that is at work goes on. */
export interface TurnOffAutomation {
  name: string;
}

/** Turn an automation on. */
export interface TurnOnAutomation {
  /**
   * What the owner saw in its `AutomationOffer`, and anything else is refused. Without one,
   * only an automation is turned on that [is approved](OwnAutomation::is_approved).
   */
  digest?: string | null;
  name: string;
}

/** Turn a widget on whose owner has seen its `WidgetOffer`. */
export interface TurnOnWidget {
  /** The files that they saw. Others are refused. */
  digest: string;
  name: string;
  without_messages?: boolean;
}

/** Why a turn ended. */
export type TurnReason =
  | "completed"
  | "interrupted"
  | "error"
  /** A plugin returned `Stop` from a hook. */
  | "stopped"
  | NewerWord;

/**
 * One message that waited when the session was last open, and that nobody has sent
 * since.
 *
 * It stays until a person sends it, takes it back, or drops it: a session that is opened
 * again starts nothing by itself.
 */
export interface UnsentInput {
  /** The names of the files attached to it. */
  attachments?: string[];
  /** Which lines of files go with it. */
  excerpts?: NamedFile[];
  /** Where in `text` are the names that are read when it is sent, in bytes. */
  expand?: Range_of_uint[];
  /** The same files in the same order, with what each one is. */
  files?: QueuedFile[];
  id: QueueId;
  /** What it says, redacted, as for `QueuedInput::text`. */
  text: string;
}

/** Take one key out of the config, as `SetSetting` sets it. */
export interface UnsetSetting {
  cwd?: string | null;
  key: string;
  scope?: ConfigScope;
}

/** Put back what was last taken from a fork. */
export interface UntakeFork {
  id: SessionId;
}

/** Why a session cannot use a model. */
export type Unusable =
  /** It cannot call tools, and Servo does everything through one. */
  | "no_tools"
  /** The conversation is longer than its window. */
  | "window_too_small"
  | NewerWord;

/**
 * Token counts reported by the provider.
 *
 * `input_tokens` is the whole prompt, whether or not any of it came from or went
 * into the provider's prompt cache: `cached_tokens` and `cache_write_tokens` say
 * how much of it did, and are part of it rather than added to it.
 */
export interface Usage {
  /** Input tokens the provider wrote into its prompt cache, when it says. */
  cache_write_tokens?: number | null;
  /** Input tokens the provider read from its prompt cache, when it says. */
  cached_tokens?: number | null;
  /**
   * What the provider says it charged for the reply, in billionths of a US
   * dollar, when it says. It is the cost, whatever the token counts come to.
   */
  charged_nano_usd?: number | null;
  input_tokens: number;
  /**
   * All output tokens the provider reports, including any of them spent
   * reasoning or writing tool arguments.
   */
  output_tokens: number;
  /** Output tokens spent reasoning, when the provider reports the split. */
  reasoning_tokens?: number | null;
}

/** What sessions used, their agents included. */
export interface UsageReport {
  /** How many deleted sessions are counted beside them, from what was kept of each. */
  deleted: number;
  /** By day, the earliest first, and then by model. */
  rows?: UsageRow[];
  /** How many sessions were read. */
  sessions: number;
  /**
   * How many sessions were left out because their folder is gone, so that nobody can tell
   * which project they are of.
   */
  unplaced: number;
  /** The sessions whose log could not be read, which count for nothing. */
  unread?: Skipped[];
}

/** What was used of one model on one day. */
export interface UsageRow {
  /**
   * What that cost, in trillionths of a US dollar
   * (`COST_UNITS_PER_USD`). Absent when the model has no
   * known price.
   */
  cost?: number | null;
  /** A day of UTC, as `YYYY-MM-DD`. */
  day: string;
  /** What of all this is an estimate. */
  estimated: Estimated;
  /** As `provider/model`. */
  model: string;
  /** How many requests were sent. A permission review is none, though what it used counts. */
  requests: number;
  /** The turns that asked it for something that day. */
  turns: number;
  usage: Usage;
}

/** The message of a `BlockKind::User`. */
export interface UserBlock {
  /** The agents that it names. */
  agents?: string[];
  attachments?: AttachedFile[];
  /** What the slash command began that the message starts with, as it stands now. */
  command?: CommandFacts | null;
  /** The files that the message names, in the order it names them. */
  files?: NamedFile[];
  /**
   * What the owner typed after `/handoff`, in the message that it wrote for them. It is empty
   * when they typed nothing.
   */
  handed_off?: string | null;
  /** What they wrote, without what the session added to it. */
  message: string;
  /** Absent for a slash command that sent the model no message, such as `/critic`. */
  msg_id?: MsgId | null;
  /** What it was called while it waited. */
  queue_id?: QueueId | null;
  /** The skills that it loaded, by name. */
  skills?: string[];
  /** Whether a turn that was running already read it. */
  steered?: boolean;
}

/** This block is new, or takes the place of the one with its ID. */
export interface ViewChangeBlock {
  block: Block;
}

export interface ViewChangeText {
  text: ViewText;
}

export interface ViewChangeRemoved {
  removed: ViewRemoved;
}

/** The messages that wait are these now. */
export interface ViewChangeQueue {
  queue: ViewQueue;
}

/** The plan of the session stands like this now, which can be that it is over. */
export interface ViewChangePlan {
  plan: PlanFacts;
}

/** What changes in a conversation. */
export type ViewChange =
  | ViewChangeBlock
  | ViewChangeText
  | ViewChangeRemoved
  | ViewChangeQueue
  | ViewChangePlan;

/**
 * Stop the changes that follow `ViewOpen`, and forget its blocks. Nothing happens when it is
 * not open.
 */
export interface ViewClose {
}

/** The conversation at one moment. */
export interface ViewMoment {
  blocks: Block[];
  /** Whether there are blocks after these. */
  newer?: boolean;
  /** Whether there are blocks before these. */
  older?: boolean;
  /**
   * How the plan of the session stands, when it has one that is open. Only the newest page
   * has it.
   */
  plan?: PlanFacts | null;
  /** The `seq` of the last event in the log. */
  position: number;
  queue?: QueuedInput[];
  /** Those that wait for a person to send them. */
  unsent?: UnsentInput[];
  /**
   * Blocks before these that still wait for the owner, oldest first. Only the newest page
   * has them.
   */
  waiting?: Block[];
  /** What there was to say of how the session started, for a client that did not see it start. */
  warnings?: Warning[];
  /**
   * Those that were taken back or dropped since the last time this was told, so that no
   * turn will read them. A reader that fell behind may not be told of one.
   */
  withdrawn?: QueueId[];
}

/**
 * Give the conversation as [blocks](crate::view), and every change to it from there on. It is
 * apart from `Open`, which gives the events that they are made from: a client asks for the
 * one or the other. `ReadBlocks` reads the blocks that are not in the answer.
 */
export interface ViewOpen {
  /** About how many of the newest blocks, or `VIEW_LIMIT`. */
  limit?: number | null;
}

/** The messages that wait. None of them is a block until a turn reads it. */
export interface ViewQueue {
  queue?: QueuedInput[];
  /** Those that wait for a person to send them. */
  unsent?: UnsentInput[];
  /**
   * Those that were taken back or dropped since the last time this was told, so that no
   * turn will read them. A reader that fell behind may not be told of one.
   */
  withdrawn?: QueueId[];
}

/**
 * A block is not part of the conversation after all, such as a reply that is asked for
 * again.
 */
export interface ViewRemoved {
  id: BlockId;
}

/** More of a block that is still being written: `add` goes at the end of `part`. */
export interface ViewText {
  add: string;
  id: BlockId;
  part: BlockPart;
}

/** The recording is over, and nothing more is said about it. What settled stays. */
export interface VoiceEnded {
  /** Why it could not go on. Left out when it was stopped, or reached its time limit. */
  problem?: Warning | null;
}

export interface VoiceFile {
  bytes: number;
  license: string;
  name: string;
  /** The page that describes it. */
  page: string;
  /** Where it is downloaded from. */
  url: string;
}

/** What voice input downloads, for the person to agree to. */
export interface VoiceFiles {
  files: VoiceFile[];
}

/** How loud it is, at most 20 times a second. */
export interface VoiceLevel {
  /** From 0, silence, to 100, in even steps for the ear. */
  level: number;
  /** Whether the model still loads. What is said is kept, and its words come after that. */
  loading?: boolean;
}

/** How far a download is. */
export interface VoiceProgress {
  /** How many bytes are here. */
  bytes: number;
  total: number;
}

/** How a recording is made. */
export interface VoiceReady {
  /** Whether one lasts for as long as its key or button is held, as `voice.record` says. */
  holds?: boolean;
}

/** The owner turned the `voice` plugin off. */
export interface VoiceStateOff {
  state: "off";
}

/** There is no speech program for this machine, or this Servo was built without voice input. */
export interface VoiceStateUnsupported {
  state: "unsupported";
}

/** Something has to be downloaded first. */
export interface VoiceStateNotInstalled extends VoiceFiles {
  state: "not_installed";
}

/** This app is downloading it. */
export interface VoiceStateInstalling extends VoiceProgress {
  state: "installing";
}

/** Another Servo on this machine listens, or did a moment ago. */
export interface VoiceStateInUse extends VoiceReady {
  state: "in_use";
}

export interface VoiceStateReady extends VoiceReady {
  state: "ready";
}

/** Whether a recording could start. */
export type VoiceState =
  | VoiceStateOff
  | VoiceStateUnsupported
  | VoiceStateNotInstalled
  | VoiceStateInstalling
  | VoiceStateInUse
  | VoiceStateReady;

/** What was said since the last of these. */
export interface VoiceText {
  /** The words that can still change. They take the place of those of the last message. */
  pending: string;
  /** Goes after everything that settled before it, with no space added. */
  settled: string;
}

/**
 * Something the person should know, such as a muted microphone. The recording goes on, or
 * ends by itself, as at the time limit.
 */
export interface VoiceWarned {
  warning: Warning;
}

/**
 * Wait until the session has nothing left to do, for another one of the owner's that `wake`
 * has wait for it. A client that leaves takes the wait back.
 */
export interface WaitForSession {
  /** Answer at once with how it stands. */
  at_once?: boolean;
  /** What that one may not read. A reply that could quote it is left out. */
  closed: ReadLimits;
  /** The session that waits. */
  from: SessionId;
}

/** Something that waits for the owner until they open it, as a `PromptAdornment` says. */
export interface Waiting {
  /** The line that opens it, such as `/plan`. */
  opens: string;
  /** What waits, such as `A plan waits for your answer`. */
  says: string;
  /** What the key that opens it does, in a word. */
  verb: string;
}

/** A change to a memory that waits for the owner. */
export interface WaitingMemory {
  /** When it was asked, in seconds since 1970. */
  at: number;
  /** What it would be, or for a removal what is there now. */
  memory: OwnMemory;
  /** Whether the change removes it. */
  removes?: boolean;
  /** What the memory that it replaces says. */
  replaces?: string | null;
  /** Why the owner is asked, when no setting of theirs is the reason. */
  why?: string | null;
}

/**
 * What caused the harness to activate an agent turn by itself.
 *
 * A developer message carries the instruction the model receives; this names
 * the event for the transcript, which says why the harness spoke without
 * repeating the model-facing prompt.
 */
export interface WakeTrigger {
}

/** The parameters of `METHOD_SESSION_WARN` and `METHOD_UI_WARN`. */
export interface WarnParams {
  /** A specific way to resolve the warning. */
  hint: string;
  message: string;
  session_id: SessionId;
}

/**
 * Something a person should look twice at, and a specific way to resolve it.
 *
 * Every warning carries both parts: what happened, and what to do about it.
 * The message never stands alone, so a surface cannot show a warning without
 * also showing its hint.
 */
export interface Warning {
  /** A specific way to resolve it. */
  hint: string;
  /** What happened, in one line. */
  message: string;
}

/** What to do about the warning that `Block::text` has. */
export interface WarningBlock {
  code?: string | null;
  hint?: string | null;
}

/** Be told when files of a project change. Each of these takes the place of the last. */
export interface WatchFiles {
  /**
   * The folders and files, as `ListFiles::path`, at most 200. None ends the watch. A
   * folder changes when something in it is made, removed, or renamed.
   */
  paths: string[];
  /** As `ListFiles::root`. */
  root: string;
}

/**
 * Be told of the sessions that run, from now on: the answer is those that do, and
 * `SessionsChanged` follows each change.
 */
export interface WatchSessions {
}

/**
 * The answer to `Hello`, whatever protocol the app speaks. When it is not this one,
 * nothing else is answered.
 */
export interface Welcome {
  /** The folder of Servo's files on the machine it runs on. */
  home: string;
  protocol: number;
  /**
   * The `PROTOCOL` of the session connection, whose messages
   * it passes on. A Servo from before this said it leaves it out.
   */
  session_protocol?: number | null;
  /** The home folder of whoever it runs for, which `~` stands for, when it is known. */
  user_home?: string | null;
  /** The Servo version. */
  version: string;
}

/** Who merges a pull request that auto-merge is on for. */
export type WhoMerges =
  /** The owner does it themselves. */
  | "owner"
  /** Servo does, once the owner has said yes. */
  | "asks"
  /** Servo does it by itself. */
  | "servo"
  | NewerWord;

/** Who merges a pull request once nothing is in the way. */
export type WhoMerges2 =
  /** The owner, by themselves. */
  | "none"
  /** Servo, once it has asked the owner. */
  | "ask"
  /** Servo. */
  | "auto"
  | NewerWord;

/** What a widget answers when its button was pressed. */
export interface WidgetAnswer {
  /** What to put in the message field, as if it had been pasted. */
  fill?: string | null;
  /** What to tell the person, on one line. */
  text?: string | null;
}

/** The color of a piece, which the theme decides. */
export type WidgetColor =
  /** The color of a piece, which the theme decides. */
  | "bright"
  /** The color of a piece, which the theme decides. */
  | "dim"
  /** The color of a piece, which the theme decides. */
  | "faint"
  /** The color of a piece, which the theme decides. */
  | "green"
  /** The color of a piece, which the theme decides. */
  | "red"
  /** The color of a piece, which the theme decides. */
  | "amber"
  /** The color of a piece, which the theme decides. */
  | "blue"
  /** The color of a piece, which the theme decides. */
  | "cyan"
  | NewerWord;

/** What to ask the owner before a widget is on. */
export interface WidgetOffer {
  /** Names its files as they are now, for `TurnOnWidget`. */
  digest: string;
  /** Whether the owner said yes to other files before, so that this is about the changes. */
  is_changed?: boolean;
  /** Whether it reads messages or what commands print, which the owner can leave out. */
  is_private?: boolean;
  /** What it draws and may do, or what is different. */
  lines: QuestionLine[];
  /** Its whole program, or what is different in it. */
  sections: QuestionSection[];
  title: string;
}

/** What is on the page of a widget. */
export interface WidgetPage {
  rows: WidgetPageRow[];
  /** One line about all of it. It can be empty. */
  summary?: string;
}

/** A row of a widget's page that can be selected. */
export interface WidgetPageRow {
  /** The button that belongs to it. */
  button?: WidgetPiece | null;
  /** What there is to read while it is selected. */
  detail?: WidgetPiece[][];
  id: string;
  row: WidgetPiece[];
}

export interface WidgetPieceText {
  kind: "text";
  color?: WidgetColor | null;
  text: string;
}

export interface WidgetPieceBar {
  kind: "bar";
  color?: WidgetColor | null;
  /** How much of it is full, from 0 to 1000. */
  permille: number;
  /** How many cells wide it is. */
  width: number;
}

/** Something that turns while the widget waits for what it shows. The surface animates it. */
export interface WidgetPieceSpinner {
  kind: "spinner";
  color?: WidgetColor | null;
}

export interface WidgetPieceButton {
  kind: "button";
  does: WidgetPress;
  label: string;
}

/** Something that this version does not know. */
export interface WidgetPieceUnknown {
  kind: "unknown";
}

/** A part of a row. */
export type WidgetPiece =
  | WidgetPieceText
  | WidgetPieceBar
  | WidgetPieceSpinner
  | WidgetPieceButton
  | WidgetPieceUnknown;

/** Where a widget's line stands. */
export type WidgetPlace =
  | "above_field"
  | "below_field"
  /** Above the title line. */
  | "top"
  /** Between the title line and the conversation. */
  | "below_title"
  /** Below the status line. */
  | "bottom"
  | NewerWord;

/** Puts `text` in the message field, as if it had been pasted. */
export interface WidgetPressFill {
  kind: "fill";
  text: string;
}

/** Asks the widget, with `PressWidget`. */
export interface WidgetPressPress {
  kind: "press";
  id: string;
}

/** Something that this version does not know. */
export interface WidgetPressUnknown {
  kind: "unknown";
}

/** What a button does. */
export type WidgetPress =
  | WidgetPressFill
  | WidgetPressPress
  | WidgetPressUnknown;

/**
 * The page of a widget, for a surface that has it beside the conversation. What is on it is
 * read with `ReadWidgetPage`.
 */
export interface WidgetTab {
  /** The slash command that opens it. */
  command: string;
  title: string;
  /** Another number whenever something else is on it. */
  version: number;
}

/** Why a queued message was not sent. */
export type Withdrawal =
  /** Somebody took it back, to edit it or to keep it. */
  | "taken"
  /** Somebody dropped it. */
  | "dropped"
  /** A hook refused it, or a skill it names could not be loaded. */
  | "refused"
  /** Its turn was interrupted before the message was sent. */
  | "interrupted"
  | NewerWord;

/** Where a run is, for a line that is always in view. */
export interface WorkflowAt {
  /**
   * The step, as a person reads it: `Judge #2`. Where many run at once it is their group and
   * how far that is: `Convert 3 of 12`.
   */
  step: string;
  /** Whether a step waits for a decision. */
  waits?: boolean;
}

/** One workflow whole. */
export interface WorkflowDetail {
  /** What is in its folder, its own file first. */
  files?: WorkflowFile[];
  /** Its steps, those in a group below it. */
  plan?: PlannedStep[];
  /** Its last runs, the newest first. */
  runs?: WorkflowRan[];
  workflow: OwnWorkflow;
}

/** How many of several entries have ended. */
export interface WorkflowEntries {
  all: number;
  ended: number;
}

/** What a workflow was started with. */
export interface WorkflowFacts {
  inputs?: WorkflowGiven[];
  /** How many steps it has, with a group as one. 0 until it runs. */
  steps?: number;
  /** Its name, as its file has it. */
  workflow: string;
}

/** A file in the folder of a workflow. */
export interface WorkflowFile {
  /** Its path in the folder. */
  name: string;
  /** Absent when it can't be shown. */
  text?: string | null;
  /** Why it can't be shown. */
  trouble?: string | null;
}

/** An input of a `WorkflowStart`. */
export interface WorkflowGiven {
  /** Whether the value names files, each as `@path`. */
  is_file?: boolean;
  name: string;
  value: string;
}

/** What a run may use. An absent one is not limited. */
export interface WorkflowLimits {
  /** In millionths of a dollar. */
  cost_micros?: number | null;
  requests?: number | null;
  time_ms?: number | null;
  tokens?: number | null;
}

/** The newest run of a session. */
export interface WorkflowLook {
  /** Absent when no workflow has run in the session. */
  run?: WorkflowRun | null;
}

/** What a line of a `NoteBlock` about a workflow says, besides its text. */
export interface WorkflowNote {
  /** Whether the run began here. */
  is_start?: boolean;
  /** Whether something went wrong. */
  is_wrong?: boolean;
  /** Its name as the text has it, such as `Review Change`. */
  name: string;
  /** The number of the run in its session. Absent before it runs. */
  run?: number | null;
}

/** A run of a workflow in some session. */
export interface WorkflowRan {
  /** In millionths of a dollar. */
  cost_micros?: number | null;
  lasted_ms: number;
  session: SessionId;
  started_at_ms: number;
  state: WorkflowState;
}

/** A run of a workflow, as it is now. */
export interface WorkflowRun {
  /** What the workflow is for, in one line. */
  about?: string;
  /** Whether it was written in the session and is kept nowhere else yet. */
  can_save?: boolean;
  /** In millionths of a dollar. Absent while no price is known. */
  cost_micros?: number | null;
  ended_at_ms?: number | null;
  inputs?: WorkflowGiven[];
  /** How long it has taken, without the time that it was interrupted. */
  lasted_ms: number;
  limits: WorkflowLimits;
  /** Which run of the session it is, counted from 1. */
  number: number;
  /** The workflow as it is written. */
  plan: PlannedStep[];
  /** Why it stands or ended, when there is something to say. */
  reason?: string | null;
  started_at_ms: number;
  state: WorkflowState;
  /** Each step as it stands, those in a group below it. */
  steps: RunStep[];
  tokens: number;
  /** What the workflow is started by. */
  workflow: string;
}

/** A workflow that would begin, in the parts that a surface lays out for its owner. */
export interface WorkflowStart {
  description: string;
  /** The same steps as a Mermaid flowchart. */
  diagram: string;
  inputs?: WorkflowGiven[];
  /** What it may use, as a sentence without its full stop. */
  limits: string;
  /** Its steps, a line each, with those of a group below it and two spaces further in. */
  steps: string[];
  /** When the session looks in on it, when it does. */
  updates?: string | null;
  /** What the owner has to know before a yes. */
  warning?: string | null;
  /** Its name, as its file has it. */
  workflow: string;
}

/** Where a run is in its life. */
export type WorkflowState =
  /** Its files are being made ready, and no step runs yet. */
  | "preparing"
  /** Steps run, or are about to. */
  | "running"
  /** Only a repair or an answer lets it go on. */
  | "blocked"
  /** It was cut off when Servo exited. */
  | "interrupted"
  /** A limit stopped it. */
  | "limited"
  /** Its last step is done. */
  | "finished"
  /** It cannot go on. */
  | "failed"
  /** Somebody stopped it. */
  | "stopped"
  /** One that this build does not know. */
  | "unknown"
  | NewerWord;

/** One step of a run in full. */
export interface WorkflowStepDetail {
  /** The branch that has its commits. */
  branch?: string | null;
  /** What it gave. */
  gave?: string | null;
  /** The command line that it ran. */
  line?: string | null;
  /** The end of what its command printed or its agent did, so far or before it ended. */
  tail?: string | null;
  /** What its agent was told to do. */
  task?: string | null;
  /** Why it failed. */
  why?: string | null;
}

/** What a step of a workflow is. */
export type WorkflowStepKind =
  | "agent"
  | "command"
  /** It asks the owner. */
  | "ask"
  /** The steps below it run one after another. */
  | "group"
  /** The steps below it run together. */
  | "together"
  /** Another workflow runs, whose steps are below it. */
  | "workflow"
  /** One that this build does not know. */
  | "unknown"
  | NewerWord;

/** How far a step of a run is. */
export type WorkflowStepState =
  | "running"
  | "finished"
  | "failed"
  /** It has not started. */
  | "waiting"
  /** It was cut off, and starts again when the run goes on. */
  | "interrupted"
  /** It does not run, because its condition does not hold or the owner said so. */
  | "skipped"
  /** It did not run, or was stopped, because what it is part of had ended. */
  | "left_out"
  /** One that this build does not know. */
  | "unknown"
  | NewerWord;

/** A repository or a folder with what its owner calls it. */
export interface Workspace {
  /** The name of a color, as for `icon`. */
  color?: string | null;
  /** The name of an icon that an app has. One that it does not know is the default. */
  icon?: string | null;
  /** Whether the folder is gone. */
  missing?: boolean;
  /** What its owner calls it, or the name of the folder. */
  name: string;
  /** The main checkout of the repository, or the folder where there is none. */
  root: string;
  /**
   * Whether the owner has trusted it. What has changed there since is still asked about
   * when a session is opened.
   */
  trusted?: boolean;
}

/** The projects, the one that was last worked in first. */
export interface Workspaces {
  warnings?: Warning[];
  workspaces: Workspace[];
}

/** Something about the projects changed, here or in another process: list them again. */
export interface WorkspacesChanged {
}

/**
 * Create a worktree branched from the directory's HEAD now and work there,
 * under the given name or a random one.
 */
export interface WorktreeChoiceNew {
  new: string | null;
}

/** Whether a new session works in a git worktree of its own. */
export type WorktreeChoice =
  | "auto"
  | "off"
  | WorktreeChoiceNew;

/** A worktree beside the main checkout of a repository. */
export interface WorktreeRow {
  /** The branch it is on. Nothing when it is on a commit that no branch was chosen for. */
  branch?: string | null;
  path: string;
}

/**
 * Write the definition of this name in the owner's folder or a trusted project's. What the
 * file says beyond these fields stays as it is.
 */
export interface WriteAgent {
  /** A folder of the project, for `ConfigScope::Project`. */
  cwd?: string | null;
  description: string;
  effort?: ReasoningEffort | null;
  /** Of the file that this changes. Left out for a new one. */
  hash?: Sha256Hex | null;
  instructions: string;
  limits?: SpendLimits;
  model?: string | null;
  name: string;
  read_only?: boolean;
  scope?: ConfigScope;
  worktree?: boolean;
}

/** Save a text that the owner edited in an app. */
export interface WriteFile {
  /** As `ListFiles::path`. */
  path: string;
  /** As `ListFiles::root`. */
  root: string;
  /**
   * The `FileContent::sha256` of what the owner edited. A file that is another one by now is
   * left as it is. Without it there may be no file yet.
   */
  sha256?: string | null;
  /** All of the text, at most 4 MiB. */
  text: string;
}

/**
 * Have the session's model write the message that hands its work to somebody who knows
 * nothing of it, as `SessionDriver::handoff` does.
 *
 * Nothing is started or sent: the owner reads the text and edits it first. What they send
 * then begins a session that is [started](crate::NewSession::handed_off_from) from this one,
 * with `SendInput::typed` holding `next`, so that a text a model wrote never counts as
 * something the owner asked for.
 */
export interface WriteHandoff {
  /** What comes next, as the owner typed it. Empty for whatever is left to do. */
  next?: string;
  to?: HandoffTo;
}

/**
 * Write the skill of this name in the owner's folder or a trusted project's. What the file
 * says beyond these fields stays as it is.
 */
export interface WriteSkill {
  argument_hint?: string | null;
  /** A folder of the project, for `ConfigScope::Project`. */
  cwd?: string | null;
  description: string;
  /** Of the file that this changes. Left out for a new one. */
  hash?: Sha256Hex | null;
  instructions: string;
  name: string;
  scope?: ConfigScope;
  starts?: SkillStarts;
}

/** A file that was saved. */
export interface WrittenFile {
  /** As `FileContent::sha256`, for the next time that it is saved. */
  sha256: string;
}

/** What an app asks `servo rpc`. */
export interface AppCalls {
  "agents.delete": { params: DeleteAgent; reply: EmptyResult };
  "agents.list": { params: ListAgents; reply: DefinedAgents };
  "agents.read": { params: ReadAgent; reply: AgentText };
  "agents.write": { params: WriteAgent; reply: AgentWritten };
  "attention.read": { params: ReadAttention; reply: Attention };
  "automations.create": { params: CreateAutomation; reply: AutomationCreated };
  "automations.list": { params: ListAutomations; reply: OwnAutomations };
  "automations.look": { params: LookAtAutomation; reply: AutomationOffer };
  "automations.news": { params: ReadAutomationNews; reply: AutomationNews };
  "automations.of": { params: ReadAutomationOf; reply: AutomationOf };
  "automations.read": { params: ReadAutomation; reply: AutomationDetail };
  "automations.remove": { params: RemoveAutomation; reply: EmptyResult };
  "automations.run": { params: RunAutomation; reply: AutomationStart };
  "automations.test": { params: TestAutomation; reply: AutomationTrial };
  "automations.turn_off": { params: TurnOffAutomation; reply: EmptyResult };
  "automations.turn_on": { params: TurnOnAutomation; reply: AutomationTurnedOn };
  "browser.clear": { params: ClearBrowser; reply: EmptyResult };
  "browser.forget": { params: ForgetBrowserSite; reply: EmptyResult };
  "browser.keep": { params: KeepBrowserTabs; reply: EmptyResult };
  "browser.lend": { params: LendBrowser; reply: EmptyResult };
  "browser.projects": { params: ReadBrowserProjects; reply: BrowserProjects };
  "browser.proxy": { params: AdmitBrowser; reply: BrowserAdmitted };
  "browser.tabs": { params: ReadBrowserTabs; reply: BrowserTabs };
  "browser.take": { params: TakeDownload; reply: TakenDownload };
  "changelog": { params: ReadChangelog; reply: Changelog };
  "config.app": { params: ReadAppSettings; reply: AppSettings };
  "config.list": { params: ListSettings; reply: Settings };
  "config.set": { params: SetSetting; reply: ConfigChange };
  "config.unset": { params: UnsetSetting; reply: ConfigChange };
  "doctor": { params: RunDoctor; reply: DoctorReport };
  "files.attach": { params: AttachFile; reply: FileToAttach };
  "files.find": { params: FindFiles; reply: FoundFiles };
  "files.list": { params: ListFiles; reply: FileList };
  "files.part": { params: ReadFilePart; reply: FilePart };
  "files.read": { params: ReadFile; reply: FileContent };
  "files.watch": { params: WatchFiles; reply: EmptyResult };
  "files.write": { params: WriteFile; reply: WrittenFile };
  "folders.list": { params: ListFolders; reply: FolderList };
  "folders.open": { params: OpenFolder; reply: FolderRoot };
  "folders.trust": { params: TrustFolder; reply: FolderTrust };
  "github.cancel": { params: CancelGitHubSignIn; reply: EmptyResult };
  "github.sign_in": { params: SignInToGitHub; reply: GitHubCode };
  "github.sign_out": { params: SignOutOfGitHub; reply: EmptyResult };
  "github.status": { params: ReadGitHub; reply: GitHubStanding };
  "hello": { params: Hello; reply: Welcome };
  "inspect.close": { params: CloseRecords; reply: EmptyResult };
  "inspect.find": { params: FindRecords; reply: FoundRows };
  "inspect.open": { params: OpenRecords; reply: RecordsOpened };
  "inspect.read": { params: ReadRecords; reply: DetailText };
  "mcp.cancel": { params: CancelMcpSignIn; reply: EmptyResult };
  "mcp.check": { params: CheckMcpServer; reply: McpChecked };
  "mcp.list": { params: ListMcpServers; reply: McpServers };
  "mcp.remove": { params: RemoveMcpServer; reply: McpServerRemoved };
  "mcp.save": { params: SaveMcpServer; reply: ConfigChange };
  "mcp.sign_in": { params: SignInToMcp; reply: McpSignInPage };
  "mcp.sign_out": { params: SignOutOfMcp; reply: EmptyResult };
  "memories.change": { params: ChangeMemory; reply: EmptyResult };
  "memories.list": { params: ListMemories; reply: OwnMemories };
  "models.list": { params: ListModels; reply: ModelOffers };
  "models.set_default": { params: SetDefaultModel; reply: DefaultModelSet };
  "packages.approve": { params: ApprovePackage; reply: EmptyResult };
  "packages.find": { params: FindPackage; reply: PackageFinding };
  "packages.find_update": { params: FindPackageUpdate; reply: PackageUpdateFinding };
  "packages.list": { params: ListPackages; reply: InstalledPackages };
  "packages.remove": { params: RemovePackage; reply: EmptyResult };
  "packages.set": { params: ChangePackage; reply: EmptyResult };
  "prompts.add": { params: AddPrompt; reply: EmptyResult };
  "prompts.list": { params: ListPrompts; reply: Prompts };
  "providers.add": { params: AddProvider; reply: ProviderAdded };
  "providers.check": { params: CheckProvider; reply: ProviderChecked };
  "providers.list": { params: ListProviders; reply: ProviderList };
  "providers.presets": { params: ListChoices; reply: ProviderChoices };
  "providers.remove": { params: RemoveProvider; reply: ProviderRemoved };
  "providers.reviewers": { params: ListReviewers; reply: ReviewerChoices };
  "providers.set_key": { params: SetProviderKey; reply: ProviderChecked };
  "providers.test": { params: TestProvider; reply: ProviderTested };
  "pulls.change": { params: ChangePull; reply: EmptyResult };
  "pulls.choices": { params: ListPullChoices; reply: PullChoices };
  "pulls.face": { params: ReadFace; reply: Face };
  "pulls.list": { params: ListOpenPulls; reply: OpenPulls };
  "pulls.log": { params: ReadCheckLog; reply: CheckLog };
  "pulls.read": { params: ReadPull; reply: PullAnswer };
  "pulls.rerun": { params: RerunCheck; reply: EmptyResult };
  "reflection.decide": { params: DecideSuggestion; reply: SuggestionDecided };
  "reflection.pull": { params: PullSuggestions; reply: SuggestionPull };
  "reflection.read": { params: ReadReflection; reply: ReflectionReport };
  "reflection.review": { params: ReviewSuggestion; reply: EmptyResult };
  "reflection.suggestion": { params: ReadSuggestion; reply: SuggestionDetail };
  "sessions.archive": { params: ArchiveSession; reply: SessionMarked };
  "sessions.blob": { params: ReadSessionBlob; reply: BlobPart };
  "sessions.card": { params: ReadCard; reply: SessionCard };
  "sessions.changes": { params: ReadSessionChanges; reply: CommandChanges };
  "sessions.close": { params: CloseSession; reply: EmptyResult };
  "sessions.delete": { params: DeleteSession; reply: Deleted };
  "sessions.deletion": { params: ReadDeletion; reply: Deletion };
  "sessions.events": { params: ReadEvents; reply: HistoryPage };
  "sessions.export": { params: ExportSession; reply: SessionExported };
  "sessions.file_changes": { params: ReadSessionFile; reply: FileDiff };
  "sessions.fork": { params: ForkSession; reply: ForkAnswer };
  "sessions.fork_changes": { params: ReadForkChanges; reply: ForkChanges };
  "sessions.fork_file": { params: ReadForkFile; reply: FileDiff };
  "sessions.keep": { params: KeepSession; reply: SessionMarked };
  "sessions.list": { params: ListSessions; reply: SessionList };
  "sessions.make_project": { params: MakeProject; reply: EmptyResult };
  "sessions.move_to_worktree": { params: MoveToWorktree; reply: MovedToWorktree };
  "sessions.open": { params: OpenSession; reply: Opening };
  "sessions.pin": { params: PinSession; reply: EmptyResult };
  "sessions.present": { params: PresentSession; reply: EmptyResult };
  "sessions.read": { params: ReadSession; reply: BlockPage };
  "sessions.rename": { params: RenameSession; reply: SessionRenamed };
  "sessions.search": { params: SearchSessions; reply: FoundSessions };
  "sessions.seen": { params: SeeSession; reply: EmptyResult };
  "sessions.started_from": { params: StartFromPull; reply: EmptyResult };
  "sessions.stop": { params: StopSession; reply: EmptyResult };
  "sessions.take": { params: TakeFork; reply: ForkTaken };
  "sessions.tell": { params: TellOwner; reply: EmptyResult };
  "sessions.untake": { params: UntakeFork; reply: ForkTaken };
  "sessions.watch": { params: WatchSessions; reply: RunningSessions };
  "skills.delete": { params: DeleteSkill; reply: EmptyResult };
  "skills.list": { params: ListSkills; reply: DefinedSkills };
  "skills.read": { params: ReadSkill; reply: SkillText };
  "skills.write": { params: WriteSkill; reply: SkillWritten };
  "storage": { params: ReadStorage; reply: StorageReport };
  "storage.trim": { params: TrimRequest; reply: TrimReport };
  "themes.list": { params: ListThemes; reply: ThemeFiles };
  "usage": { params: ReadUsage; reply: UsageReport };
  "voice.cancel": { params: CancelVoice; reply: EmptyResult };
  "voice.install": { params: InstallVoice; reply: EmptyResult };
  "voice.remove": { params: RemoveVoice; reply: EmptyResult };
  "voice.start": { params: StartVoice; reply: EmptyResult };
  "voice.status": { params: ReadVoice; reply: VoiceState };
  "voice.stop": { params: StopVoice; reply: EmptyResult };
  "widgets.list": { params: ListWidgets; reply: OwnWidgets };
  "widgets.look": { params: LookAtWidget; reply: WidgetOffer };
  "widgets.remove": { params: RemoveWidget; reply: EmptyResult };
  "widgets.set": { params: SetWidget; reply: EmptyResult };
  "widgets.turn_on": { params: TurnOnWidget; reply: EmptyResult };
  "workflows.list": { params: ListWorkflows; reply: OwnWorkflows };
  "workflows.read": { params: ReadWorkflow; reply: WorkflowDetail };
  "workspaces.branches": { params: ListBranches; reply: Branches };
  "workspaces.changes": { params: ReadUncommitted; reply: ChangeSet };
  "workspaces.create": { params: CreateWorkspace; reply: FolderRoot };
  "workspaces.file_changes": { params: ReadUncommittedFile; reply: FileDiff };
  "workspaces.file_content": { params: ReadUncommittedContent; reply: BlobPart };
  "workspaces.list": { params: ListWorkspaces; reply: Workspaces };
  "workspaces.named": { params: FindNamed; reply: FoundNamed };
  "workspaces.pulls": { params: ListPulls; reply: BranchPulls };
  "workspaces.references": { params: FindReferences; reply: Completions };
  "workspaces.set": { params: SetWorkspace; reply: EmptyResult };
  "workspaces.switch": { params: SwitchBranch; reply: Branches };
}

/** What an app tells `servo rpc`. */
export interface AppNotifications {
  "bye": Bye;
  "piece": Piece;
}

/** What `servo rpc` tells an app. */
export interface ServoNotifications {
  "browser.refused": BrowserRefused;
  "files.changed": FilesChanged;
  "github.signed_in": GitHubSignedIn;
  "mcp.signed_in": McpSignedIn;
  "piece": Piece;
  "sessions.changed": SessionsChanged;
  "sessions.ended": SessionEnded;
  "sessions.moved": SessionMoved;
  "voice.ended": VoiceEnded;
  "voice.level": VoiceLevel;
  "voice.progress": VoiceProgress;
  "voice.text": VoiceText;
  "voice.warning": VoiceWarned;
  "workspaces.changed": WorkspacesChanged;
}

/** What an app asks a session. Sent as `session.<method>` with {@link InSession}. */
export interface SessionCalls {
  "answer": { params: Answer; reply: EmptyResult };
  "apply": { params: Apply; reply: ConfigApplied };
  "aside.close": { params: CloseAside; reply: EmptyResult };
  "attachment": { params: Attach; reply: StagedFile };
  "attachment.release": { params: ReleaseAttachment; reply: EmptyResult };
  "auto_merge.continue": { params: ContinueAutoMerge; reply: EmptyResult };
  "auto_merge.merge": { params: MergePull; reply: EmptyResult };
  "auto_merge.open": { params: OpenOwnPull; reply: EmptyResult };
  "auto_merge.set": { params: SetAutoMerge; reply: EmptyResult };
  "auto_merge.start": { params: StartAutoMerge; reply: AutoMergeStarted };
  "auto_merge.status": { params: ReadAutoMerge; reply: AutoMergeStatus };
  "auto_merge.stop": { params: StopAutoMerge; reply: EmptyResult };
  "blob.read": { params: ReadBlob; reply: BlobPart };
  "browser.ask": { params: AskForBrowser; reply: BrowserAllowed };
  "browser.offer": { params: OfferBrowser; reply: EmptyResult };
  "budget.set": { params: SetBudget; reply: EmptyResult };
  "canvas.allow": { params: AllowCanvasSite; reply: EmptyResult };
  "canvas.call": { params: CallCanvas; reply: CanvasCalled };
  "canvas.close": { params: CloseCanvas; reply: EmptyResult };
  "canvas.get": { params: ReadCanvas; reply: CanvasPage };
  "canvas.keep": { params: KeepForCanvas; reply: EmptyResult };
  "canvas.keep_drawing": { params: KeepDrawing; reply: EmptyResult };
  "canvas.list": { params: ListCanvases; reply: Canvases };
  "canvas.offer": { params: OfferCanvases; reply: EmptyResult };
  "canvas.open": { params: OpenCanvas; reply: EmptyResult };
  "canvas.set_icon": { params: SetCanvasIcon; reply: EmptyResult };
  "changes": { params: ReadChanges; reply: ChangeSet };
  "changes.commands": { params: ReadCommandChanges; reply: CommandChanges };
  "changes.content": { params: ReadChangedContent; reply: BlobPart };
  "changes.file": { params: ReadFileChanges; reply: FileDiff };
  "changes.views": { params: ReadChangeViews; reply: ChangeViews };
  "commands.offer": { params: OfferCommands; reply: EmptyResult };
  "complete": { params: Complete; reply: Completions };
  "context.use": { params: ReadContextUse; reply: ContextUse };
  "data": { params: ReadData; reply: Data };
  "history": { params: History; reply: HistoryPage };
  "interrupt": { params: Interrupt; reply: EmptyResult };
  "jobs.list": { params: ReadJobs; reply: JobList };
  "jobs.log": { params: ReadJobLog; reply: JobLog };
  "jobs.stop": { params: StopJob; reply: EmptyResult };
  "mcp_view.call": { params: CallFromMcpView; reply: McpViewAnswered };
  "mcp_view.get": { params: ReadMcpView; reply: McpViewPage };
  "mcp_view.list": { params: ListMcpViews; reply: McpViews };
  "mcp_view.pin": { params: PinMcpView; reply: EmptyResult };
  "mcp_view.read": { params: ReadForMcpView; reply: McpViewAnswered };
  "mcp_view.sites": { params: AllowMcpViewSites; reply: EmptyResult };
  "open": { params: Open; reply: Moment };
  "output.read": { params: ReadOutput; reply: OutputPart };
  "page.act": { params: ActOnPage; reply: EmptyResult };
  "page.detail": { params: ReadDetail; reply: DetailText };
  "page.find": { params: FindInPage; reply: FoundRows };
  "page.preview": { params: PreviewAnswer; reply: DetailText };
  "permission.covers": { params: CheckGlob; reply: GlobCheck };
  "permissions.check": { params: CheckPermissions; reply: PermissionCheck };
  "place": { params: Place; reply: Settled };
  "present": { params: Present; reply: EmptyResult };
  "queue.drop": { params: DropQueued; reply: EmptyResult };
  "queue.send": { params: SendUnsent; reply: Sent };
  "queue.take": { params: TakeQueued; reply: Taken };
  "reload": { params: Reload; reply: ReloadReport };
  "send": { params: SendInput; reply: Sent };
  "servers.give": { params: GiveServers; reply: ServersGiven };
  "session.ask": { params: AskSession; reply: SessionAnswer };
  "session.handoff": { params: WriteHandoff; reply: HandoffDraft };
  "session.handoff.stop": { params: StopHandoff; reply: EmptyResult };
  "session.models": { params: ReadModels; reply: ModelOffers };
  "session.take": { params: ForkTake; reply: EmptyResult };
  "session.tell": { params: TellSession; reply: Steered };
  "session.wait": { params: WaitForSession; reply: SessionWaited };
  "set": { params: Set; reply: EmptyResult };
  "shell": { params: RunShell; reply: ShellStarted };
  "slash.cancel": { params: CancelSlash; reply: EmptyResult };
  "slash.run": { params: RunSlash; reply: SlashEnded };
  "spending": { params: ReadSpending; reply: Spent };
  "spending.totals": { params: ReadSpendingTotals; reply: SpentTotals };
  "steer": { params: SteerInput; reply: Steered };
  "turn.retry": { params: RetryTurn; reply: Sent };
  "view.close": { params: ViewClose; reply: EmptyResult };
  "view.history": { params: ReadBlocks; reply: BlockPage };
  "view.open": { params: ViewOpen; reply: ViewMoment };
  "widget.page": { params: ReadWidgetPage; reply: WidgetPage };
  "widget.press": { params: PressWidget; reply: WidgetAnswer };
  "workflow.read": { params: ReadWorkflowRun; reply: WorkflowLook };
  "workflow.repair": { params: RepairWorkflowStep; reply: EmptyResult };
  "workflow.resume": { params: ResumeWorkflow; reply: EmptyResult };
  "workflow.save": { params: SaveWorkflow; reply: SavedWorkflow };
  "workflow.step": { params: ReadWorkflowStep; reply: WorkflowStepDetail };
  "workflow.stop": { params: StopWorkflow; reply: EmptyResult };
}

/** What an app asks about an agent of a session. Sent as `session.<method>` with {@link InSession}. */
export interface AgentCalls {
  "history": { params: ForAgent<History>; reply: HistoryPage };
  "interrupt": { params: ForAgent<Interrupt>; reply: AgentInfo };
  "open": { params: ForAgent<Open>; reply: Moment };
  "output.read": { params: ForAgent<ReadOutput>; reply: OutputPart };
  "send": { params: ForAgent<SendInput>; reply: AgentTold };
  "steer": { params: ForAgent<SteerInput>; reply: AgentTold };
  "view.close": { params: ForAgent<ViewClose>; reply: EmptyResult };
  "view.history": { params: ForAgent<ReadBlocks>; reply: BlockPage };
  "view.open": { params: ForAgent<ViewOpen>; reply: ViewMoment };
}

/** What a session tells an app. Sent as `session.<method>` with {@link InSession}. */
export interface SessionNotifications {
  "agent.closed": AgentClosed;
  "auto_merge.changed": AutoMergeStatus;
  "browser.cancel": CancelBrowser;
  "canvas.changed": Canvases;
  "canvas.data": CanvasData;
  "command.cancel": CancelCommand;
  "event": StreamItem;
  "mcp_view.changed": McpViews;
  "state": State;
  "ui.aside": Aside;
  "ui.fill": FillPrompt;
  "ui.page.say": SayOnPage;
  "ui.page.show": ChangePage;
  "ui.print": Print;
  "ui.progress": Progress;
  "ui.submit": SubmitParams;
  "ui.warn": WarnParams;
  "view.agent": AgentViewed;
  "view.block": Block;
  "view.plan": PlanFacts;
  "view.queue": ViewQueue;
  "view.removed": ViewRemoved;
  "view.text": ViewText;
}

/** What a session tells about an agent. Sent as `session.<method>` with {@link InSession}. */
export interface AgentNotifications {
  "event": ForAgent<StreamItem>;
}

/** What a session asks an app. Sent as `session.<method>` with {@link InSession}. */
export interface SessionQuestions {
  "browser.run": { params: RunBrowser; reply: BrowserDone };
  "canvas.draw": { params: DrawCanvas; reply: CanvasDrawn };
  "canvas.look": { params: LookAtCanvas; reply: CanvasSeen };
  "command.run": { params: RunCommand; reply: CommandDone };
  "hook.run": { params: RunHook; reply: HookAnswer };
  "ui.agent": { params: ShowAgent; reply: EmptyResult };
  "ui.ask": { params: AskParams; reply: AskResult };
  "ui.form": { params: FillIn; reply: FilledInputs };
  "ui.model": { params: PickModel; reply: ModelPicked };
  "ui.page": { params: ShowPage; reply: EmptyResult };
  "ui.page.ask": { params: AskOnPage; reply: PageAnswered };
  "ui.pick": { params: PickParams; reply: PickResult };
  "ui.provider": { params: SetUpProvider; reply: ProviderChosen };
  "ui.switch": { params: SwitchTo; reply: Switched };
}
