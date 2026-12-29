// Written by scripts/app-types.py from the schema of `servo rpc`. Do not edit.

// swift-format-ignore-file

extension Servo {
    /// The version of the protocol, which an app names in `hello`.
    public static let protocolVersion = 1

    /// Do something on a page that is `ShowPage::open`. It is answered once the command has
    /// done it, and the page takes no other act until then.
    public struct ActOnPage: Codable, Hashable, Sendable {
        /// The `PageAction::id`.
        public var action: Swift.String
        public var pageId: Swift.UInt64
        /// The `BrowserRow::id` of each row it is done to. For an
        /// action of the page it is the row the person was on, if any.
        public var rows: [Swift.String]

        public init(
            action: Swift.String,
            pageId: Swift.UInt64,
            rows: [Swift.String] = []
        ) {
            self.action = action
            self.pageId = pageId
            self.rows = rows
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case action
            case pageId = "page_id"
            case rows
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            action = try box.decode(Swift.String.self, forKey: .action)
            pageId = try box.decode(Swift.UInt64.self, forKey: .pageId)
            rows = try box.decodeIfPresent([Swift.String].self, forKey: .rows) ?? []
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(action, forKey: .action)
            try box.encode(pageId, forKey: .pageId)
            if rows != [] { try box.encode(rows, forKey: .rows) }
        }
    }

    /// Whether the session is at work, since when, and how its last turn ended.
    public struct ActivityState: Codable, Hashable, Sendable {
        public var lastTurn: Servo.TurnEnd?
        public var phase: Servo.Phase
        /// Whether its work is over and anything is left in it. Absent for a host that does
        /// not say.
        public var standing: Servo.Standing?
        /// When the turn that is running started, in milliseconds since the Unix epoch.
        public var turnStartedAtMs: Swift.UInt64?
        /// The workflow that is running in it, when one is.
        public var workflow: Servo.RunningWorkflow?

        public init(
            lastTurn: Servo.TurnEnd? = nil,
            phase: Servo.Phase,
            standing: Servo.Standing? = nil,
            turnStartedAtMs: Swift.UInt64? = nil,
            workflow: Servo.RunningWorkflow? = nil
        ) {
            self.lastTurn = lastTurn
            self.phase = phase
            self.standing = standing
            self.turnStartedAtMs = turnStartedAtMs
            self.workflow = workflow
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case lastTurn = "last_turn"
            case phase
            case standing
            case turnStartedAtMs = "turn_started_at_ms"
            case workflow
        }
    }

    /// Keep a prompt that the owner sent, so that every surface can bring it back.
    public struct AddPrompt: Codable, Hashable, Sendable {
        public var text: Swift.String

        public init(
            text: Swift.String
        ) {
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case text
        }
    }

    /// Write a provider to the owner's config in one step, and its key to the keychain. It is
    /// not checked again.
    public struct AddProvider: Codable, Hashable, Sendable {
        /// The API, for one that is not built in.
        public var api: Swift.String?
        /// Where it is, when that is not what its preset says.
        public var baseUrl: Swift.String?
        /// The effort that model is asked for, when it is not left to the model.
        public var defaultEffort: Swift.String?
        /// The model that new sessions start on from now on.
        public var defaultModel: Swift.String?
        public var key: Servo.SetupKey?
        /// What the config calls it.
        public var name: Swift.String
        /// The permission mode that new sessions start in from now on.
        public var permissions: Servo.PermissionMode?
        public var preset: Swift.String?
        /// The model of it that reviews commands from now on.
        public var reviewer: Swift.String?

        public init(
            api: Swift.String? = nil,
            baseUrl: Swift.String? = nil,
            defaultEffort: Swift.String? = nil,
            defaultModel: Swift.String? = nil,
            key: Servo.SetupKey? = nil,
            name: Swift.String,
            permissions: Servo.PermissionMode? = nil,
            preset: Swift.String? = nil,
            reviewer: Swift.String? = nil
        ) {
            self.api = api
            self.baseUrl = baseUrl
            self.defaultEffort = defaultEffort
            self.defaultModel = defaultModel
            self.key = key
            self.name = name
            self.permissions = permissions
            self.preset = preset
            self.reviewer = reviewer
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case api
            case baseUrl = "base_url"
            case defaultEffort = "default_effort"
            case defaultModel = "default_model"
            case key
            case name
            case permissions
            case preset
            case reviewer
        }
    }

    /// One drawn `PromptAdornment`.
    public struct Adornment: Codable, Hashable, Sendable {
        public var id: Swift.String
        public var order: Swift.Int
        public var slot: Servo.PromptAdornmentSlot
        public var spans: [Servo.PromptAdornmentSpan]

        public init(
            id: Swift.String,
            order: Swift.Int,
            slot: Servo.PromptAdornmentSlot,
            spans: [Servo.PromptAdornmentSpan]
        ) {
            self.id = id
            self.order = order
            self.slot = slot
            self.spans = spans
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case id
            case order
            case slot
            case spans
        }
    }

    /// The answer of a `BlockKind::Agent`.
    public struct AgentBlock: Codable, Hashable, Sendable {
        /// Its number, such as `2`.
        public var agent: Swift.String
        /// How it ended.
        public var ended: Servo.AgentState?
        /// What it is called.
        public var label: Swift.String?
        public var markdown: Swift.String
        /// Its session. Absent for one that failed before it had any.
        public var session: Servo.SessionId?
        public var tookMs: Swift.UInt64?

        public init(
            agent: Swift.String,
            ended: Servo.AgentState? = nil,
            label: Swift.String? = nil,
            markdown: Swift.String,
            session: Servo.SessionId? = nil,
            tookMs: Swift.UInt64? = nil
        ) {
            self.agent = agent
            self.ended = ended
            self.label = label
            self.markdown = markdown
            self.session = session
            self.tookMs = tookMs
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case agent
            case ended
            case label
            case markdown
            case session
            case tookMs = "took_ms"
        }
    }

    /// The session of an agent this client has open closed, and no more of its events
    /// follow. An agent that is put back to work is opened again.
    public struct AgentClosed: Codable, Hashable, Sendable {
        public var agent: Swift.String

        public init(
            agent: Swift.String
        ) {
            self.agent = agent
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case agent
        }
    }

    /// The definition an agent was started from, as it read then.
    public struct AgentDefinition: Codable, Hashable, Sendable {
        public var name: Swift.String
        /// The hash of the file's text.
        public var sha256: Servo.Sha256Hex

        public init(
            name: Swift.String,
            sha256: Servo.Sha256Hex
        ) {
            self.name = name
            self.sha256 = sha256
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case name
            case sha256
        }
    }

    /// What an agent is and how far it has come.
    public struct AgentInfo: Codable, Hashable, Sendable {
        /// What it is doing now, in a few words.
        public var activity: Swift.String?
        /// The branch its worktree is on, when it has one.
        public var branch: Swift.String?
        /// Millionths of a US dollar, by it and everything below it. Absent when a
        /// model it asked has no known price.
        public var costMicros: Swift.UInt64?
        /// The definition it was started from.
        public var definition: Swift.String?
        /// How far below the top session it is.
        public var depth: Swift.Int
        /// The effort it was started with, when one was named.
        public var effort: Servo.ReasoningEffort?
        /// When it last ended, in milliseconds since the Unix epoch.
        public var endedAtMs: Swift.UInt64?
        /// Whether the sandbox holds it to that. Always `true` unless `read_only`.
        public var enforced: Swift.Bool
        /// How the asking session names it: `3`, or `3.1` for an agent agent 3 started.
        public var id: Swift.String
        /// The short name listings show.
        public var label: Swift.String
        /// Its own limits.
        public var limits: Servo.SpendLimits?
        /// Its model, as `provider/model`, once it has a session.
        public var model: Swift.String?
        /// Whether it was started without write access to the project.
        public var readOnly: Swift.Bool
        /// Why it failed, was limited, or was stopped, when there is a reason to give.
        public var reason: Swift.String?
        /// Model requests, by it and everything below it.
        public var requests: Swift.UInt64
        /// Its session, once it has one.
        public var sessionId: Servo.SessionId?
        /// When it was started, in milliseconds since the Unix epoch.
        public var startedAtMs: Swift.UInt64
        public var state: Servo.AgentState
        /// What it was last told to do.
        public var task: Swift.String
        /// Input and output tokens, by it and everything below it.
        public var tokens: Swift.UInt64

        public init(
            activity: Swift.String? = nil,
            branch: Swift.String? = nil,
            costMicros: Swift.UInt64? = nil,
            definition: Swift.String? = nil,
            depth: Swift.Int,
            effort: Servo.ReasoningEffort? = nil,
            endedAtMs: Swift.UInt64? = nil,
            enforced: Swift.Bool,
            id: Swift.String,
            label: Swift.String,
            limits: Servo.SpendLimits? = nil,
            model: Swift.String? = nil,
            readOnly: Swift.Bool,
            reason: Swift.String? = nil,
            requests: Swift.UInt64,
            sessionId: Servo.SessionId? = nil,
            startedAtMs: Swift.UInt64,
            state: Servo.AgentState,
            task: Swift.String,
            tokens: Swift.UInt64
        ) {
            self.activity = activity
            self.branch = branch
            self.costMicros = costMicros
            self.definition = definition
            self.depth = depth
            self.effort = effort
            self.endedAtMs = endedAtMs
            self.enforced = enforced
            self.id = id
            self.label = label
            self.limits = limits
            self.model = model
            self.readOnly = readOnly
            self.reason = reason
            self.requests = requests
            self.sessionId = sessionId
            self.startedAtMs = startedAtMs
            self.state = state
            self.task = task
            self.tokens = tokens
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case activity
            case branch
            case costMicros = "cost_micros"
            case definition
            case depth
            case effort
            case endedAtMs = "ended_at_ms"
            case enforced
            case id
            case label
            case limits
            case model
            case readOnly = "read_only"
            case reason
            case requests
            case sessionId = "session_id"
            case startedAtMs = "started_at_ms"
            case state
            case task
            case tokens
        }
    }

    /// How many agents of a tree are working and how many wait for a slot.
    public struct AgentLoad: Codable, Hashable, Sendable {
        /// Agents waiting for a slot.
        public var queued: Swift.Int
        /// Agents that have started and not ended, across the whole tree.
        public var running: Swift.Int

        public init(
            queued: Swift.Int,
            running: Swift.Int
        ) {
            self.queued = queued
            self.running = running
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case queued
            case running
        }
    }

    /// What a message to an agent did.
    public enum AgentSent: RawRepresentable, Codable, Hashable, Sendable {
        /// It was waiting for a slot, and the message joined its task.
        case queued
        /// It is working, and reads the message before its next model request.
        case delivered
        /// It had ended, and works again.
        case continued
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "queued": self = .queued
            case "delivered": self = .delivered
            case "continued": self = .continued
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .queued: "queued"
            case .delivered: "delivered"
            case .continued: "continued"
            case .newer(let word): word
            }
        }
    }

    /// Where an agent is in its life.
    public enum AgentState: RawRepresentable, Codable, Hashable, Sendable {
        /// Waiting for a slot.
        case queued
        /// Working, or waiting on work of its own.
        case running
        /// Its last turn completed and nothing below it is live or unread.
        case finished
        /// A turn ended on an error, or it could not be started.
        case failed
        /// A limit stopped it.
        case limited
        /// Its parent or the owner stopped it.
        case stopped
        /// Servo exited while it worked.
        case interrupted
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "queued": self = .queued
            case "running": self = .running
            case "finished": self = .finished
            case "failed": self = .failed
            case "limited": self = .limited
            case "stopped": self = .stopped
            case "interrupted": self = .interrupted
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .queued: "queued"
            case .running: "running"
            case .finished: "finished"
            case .failed: "failed"
            case .limited: "limited"
            case .stopped: "stopped"
            case .interrupted: "interrupted"
            case .newer(let word): word
            }
        }
    }

    public struct AgentText: Codable, Hashable, Sendable {
        public var agent: Servo.DefinedAgent
        /// Of the file as it was read, for `WriteAgent` and `DeleteAgent`.
        public var hash: Servo.Sha256Hex
        /// What it is told, as Markdown.
        public var instructions: Swift.String

        public init(
            agent: Servo.DefinedAgent,
            hash: Servo.Sha256Hex,
            instructions: Swift.String
        ) {
            self.agent = agent
            self.hash = hash
            self.instructions = instructions
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case agent
            case hash
            case instructions
        }
    }

    /// What a message to an agent did.
    public struct AgentTold: Codable, Hashable, Sendable {
        public var delivery: Servo.AgentSent

        public init(
            delivery: Servo.AgentSent
        ) {
            self.delivery = delivery
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case delivery
        }
    }

    /// The git worktree an agent works in.
    public struct AgentWorktree: Codable, Hashable, Sendable {
        /// The source's `HEAD`, when `start` is a commit Servo made of the changes the
        /// source had not committed. Absent when the agent started at `HEAD`.
        public var base: Swift.String?
        /// The branch it is on. Servo removes a branch by this name and never by its
        /// shape, so one the owner made is left alone.
        public var branch: Swift.String
        /// The checkout it was made from, as an absolute path to its root.
        public var source: Swift.String
        /// The commit its work starts after.
        public var start: Swift.String

        public init(
            base: Swift.String? = nil,
            branch: Swift.String,
            source: Swift.String,
            start: Swift.String
        ) {
            self.base = base
            self.branch = branch
            self.source = source
            self.start = start
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case base
            case branch
            case source
            case start
        }
    }

    public struct AgentWritten: Codable, Hashable, Sendable {
        /// Of the file as it is now.
        public var hash: Servo.Sha256Hex
        public var path: Swift.String

        public init(
            hash: Servo.Sha256Hex,
            path: Swift.String
        ) {
            self.hash = hash
            self.path = path
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case hash
            case path
        }
    }

    /// The agents of the session.
    public struct AgentsState: Codable, Hashable, Sendable {
        /// Every agent below the session, ended ones too, each one's own right after it.
        public var list: [Servo.AgentInfo]
        /// How busy the tree the session belongs to is.
        public var load: Servo.AgentLoad

        public init(
            list: [Servo.AgentInfo],
            load: Servo.AgentLoad
        ) {
            self.list = list
            self.load = load
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case list
            case load
        }
    }

    /// Why a line was let run.
    public struct Allowance: Codable, Hashable, Sendable {
        public var by: Servo.AllowedBy
        /// The glob that covers it, for an entry or an answer for the session.
        public var entry: Swift.String?
        /// The mode the line was held against.
        public var mode: Servo.PermissionMode?
        /// The file that holds the entry or sets the mode, or `-c`.
        public var source: Swift.String?

        public init(
            by: Servo.AllowedBy,
            entry: Swift.String? = nil,
            mode: Servo.PermissionMode? = nil,
            source: Swift.String? = nil
        ) {
            self.by = by
            self.entry = entry
            self.mode = mode
            self.source = source
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case by
            case entry
            case mode
            case source
        }
    }

    /// What let a line run.
    ///
    /// A line can hold commands that ran for different reasons. The last of these that holds for
    /// one of them is what let the line run, since the ones before it would not have been enough.
    public enum AllowedBy: RawRepresentable, Codable, Hashable, Sendable {
        /// It only reads, or changes nothing but the session.
        case readOnly
        /// An `allow` entry in config covers it.
        case entry
        /// The owner allowed it for the session.
        case session
        /// No entry decides it, and the mode lets it run.
        case mode
        /// It only edits the project's own files, and the edit can be undone.
        case projectEdit
        /// The reviewer of the mode `auto` let it run.
        case reviewer
        /// The owner was asked, and said yes.
        case owner
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "read_only": self = .readOnly
            case "entry": self = .entry
            case "session": self = .session
            case "mode": self = .mode
            case "project_edit": self = .projectEdit
            case "reviewer": self = .reviewer
            case "owner": self = .owner
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .readOnly: "read_only"
            case .entry: "entry"
            case .session: "session"
            case .mode: "mode"
            case .projectEdit: "project_edit"
            case .reviewer: "reviewer"
            case .owner: "owner"
            case .newer(let word): word
            }
        }
    }

    /// Answer the one request it names. A request that is not pending is refused.
    public enum Answer: Codable, Hashable, Sendable {
        case approvalId(ApprovalId)
        case questionId(QuestionId)
        /// `PermissionAnswer::Always` is a request here: the host writes the entries to
        /// the owner's config before it answers. One it cannot write is allowed for the
        /// session only, and a `WarnParams` says why.
        case answer(Answer)
        /// The owner's answer to a grant request.
        case decision(Decision)
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        public struct ApprovalId: Codable, Hashable, Sendable {
            public var approvalId: Servo.ApprovalId
            public var decision: Servo.ApprovalDecision

            public init(
                approvalId: Servo.ApprovalId,
                decision: Servo.ApprovalDecision
            ) {
                self.approvalId = approvalId
                self.decision = decision
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case approvalId = "approval_id"
                case decision
            }
        }

        public struct QuestionId: Codable, Hashable, Sendable {
            public var questionId: Servo.QuestionId
            public var reply: Servo.QuestionReply

            public init(
                questionId: Servo.QuestionId,
                reply: Servo.QuestionReply
            ) {
                self.questionId = questionId
                self.reply = reply
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case questionId = "question_id"
                case reply
            }
        }

        /// `PermissionAnswer::Always` is a request here: the host writes the entries to
        /// the owner's config before it answers. One it cannot write is allowed for the
        /// session only, and a `WarnParams` says why.
        public struct Answer: Codable, Hashable, Sendable {
            public var answer: Servo.PermissionAnswer
            public var permissionId: Servo.PermissionId

            public init(
                answer: Servo.PermissionAnswer,
                permissionId: Servo.PermissionId
            ) {
                self.answer = answer
                self.permissionId = permissionId
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case answer
                case permissionId = "permission_id"
            }
        }

        /// The owner's answer to a grant request.
        public struct Decision: Codable, Hashable, Sendable {
            public var decision: Servo.GrantDecision
            public var grantId: Servo.GrantId

            public init(
                decision: Servo.GrantDecision,
                grantId: Servo.GrantId
            ) {
                self.decision = decision
                self.grantId = grantId
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case decision
                case grantId = "grant_id"
            }
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case approvalId = "approval_id"
            case questionId = "question_id"
            case answer
            case decision
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            if box.contains(.approvalId) {
                self = .approvalId(try ApprovalId(from: decoder))
            } else if box.contains(.questionId) {
                self = .questionId(try QuestionId(from: decoder))
            } else if box.contains(.answer) {
                self = .answer(try Answer(from: decoder))
            } else if box.contains(.decision) {
                self = .decision(try Decision(from: decoder))
            } else {
                self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .approvalId(let it):
                try it.encode(to: encoder)
            case .questionId(let it):
                try it.encode(to: encoder)
            case .answer(let it):
                try it.encode(to: encoder)
            case .decision(let it):
                try it.encode(to: encoder)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// One reason an answer does not fit its schema.
    public struct AnswerError: Codable, Hashable, Sendable {
        public var message: Swift.String
        /// Where in the answer, as a JSON Pointer. Empty for the whole of it.
        public var path: Swift.String

        public init(
            message: Swift.String,
            path: Swift.String
        ) {
            self.message = message
            self.path = path
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case message
            case path
        }
    }

    /// The checked answer of a run: its value, or why it does not fit.
    public struct AnswerResult: Codable, Hashable, Sendable {
        /// What the model said instead, when it does not fit: empty when it said nothing.
        public var answer: Swift.String?
        /// Why it does not fit.
        public var errors: [Servo.AnswerError]
        /// Whether the answer fits the schema.
        public var valid: Swift.Bool
        /// The answer, when it fits. An answer of `null` is one too.
        public var value: JSONValue?

        public init(
            answer: Swift.String? = nil,
            errors: [Servo.AnswerError] = [],
            valid: Swift.Bool,
            value: JSONValue? = nil
        ) {
            self.answer = answer
            self.errors = errors
            self.valid = valid
            self.value = value
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case answer
            case errors
            case valid
            case value
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            answer = try box.decodeIfPresent(Swift.String.self, forKey: .answer)
            errors = try box.decodeIfPresent([Servo.AnswerError].self, forKey: .errors) ?? []
            valid = try box.decode(Swift.Bool.self, forKey: .valid)
            value = try box.decodeIfPresent(JSONValue.self, forKey: .value)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(answer, forKey: .answer)
            if errors != [] { try box.encode(errors, forKey: .errors) }
            try box.encode(valid, forKey: .valid)
            try box.encodeIfPresent(value, forKey: .value)
        }
    }

    /// Replies to what opening a session needed.
    public struct Answers: Codable, Hashable, Sendable {
        /// Whether to end a host that is too old to talk to.
        public var stopOld: Swift.Bool
        public var trust: Servo.TrustAnswer?

        public init(
            stopOld: Swift.Bool = false,
            trust: Servo.TrustAnswer? = nil
        ) {
            self.stopOld = stopOld
            self.trust = trust
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case stopOld = "stop_old"
            case trust
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            stopOld = try box.decodeIfPresent(Swift.Bool.self, forKey: .stopOld) ?? false
            trust = try box.decodeIfPresent(Servo.TrustAnswer.self, forKey: .trust)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if stopOld != false { try box.encode(stopOld, forKey: .stopOld) }
            try box.encodeIfPresent(trust, forKey: .trust)
        }
    }

    /// Which app it is.
    public struct App: Codable, Hashable, Sendable {
        public var name: Swift.String
        public var version: Swift.String

        public init(
            name: Swift.String,
            version: Swift.String
        ) {
            self.name = name
            self.version = version
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case name
            case version
        }
    }

    /// The settings under `app` in the owner's config.
    public struct AppSettings: Codable, Hashable, Sendable {
        /// How much of a command shows by itself.
        public var bashVerbosity: Servo.CommandLevel
        /// Whether finished work folds.
        public var transcriptVerbosity: Servo.TranscriptVerbosity

        public init(
            bashVerbosity: Servo.CommandLevel,
            transcriptVerbosity: Servo.TranscriptVerbosity
        ) {
            self.bashVerbosity = bashVerbosity
            self.transcriptVerbosity = transcriptVerbosity
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case bashVerbosity = "bash_verbosity"
            case transcriptVerbosity = "transcript_verbosity"
        }
    }

    /// Have a config that was just changed apply, when the work that is running ends at the
    /// latest.
    public struct Apply: Codable, Hashable, Sendable {

        public init() {}
    }

    /// Who decided: the person asked, or the standing headless policy.
    public enum ApprovalBy: RawRepresentable, Codable, Hashable, Sendable {
        /// Who decided: the person asked, or the standing headless policy.
        case user
        /// Who decided: the person asked, or the standing headless policy.
        case policy
        /// Who decided: the person asked, or the standing headless policy.
        case hook
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "user": self = .user
            case "policy": self = .policy
            case "hook": self = .hook
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .user: "user"
            case .policy: "policy"
            case .hook: "hook"
            case .newer(let word): word
            }
        }
    }

    public enum ApprovalDecision: RawRepresentable, Codable, Hashable, Sendable {
        /// Rerun once with the offered capabilities.
        case allowOnce
        /// Rerun once with no sandbox.
        case allowUnsandboxed
        /// Do not rerun.
        case deny
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "allow_once": self = .allowOnce
            case "allow_unsandboxed": self = .allowUnsandboxed
            case "deny": self = .deny
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .allowOnce: "allow_once"
            case .allowUnsandboxed: "allow_unsandboxed"
            case .deny: "deny"
            case .newer(let word): word
            }
        }
    }

    /// Identifies one approval request, so an answer applies to that request
    /// and no other.
    public struct ApprovalId: RawRepresentable, Codable, Hashable, Sendable {
        public var rawValue: Swift.String

        public init(rawValue: Swift.String) {
            self.rawValue = rawValue
        }
    }

    /// How a session with nobody to ask answers a request.
    public enum ApprovalPolicy: RawRepresentable, Codable, Hashable, Sendable {
        /// Refuse every request.
        case never
        /// Grant the narrow capabilities when they are on offer. Never unsandboxed.
        case always
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "never": self = .never
            case "always": self = .always
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .never: "never"
            case .always: "always"
            case .newer(let word): word
            }
        }
    }

    /// Who answers a session's approval requests.
    public struct ApprovalReport: Codable, Hashable, Sendable {
        /// Whether a person is asked. When not, `headless` answers.
        public var asks: Swift.Bool
        /// The policy for runs with nobody to ask, child sessions included.
        public var headless: Servo.ApprovalPolicy
        /// Hosts a headless `always` may grant network access to. Empty means no
        /// host is auto-granted.
        public var hosts: [Swift.String]
        /// Absolute folders a headless `always` may grant writes under. Empty
        /// means no write is auto-granted.
        public var roots: [Swift.String]

        public init(
            asks: Swift.Bool,
            headless: Servo.ApprovalPolicy,
            hosts: [Swift.String],
            roots: [Swift.String]
        ) {
            self.asks = asks
            self.headless = headless
            self.hosts = hosts
            self.roots = roots
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case asks
            case headless
            case hosts
            case roots
        }
    }

    /// Archive a session with its agents, or bring it back. One that runs cannot be archived, and
    /// going on in one brings it back.
    public struct ArchiveSession: Codable, Hashable, Sendable {
        public var archived: Swift.Bool
        public var id: Servo.SessionId

        public init(
            archived: Swift.Bool,
            id: Servo.SessionId
        ) {
            self.archived = archived
            self.id = id
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case archived
            case id
        }
    }

    /// Show something apart from the conversation until the person closes it.
    ///
    /// It comes once with neither `text` nor `error`, while the answer is out, and
    /// again with one of them.
    public struct Aside: Codable, Hashable, Sendable {
        public var asideId: Swift.UInt64
        public var error: Swift.String?
        public var text: Swift.String?
        public var title: Swift.String

        public init(
            asideId: Swift.UInt64,
            error: Swift.String? = nil,
            text: Swift.String? = nil,
            title: Swift.String
        ) {
            self.asideId = asideId
            self.error = error
            self.text = text
            self.title = title
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case asideId = "aside_id"
            case error
            case text
            case title
        }
    }

    /// Ask something on a page that is `ShowPage::open`.
    public struct AskOnPage: Codable, Hashable, Sendable {
        public var pageId: Swift.UInt64
        /// Whether `PreviewAnswer` has something for what is typed.
        public var previews: Swift.Bool
        public var question: Servo.PageQuestion

        public init(
            pageId: Swift.UInt64,
            previews: Swift.Bool = false,
            question: Servo.PageQuestion
        ) {
            self.pageId = pageId
            self.previews = previews
            self.question = question
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case pageId = "page_id"
            case previews
            case question
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            pageId = try box.decode(Swift.UInt64.self, forKey: .pageId)
            previews = try box.decodeIfPresent(Swift.Bool.self, forKey: .previews) ?? false
            question = try box.decode(Servo.PageQuestion.self, forKey: .question)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(pageId, forKey: .pageId)
            if previews != false { try box.encode(previews, forKey: .previews) }
            try box.encode(question, forKey: .question)
        }
    }

    /// The parameters of `METHOD_UI_ASK`.
    public struct AskParams: Codable, Hashable, Sendable {
        public var question: Swift.String
        public var sessionId: Servo.SessionId

        public init(
            question: Swift.String,
            sessionId: Servo.SessionId
        ) {
            self.question = question
            self.sessionId = sessionId
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case question
            case sessionId = "session_id"
        }
    }

    /// The result of `METHOD_UI_ASK`.
    public struct AskResult: Codable, Hashable, Sendable {
        public var answer: Swift.String

        public init(
            answer: Swift.String
        ) {
            self.answer = answer
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case answer
        }
    }

    /// The agent a permission question comes from.
    public struct AskingAgent: Codable, Hashable, Sendable {
        /// The folder the line runs in, as the one any link leads to.
        public var dir: Swift.String?
        /// Its number as the session that records the question calls it, such as `2`, or
        /// `2.1` for an agent of that one.
        public var id: Swift.String
        /// What it is called: a name and never a sentence, since a model chose it.
        public var label: Swift.String

        public init(
            dir: Swift.String? = nil,
            id: Swift.String,
            label: Swift.String
        ) {
            self.dir = dir
            self.id = id
            self.label = label
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case dir
            case id
            case label
        }
    }

    /// The named shell a line in a permission question runs in. A variable an earlier
    /// command left there can change what the line does, so the question names them.
    /// Their values are not said, since they can be secrets.
    public struct AskingShell: Codable, Hashable, Sendable {
        /// The variables its earlier commands changed or removed.
        public var changed: [Swift.String]
        /// The folder the line runs in.
        public var dir: Swift.String
        public var name: Swift.String

        public init(
            changed: [Swift.String] = [],
            dir: Swift.String,
            name: Swift.String
        ) {
            self.changed = changed
            self.dir = dir
            self.name = name
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case changed
            case dir
            case name
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            changed = try box.decodeIfPresent([Swift.String].self, forKey: .changed) ?? []
            dir = try box.decode(Swift.String.self, forKey: .dir)
            name = try box.decode(Swift.String.self, forKey: .name)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if changed != [] { try box.encode(changed, forKey: .changed) }
            try box.encode(dir, forKey: .dir)
            try box.encode(name, forKey: .name)
        }
    }

    /// One ordered piece of an assistant message.
    ///
    /// The order is the provider's: a reasoning block may follow or precede text,
    /// and a tool call sits where the provider emitted it. Each block carries the
    /// provider metadata its dialect needs to return it on a later request.
    public enum AssistantBlock: Codable, Hashable, Sendable {
        case text(Servo.TextBlock)
        case reasoning(Servo.ReasoningBlock)
        case toolCall(Servo.ToolCall)
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        private enum CodingKeys: Swift.String, CodingKey {
            case type
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            switch try box.decode(Swift.String.self, forKey: .type) {
            case "text": self = .text(try Servo.TextBlock(from: decoder))
            case "reasoning": self = .reasoning(try Servo.ReasoningBlock(from: decoder))
            case "tool_call": self = .toolCall(try Servo.ToolCall(from: decoder))
            default: self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .text(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("text", forKey: .type)
                try it.encode(to: encoder)
            case .reasoning(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("reasoning", forKey: .type)
                try it.encode(to: encoder)
            case .toolCall(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("tool_call", forKey: .type)
                try it.encode(to: encoder)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// Upload a file for a message that is sent later.
    public struct Attach: Codable, Hashable, Sendable {
        /// Base64 of the file.
        public var dataB64: Swift.String
        public var name: Swift.String

        public init(
            dataB64: Swift.String,
            name: Swift.String
        ) {
            self.dataB64 = dataB64
            self.name = name
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case dataB64 = "data_b64"
            case name
        }
    }

    /// A file that was sent with a message.
    public struct AttachedFile: Codable, Hashable, Sendable {
        /// Where its bytes are kept.
        public var blob: Servo.BlobRef
        public var mediaType: Swift.String
        public var name: Swift.String?

        public init(
            blob: Servo.BlobRef,
            mediaType: Swift.String,
            name: Swift.String? = nil
        ) {
            self.blob = blob
            self.mediaType = mediaType
            self.name = name
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case blob
            case mediaType = "media_type"
            case name
        }
    }

    /// Names a file a client uploaded and has not sent yet.
    public struct AttachmentId: RawRepresentable, Codable, Hashable, Sendable {
        public var rawValue: Swift.String

        public init(rawValue: Swift.String) {
            self.rawValue = rawValue
        }
    }

    /// What a session is a run of, when an automation started it.
    public struct AutomationRun: Codable, Hashable, Sendable {
        /// The `id` of the item that started it. Absent for one that a time or a person started.
        public var item: Swift.String?
        public var name: Swift.String
        /// What kind of thing started it, in words that go on from "it was started by", such as
        /// `a failed check on GitHub`.
        public var trigger: Swift.String?

        public init(
            item: Swift.String? = nil,
            name: Swift.String,
            trigger: Swift.String? = nil
        ) {
            self.item = item
            self.name = name
            self.trigger = trigger
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case item
            case name
            case trigger
        }
    }

    /// A stretch of a file.
    public struct BlobPart: Codable, Hashable, Sendable {
        /// How many bytes the whole file has.
        public var bytes: Swift.UInt64
        /// Base64 of this part alone.
        public var dataB64: Swift.String
        /// Where the rest starts. Absent at the end.
        public var next: Swift.UInt64?

        public init(
            bytes: Swift.UInt64,
            dataB64: Swift.String,
            next: Swift.UInt64? = nil
        ) {
            self.bytes = bytes
            self.dataB64 = dataB64
            self.next = next
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case bytes
            case dataB64 = "data_b64"
            case next
        }
    }

    /// Content address of a blob. The store writes each blob once, under its own
    /// hash, so a reference resolves for as long as the session directory exists.
    public struct BlobRef: RawRepresentable, Codable, Hashable, Sendable {
        public var rawValue: Swift.String

        public init(rawValue: Swift.String) {
            self.rawValue = rawValue
        }
    }

    /// One thing in the conversation.
    public struct Block: Codable, Hashable, Sendable {
        /// When it began, as the log has it.
        public var at: Swift.String?
        /// What it adds to the line that stands for folded blocks.
        public var counts: Servo.Counts?
        /// Whether it may be folded together with its neighbors that say so too.
        public var folds: Swift.Bool
        public var id: Servo.BlockId
        /// Where it stands. It never changes, and numbers can have gaps.
        public var order: Swift.UInt64
        /// The events of the log that it was made from.
        public var seq: Servo.Seqs?
        public var state: Servo.BlockState
        /// A plain line that says what it is, for a surface that does not know its kind.
        public var text: Swift.String
        /// The turn it is part of. Absent for what happened between turns.
        public var turn: Servo.TurnId?
        /// What it is, with what only that has.
        public var content: Content

        public enum Content: Codable, Hashable, Sendable {
            /// What the owner sent.
            case user(Servo.UserBlock)
            /// What came from somewhere else, such as an issue. It is not the owner speaking.
            case outside(Servo.OutsideBlock)
            /// A skill that the model loaded.
            case skill(Servo.SkillBlock)
            case reply(Servo.ReplyBlock)
            case thought(Servo.ThoughtBlock)
            /// A command that the model ran.
            case command(Servo.CommandBlock)
            /// A command that the owner ran with `!`.
            case shell(Servo.CommandBlock)
            /// What an agent answered.
            case agent(Servo.AgentBlock)
            /// What a hook had the model read.
            case hook(Servo.HookBlock)
            case question(Servo.QuestionBlock)
            case permission(Servo.PermissionBlock)
            /// A question about a command that the sandbox stopped.
            case sandbox(Servo.SandboxBlock)
            /// A question whether a job may listen on a port of this computer.
            case grant(Servo.GrantBlock)
            case note(Servo.NoteBlock)
            case warning(Servo.WarningBlock)
            case failure(Servo.FailureBlock)
            case turnEnd(Servo.TurnEndBlock)
            /// A kind that this build does not know. `Block::text` says what it is.
            case unknown
            /// A form that is newer than this app, as it was sent.
            case newer(JSONValue)

            private enum CodingKeys: Swift.String, CodingKey {
                case kind
            }

            public init(from decoder: any Decoder) throws {
                let box = try decoder.container(keyedBy: CodingKeys.self)
                switch try box.decode(Swift.String.self, forKey: .kind) {
                case "user": self = .user(try Servo.UserBlock(from: decoder))
                case "outside": self = .outside(try Servo.OutsideBlock(from: decoder))
                case "skill": self = .skill(try Servo.SkillBlock(from: decoder))
                case "reply": self = .reply(try Servo.ReplyBlock(from: decoder))
                case "thought": self = .thought(try Servo.ThoughtBlock(from: decoder))
                case "command": self = .command(try Servo.CommandBlock(from: decoder))
                case "shell": self = .shell(try Servo.CommandBlock(from: decoder))
                case "agent": self = .agent(try Servo.AgentBlock(from: decoder))
                case "hook": self = .hook(try Servo.HookBlock(from: decoder))
                case "question": self = .question(try Servo.QuestionBlock(from: decoder))
                case "permission": self = .permission(try Servo.PermissionBlock(from: decoder))
                case "sandbox": self = .sandbox(try Servo.SandboxBlock(from: decoder))
                case "grant": self = .grant(try Servo.GrantBlock(from: decoder))
                case "note": self = .note(try Servo.NoteBlock(from: decoder))
                case "warning": self = .warning(try Servo.WarningBlock(from: decoder))
                case "failure": self = .failure(try Servo.FailureBlock(from: decoder))
                case "turn_end": self = .turnEnd(try Servo.TurnEndBlock(from: decoder))
                case "unknown": self = .unknown
                default: self = .newer(try JSONValue(from: decoder))
                }
            }

            public func encode(to encoder: any Encoder) throws {
                switch self {
                case .user(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("user", forKey: .kind)
                    try it.encode(to: encoder)
                case .outside(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("outside", forKey: .kind)
                    try it.encode(to: encoder)
                case .skill(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("skill", forKey: .kind)
                    try it.encode(to: encoder)
                case .reply(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("reply", forKey: .kind)
                    try it.encode(to: encoder)
                case .thought(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("thought", forKey: .kind)
                    try it.encode(to: encoder)
                case .command(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("command", forKey: .kind)
                    try it.encode(to: encoder)
                case .shell(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("shell", forKey: .kind)
                    try it.encode(to: encoder)
                case .agent(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("agent", forKey: .kind)
                    try it.encode(to: encoder)
                case .hook(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("hook", forKey: .kind)
                    try it.encode(to: encoder)
                case .question(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("question", forKey: .kind)
                    try it.encode(to: encoder)
                case .permission(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("permission", forKey: .kind)
                    try it.encode(to: encoder)
                case .sandbox(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("sandbox", forKey: .kind)
                    try it.encode(to: encoder)
                case .grant(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("grant", forKey: .kind)
                    try it.encode(to: encoder)
                case .note(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("note", forKey: .kind)
                    try it.encode(to: encoder)
                case .warning(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("warning", forKey: .kind)
                    try it.encode(to: encoder)
                case .failure(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("failure", forKey: .kind)
                    try it.encode(to: encoder)
                case .turnEnd(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("turn_end", forKey: .kind)
                    try it.encode(to: encoder)
                case .unknown:
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("unknown", forKey: .kind)
                case .newer(let it):
                    try it.encode(to: encoder)
                }
            }
        }

        public init(
            at: Swift.String? = nil,
            counts: Servo.Counts? = nil,
            folds: Swift.Bool = false,
            id: Servo.BlockId,
            order: Swift.UInt64,
            seq: Servo.Seqs? = nil,
            state: Servo.BlockState,
            text: Swift.String,
            turn: Servo.TurnId? = nil,
            content: Content
        ) {
            self.at = at
            self.counts = counts
            self.folds = folds
            self.id = id
            self.order = order
            self.seq = seq
            self.state = state
            self.text = text
            self.turn = turn
            self.content = content
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case at
            case counts
            case folds
            case id
            case order
            case seq
            case state
            case text
            case turn
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            at = try box.decodeIfPresent(Swift.String.self, forKey: .at)
            counts = try box.decodeIfPresent(Servo.Counts.self, forKey: .counts)
            folds = try box.decodeIfPresent(Swift.Bool.self, forKey: .folds) ?? false
            id = try box.decode(Servo.BlockId.self, forKey: .id)
            order = try box.decode(Swift.UInt64.self, forKey: .order)
            seq = try box.decodeIfPresent(Servo.Seqs.self, forKey: .seq)
            state = try box.decode(Servo.BlockState.self, forKey: .state)
            text = try box.decode(Swift.String.self, forKey: .text)
            turn = try box.decodeIfPresent(Servo.TurnId.self, forKey: .turn)
            content = try Content(from: decoder)
        }

        public func encode(to encoder: any Encoder) throws {
            try content.encode(to: encoder)
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(at, forKey: .at)
            try box.encodeIfPresent(counts, forKey: .counts)
            if folds != false { try box.encode(folds, forKey: .folds) }
            try box.encode(id, forKey: .id)
            try box.encode(order, forKey: .order)
            try box.encodeIfPresent(seq, forKey: .seq)
            try box.encode(state, forKey: .state)
            try box.encode(text, forKey: .text)
            try box.encodeIfPresent(turn, forKey: .turn)
        }
    }

    /// Which block it is: the seq of the event that starts it and its place, as <seq>.<place>
    public struct BlockId: RawRepresentable, Codable, Hashable, Sendable {
        public var rawValue: Swift.String

        public init(rawValue: Swift.String) {
            self.rawValue = rawValue
        }
    }

    /// Blocks that follow each other, oldest first.
    public struct BlockPage: Codable, Hashable, Sendable {
        public var blocks: [Servo.Block]
        /// Whether there are blocks after these.
        public var newer: Swift.Bool
        /// Whether there are blocks before these.
        public var older: Swift.Bool

        public init(
            blocks: [Servo.Block],
            newer: Swift.Bool = false,
            older: Swift.Bool = false
        ) {
            self.blocks = blocks
            self.newer = newer
            self.older = older
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case blocks
            case newer
            case older
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            blocks = try box.decode([Servo.Block].self, forKey: .blocks)
            newer = try box.decodeIfPresent(Swift.Bool.self, forKey: .newer) ?? false
            older = try box.decodeIfPresent(Swift.Bool.self, forKey: .older) ?? false
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(blocks, forKey: .blocks)
            if newer != false { try box.encode(newer, forKey: .newer) }
            if older != false { try box.encode(older, forKey: .older) }
        }
    }

    /// The part of a block that something is added to.
    public enum BlockPart: RawRepresentable, Codable, Hashable, Sendable {
        /// `markdown` of a reply or a thought.
        case markdown
        /// `command` of a command.
        case command
        /// `output.end` of a command, which `CommandOutput::bytes` counts too.
        case output
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "markdown": self = .markdown
            case "command": self = .command
            case "output": self = .output
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .markdown: "markdown"
            case .command: "command"
            case .output: "output"
            case .newer(let word): word
            }
        }
    }

    public enum BlockState: RawRepresentable, Codable, Hashable, Sendable {
        case done
        /// It is being written, runs, or waits for an answer.
        case live
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "done": self = .done
            case "live": self = .live
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .done: "done"
            case .live: "live"
            case .newer(let word): word
            }
        }
    }

    /// A branch's pull request.
    public struct BranchPull: Codable, Hashable, Sendable {
        public var branch: Swift.String
        public var number: Swift.UInt64
        public var state: Servo.PullState
        /// On one line. Whoever opened the pull request wrote it.
        public var title: Swift.String
        /// The page of it at the host of the repository.
        public var url: Swift.String

        public init(
            branch: Swift.String,
            number: Swift.UInt64,
            state: Servo.PullState,
            title: Swift.String,
            url: Swift.String
        ) {
            self.branch = branch
            self.number = number
            self.state = state
            self.title = title
            self.url = url
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case branch
            case number
            case state
            case title
            case url
        }
    }

    /// The pull requests of a project's branches, as they were at most 5 minutes ago.
    public struct BranchPulls: Codable, Hashable, Sendable {
        /// The newest one of each branch, by the name of the branch.
        public var pulls: [Servo.BranchPull]
        /// What went wrong, when `why` is `failed`.
        public var reason: Swift.String?
        /// `owner/name`, once the project is known to have a repository on GitHub.
        public var repository: Swift.String?
        /// Why there are none to show, when that is not because there are none.
        public var why: Servo.NoPulls?

        public init(
            pulls: [Servo.BranchPull],
            reason: Swift.String? = nil,
            repository: Swift.String? = nil,
            why: Servo.NoPulls? = nil
        ) {
            self.pulls = pulls
            self.reason = reason
            self.repository = repository
            self.why = why
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case pulls
            case reason
            case repository
            case why
        }
    }

    /// What a `PageContent::Browser` lists.
    ///
    /// Rows are named by their place in `rows` everywhere: in `BrowserRow::under`, in
    /// `BrowserRow::within`, in a link, and to `BrowserSource`.
    public struct Browser: Codable, Hashable, Sendable {
        /// What can be done on the page whatever row the person is on.
        public var actions: [Servo.PageAction]
        /// Whether it is there only to ask on, and shows nothing itself. What was on screen
        /// before stays around what is asked.
        public var bare: Swift.Bool
        /// What the cells of a row are, in order.
        public var columns: [Servo.BrowserColumn]
        /// What the page says while it has no rows.
        public var empty: [Servo.PagePart]
        /// What the top edge says at its right while no row is open.
        public var facts: [Servo.BrowserCell]
        /// Whether it opens with what is behind that row on the whole page. When there is no other
        /// row, there is no list to go back to either.
        public var open: Swift.Bool
        public var rows: [Servo.BrowserRow]
        /// The row the page opens on.
        public var start: Swift.Int
        /// The view the page opens on, by its place in `views`.
        public var view: Swift.Int
        /// The ways to look at the rows. The person goes from one to the next, and starts on
        /// `view`.
        public var views: [Servo.BrowserView]
        /// The workflow that the title of the page begins with, whose name is drawn in its color.
        public var workflow: Swift.String?

        public init(
            actions: [Servo.PageAction] = [],
            bare: Swift.Bool = false,
            columns: [Servo.BrowserColumn] = [],
            empty: [Servo.PagePart] = [],
            facts: [Servo.BrowserCell] = [],
            open: Swift.Bool = false,
            rows: [Servo.BrowserRow],
            start: Swift.Int = 0,
            view: Swift.Int = 0,
            views: [Servo.BrowserView],
            workflow: Swift.String? = nil
        ) {
            self.actions = actions
            self.bare = bare
            self.columns = columns
            self.empty = empty
            self.facts = facts
            self.open = open
            self.rows = rows
            self.start = start
            self.view = view
            self.views = views
            self.workflow = workflow
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case actions
            case bare
            case columns
            case empty
            case facts
            case open
            case rows
            case start
            case view
            case views
            case workflow
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            actions = try box.decodeIfPresent([Servo.PageAction].self, forKey: .actions) ?? []
            bare = try box.decodeIfPresent(Swift.Bool.self, forKey: .bare) ?? false
            columns = try box.decodeIfPresent([Servo.BrowserColumn].self, forKey: .columns) ?? []
            empty = try box.decodeIfPresent([Servo.PagePart].self, forKey: .empty) ?? []
            facts = try box.decodeIfPresent([Servo.BrowserCell].self, forKey: .facts) ?? []
            open = try box.decodeIfPresent(Swift.Bool.self, forKey: .open) ?? false
            rows = try box.decode([Servo.BrowserRow].self, forKey: .rows)
            start = try box.decodeIfPresent(Swift.Int.self, forKey: .start) ?? 0
            view = try box.decodeIfPresent(Swift.Int.self, forKey: .view) ?? 0
            views = try box.decode([Servo.BrowserView].self, forKey: .views)
            workflow = try box.decodeIfPresent(Swift.String.self, forKey: .workflow)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if actions != [] { try box.encode(actions, forKey: .actions) }
            if bare != false { try box.encode(bare, forKey: .bare) }
            if columns != [] { try box.encode(columns, forKey: .columns) }
            if empty != [] { try box.encode(empty, forKey: .empty) }
            if facts != [] { try box.encode(facts, forKey: .facts) }
            if open != false { try box.encode(open, forKey: .open) }
            try box.encode(rows, forKey: .rows)
            if start != 0 { try box.encode(start, forKey: .start) }
            if view != 0 { try box.encode(view, forKey: .view) }
            try box.encode(views, forKey: .views)
            try box.encodeIfPresent(workflow, forKey: .workflow)
        }
    }

    /// A few words in one colour.
    public struct BrowserCell: Codable, Hashable, Sendable {
        public var text: Swift.String
        public var tone: Servo.Role
        /// What the row is sorted by in this column.
        public var value: Swift.UInt64?

        public init(
            text: Swift.String = "",
            tone: Servo.Role,
            value: Swift.UInt64? = nil
        ) {
            self.text = text
            self.tone = tone
            self.value = value
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case text
            case tone
            case value
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            text = try box.decodeIfPresent(Swift.String.self, forKey: .text) ?? ""
            tone = try box.decode(Servo.Role.self, forKey: .tone)
            value = try box.decodeIfPresent(Swift.UInt64.self, forKey: .value)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if text != "" { try box.encode(text, forKey: .text) }
            try box.encode(tone, forKey: .tone)
            try box.encodeIfPresent(value, forKey: .value)
        }
    }

    /// What one cell of each row is.
    public struct BrowserColumn: Codable, Hashable, Sendable {
        public var name: Swift.String
        /// Whether a table goes without it when there is no room for all of them.
        public var optional: Swift.Bool
        /// What the rows are said to be when the person puts the highest
        /// `BrowserCell::value` of this column first, such as `Slowest`. They cannot when
        /// there is none.
        public var sorted: Swift.String?

        public init(
            name: Swift.String,
            optional: Swift.Bool = false,
            sorted: Swift.String? = nil
        ) {
            self.name = name
            self.optional = optional
            self.sorted = sorted
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case name
            case optional
            case sorted
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            name = try box.decode(Swift.String.self, forKey: .name)
            optional = try box.decodeIfPresent(Swift.Bool.self, forKey: .optional) ?? false
            sorted = try box.decodeIfPresent(Swift.String.self, forKey: .sorted)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(name, forKey: .name)
            if optional != false { try box.encode(optional, forKey: .optional) }
            try box.encodeIfPresent(sorted, forKey: .sorted)
        }
    }

    /// One row.
    public struct BrowserRow: Codable, Hashable, Sendable {
        /// What can be done to it, the most likely first.
        public var actions: [Servo.PageAction]
        /// When it was, as text beside its title.
        public var at: Swift.String
        /// One per column. What is left out is empty.
        public var cells: [Servo.BrowserCell]
        /// For a `Whole` row, what the top edge says beside the title.
        public var facts: [Servo.BrowserCell]
        /// Whether it is a thing of the past, such as a step the model is no longer sent. The
        /// text is in the background, and a line beside it joins it to the others like it.
        public var faded: Swift.Bool
        /// Whether what is behind it grows, such as the output of what still runs. It opens at
        /// the end, and stays there when it is shown anew.
        public var follow: Swift.Bool
        /// What stays the same when the page is shown anew and the row is somewhere else, and
        /// what `PageAct::rows` calls it. No two rows share one, but
        /// any number can have none.
        public var id: Swift.String
        public var kind: Servo.BrowserRowKind
        /// The sign in front of it, one cell wide.
        public var mark: Servo.BrowserCell
        /// What it is called in the path to where the person is, when `text` is not it.
        public var name: Swift.String?
        /// Whether `text` ends in a number of its own, as `Test #2` does. Its `#` is drawn dim.
        public var numbered: Swift.Bool
        /// What it says in a view with `BrowserView::other`, when that is something else.
        public var other: Swift.String?
        /// Whether what it says is in the background.
        public var quiet: Swift.Bool
        /// What there is to read of it, the details first.
        public var sheets: [Servo.Sheet]
        /// What it says, on one line.
        public var text: Swift.String
        /// What stands over the row's details, when `text` is not it.
        public var title: Swift.String?
        /// The tone of `text`, here and wherever it is a title, for a name that is known by its
        /// color.
        public var tone: Servo.Role?
        /// The `Head` or `Label` row it
        /// belongs to.
        public var under: Swift.Int?
        /// The views that list it.
        public var views: [Swift.Int]
        /// The row that is opened to see this one. Rows that are within none are what the page
        /// starts with.
        public var within: Swift.Int?

        public init(
            actions: [Servo.PageAction] = [],
            at: Swift.String = "",
            cells: [Servo.BrowserCell] = [],
            facts: [Servo.BrowserCell] = [],
            faded: Swift.Bool = false,
            follow: Swift.Bool = false,
            id: Swift.String = "",
            kind: Servo.BrowserRowKind = Servo.BrowserRowKind.item,
            mark: Servo.BrowserCell,
            name: Swift.String? = nil,
            numbered: Swift.Bool = false,
            other: Swift.String? = nil,
            quiet: Swift.Bool = false,
            sheets: [Servo.Sheet],
            text: Swift.String,
            title: Swift.String? = nil,
            tone: Servo.Role? = nil,
            under: Swift.Int? = nil,
            views: [Swift.Int],
            within: Swift.Int? = nil
        ) {
            self.actions = actions
            self.at = at
            self.cells = cells
            self.facts = facts
            self.faded = faded
            self.follow = follow
            self.id = id
            self.kind = kind
            self.mark = mark
            self.name = name
            self.numbered = numbered
            self.other = other
            self.quiet = quiet
            self.sheets = sheets
            self.text = text
            self.title = title
            self.tone = tone
            self.under = under
            self.views = views
            self.within = within
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case actions
            case at
            case cells
            case facts
            case faded
            case follow
            case id
            case kind
            case mark
            case name
            case numbered
            case other
            case quiet
            case sheets
            case text
            case title
            case tone
            case under
            case views
            case within
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            actions = try box.decodeIfPresent([Servo.PageAction].self, forKey: .actions) ?? []
            at = try box.decodeIfPresent(Swift.String.self, forKey: .at) ?? ""
            cells = try box.decodeIfPresent([Servo.BrowserCell].self, forKey: .cells) ?? []
            facts = try box.decodeIfPresent([Servo.BrowserCell].self, forKey: .facts) ?? []
            faded = try box.decodeIfPresent(Swift.Bool.self, forKey: .faded) ?? false
            follow = try box.decodeIfPresent(Swift.Bool.self, forKey: .follow) ?? false
            id = try box.decodeIfPresent(Swift.String.self, forKey: .id) ?? ""
            kind = try box.decodeIfPresent(Servo.BrowserRowKind.self, forKey: .kind) ?? Servo.BrowserRowKind.item
            mark = try box.decode(Servo.BrowserCell.self, forKey: .mark)
            name = try box.decodeIfPresent(Swift.String.self, forKey: .name)
            numbered = try box.decodeIfPresent(Swift.Bool.self, forKey: .numbered) ?? false
            other = try box.decodeIfPresent(Swift.String.self, forKey: .other)
            quiet = try box.decodeIfPresent(Swift.Bool.self, forKey: .quiet) ?? false
            sheets = try box.decode([Servo.Sheet].self, forKey: .sheets)
            text = try box.decode(Swift.String.self, forKey: .text)
            title = try box.decodeIfPresent(Swift.String.self, forKey: .title)
            tone = try box.decodeIfPresent(Servo.Role.self, forKey: .tone)
            under = try box.decodeIfPresent(Swift.Int.self, forKey: .under)
            views = try box.decode([Swift.Int].self, forKey: .views)
            within = try box.decodeIfPresent(Swift.Int.self, forKey: .within)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if actions != [] { try box.encode(actions, forKey: .actions) }
            if at != "" { try box.encode(at, forKey: .at) }
            if cells != [] { try box.encode(cells, forKey: .cells) }
            if facts != [] { try box.encode(facts, forKey: .facts) }
            if faded != false { try box.encode(faded, forKey: .faded) }
            if follow != false { try box.encode(follow, forKey: .follow) }
            if id != "" { try box.encode(id, forKey: .id) }
            if kind != Servo.BrowserRowKind.item { try box.encode(kind, forKey: .kind) }
            try box.encode(mark, forKey: .mark)
            try box.encodeIfPresent(name, forKey: .name)
            if numbered != false { try box.encode(numbered, forKey: .numbered) }
            try box.encodeIfPresent(other, forKey: .other)
            if quiet != false { try box.encode(quiet, forKey: .quiet) }
            try box.encode(sheets, forKey: .sheets)
            try box.encode(text, forKey: .text)
            try box.encodeIfPresent(title, forKey: .title)
            try box.encodeIfPresent(tone, forKey: .tone)
            try box.encodeIfPresent(under, forKey: .under)
            try box.encode(views, forKey: .views)
            try box.encodeIfPresent(within, forKey: .within)
        }
    }

    /// How a row stands in the list.
    public enum BrowserRowKind: RawRepresentable, Codable, Hashable, Sendable {
        case item
        /// It stands for everything listed with it, such as a whole session. Not counted.
        case whole
        /// The rows `under` it belong to it. Not counted.
        case head
        /// The name of the group of rows `under` it, which is there while
        /// any of them is. The person goes past it, and it is not counted.
        case label
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "item": self = .item
            case "whole": self = .whole
            case "head": self = .head
            case "label": self = .label
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .item: "item"
            case .whole: "whole"
            case .head: "head"
            case .label: "label"
            case .newer(let word): word
            }
        }
    }

    /// One way to look at the rows.
    public struct BrowserView: Codable, Hashable, Sendable {
        /// The columns it shows, by their place in `Browser::columns`. A cell that is empty
        /// takes no room unless `headings` is set.
        public var columns: [Swift.Int]
        /// Whether the columns stand under their names, each as wide as its widest cell.
        public var headings: Swift.Bool
        public var name: Swift.String
        /// Whether a row says its `BrowserRow::other` text here.
        public var other: Swift.Bool
        /// What the text of the rows is under, when they are a table that has the whole page.
        /// The cells then begin where their headings do, and what is behind a row takes the place
        /// of the table when the row is opened.
        public var table: Swift.String?
        /// Whether it also lists the rows within other rows.
        public var within: Swift.Bool

        public init(
            columns: [Swift.Int] = [],
            headings: Swift.Bool = false,
            name: Swift.String,
            other: Swift.Bool = false,
            table: Swift.String? = nil,
            within: Swift.Bool = false
        ) {
            self.columns = columns
            self.headings = headings
            self.name = name
            self.other = other
            self.table = table
            self.within = within
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case columns
            case headings
            case name
            case other
            case table
            case within
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            columns = try box.decodeIfPresent([Swift.Int].self, forKey: .columns) ?? []
            headings = try box.decodeIfPresent(Swift.Bool.self, forKey: .headings) ?? false
            name = try box.decode(Swift.String.self, forKey: .name)
            other = try box.decodeIfPresent(Swift.Bool.self, forKey: .other) ?? false
            table = try box.decodeIfPresent(Swift.String.self, forKey: .table)
            within = try box.decodeIfPresent(Swift.Bool.self, forKey: .within) ?? false
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if columns != [] { try box.encode(columns, forKey: .columns) }
            if headings != false { try box.encode(headings, forKey: .headings) }
            try box.encode(name, forKey: .name)
            if other != false { try box.encode(other, forKey: .other) }
            try box.encodeIfPresent(table, forKey: .table)
            if within != false { try box.encode(within, forKey: .within) }
        }
    }

    /// The app goes on purpose: the end of its input after this leaves every session as
    /// `CloseSession` does. Without it, each session takes it for a lost terminal.
    public struct Bye: Codable, Hashable, Sendable {

        public init() {}
    }

    /// How long a provider keeps a prompt cache entry that a request marks.
    public enum CacheTtl: RawRepresentable, Codable, Hashable, Sendable {
        /// How long a provider keeps a prompt cache entry that a request marks.
        case _5m
        /// How long a provider keeps a prompt cache entry that a request marks.
        case _1h
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "5m": self = ._5m
            case "1h": self = ._1h
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case ._5m: "5m"
            case ._1h: "1h"
            case .newer(let word): word
            }
        }
    }

    /// Identifies a tool call, and names its saved output file.
    public struct CallId: RawRepresentable, Codable, Hashable, Sendable {
        public var rawValue: Swift.String

        public init(rawValue: Swift.String) {
            self.rawValue = rawValue
        }
    }

    /// Wait for the code no longer, if one was given.
    public struct CancelGitHubSignIn: Codable, Hashable, Sendable {

        public init() {}
    }

    /// Cancel the slash command this client is running. One that does not allow it is
    /// refused and goes on.
    public struct CancelSlash: Codable, Hashable, Sendable {

        public init() {}
    }

    /// Stop listening and drop the words that are not settled, or stop a download, which goes on
    /// from there another time.
    public struct CancelVoice: Codable, Hashable, Sendable {

        public init() {}
    }

    /// What one run may do on top of the executor's policy.
    public struct Capabilities: Codable, Hashable, Sendable {
        public var network: Servo.NetworkGrant?
        /// Paths that become writable, with everything under them.
        public var write: [Swift.String]

        public init(
            network: Servo.NetworkGrant? = nil,
            write: [Swift.String] = []
        ) {
            self.network = network
            self.write = write
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case network
            case write
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            network = try box.decodeIfPresent(Servo.NetworkGrant.self, forKey: .network)
            write = try box.decodeIfPresent([Swift.String].self, forKey: .write) ?? []
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(network, forKey: .network)
            if write != [] { try box.encode(write, forKey: .write) }
        }
    }

    /// How much the files of a session differ.
    public struct CardChanges: Codable, Hashable, Sendable {
        public var added: Swift.UInt64
        public var files: Swift.Int
        public var removed: Swift.UInt64

        public init(
            added: Swift.UInt64,
            files: Swift.Int,
            removed: Swift.UInt64
        ) {
            self.added = added
            self.files = files
            self.removed = removed
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case added
            case files
            case removed
        }
    }

    /// Who said it.
    public enum CardFrom: RawRepresentable, Codable, Hashable, Sendable {
        /// Who said it.
        case user
        /// Who said it.
        case assistant
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "user": self = .user
            case "assistant": self = .assistant
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .user: "user"
            case .assistant: "assistant"
            case .newer(let word): word
            }
        }
    }

    /// The start of the last thing said in a session.
    public struct CardText: Codable, Hashable, Sendable {
        public var from: Servo.CardFrom
        /// As it was written, which for the agent is Markdown.
        public var text: Swift.String

        public init(
            from: Servo.CardFrom,
            text: Swift.String
        ) {
            self.from = from
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case from
            case text
        }
    }

    /// What a file was changed by, as far as the session recorded it.
    public struct ChangeCause: Codable, Hashable, Sendable {
        /// When it was recorded, in milliseconds since the Unix epoch.
        public var atMs: Swift.UInt64
        /// The call that made it. Absent for a change that no command of the session made.
        public var call: Swift.String?
        /// What the command was for, in the model's words. Empty for a change that no command
        /// of the session made.
        public var label: Swift.String

        public init(
            atMs: Swift.UInt64,
            call: Swift.String? = nil,
            label: Swift.String
        ) {
            self.atMs = atMs
            self.call = call
            self.label = label
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case atMs = "at_ms"
            case call
            case label
        }
    }

    /// Show another page in place of one that is `ShowPage::open`, or close that one.
    public struct ChangePage: Codable, Hashable, Sendable {
        /// What it holds now. The command is done with the page when there is nothing.
        public var content: Servo.ShownContent?
        public var pageId: Swift.UInt64
        public var title: Swift.String

        public init(
            content: Servo.ShownContent? = nil,
            pageId: Swift.UInt64,
            title: Swift.String = ""
        ) {
            self.content = content
            self.pageId = pageId
            self.title = title
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case content
            case pageId = "page_id"
            case title
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            content = try box.decodeIfPresent(Servo.ShownContent.self, forKey: .content)
            pageId = try box.decode(Swift.UInt64.self, forKey: .pageId)
            title = try box.decodeIfPresent(Swift.String.self, forKey: .title) ?? ""
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(content, forKey: .content)
            try box.encode(pageId, forKey: .pageId)
            if title != "" { try box.encode(title, forKey: .title) }
        }
    }

    /// Every file that differs in one view, as it was when the source looked.
    public struct ChangeSet: Codable, Hashable, Sendable {
        /// What is compared, in one sentence for the person.
        public var about: Swift.String
        /// In the order of their paths.
        public var files: [Servo.ChangedFile]
        /// What else the person has to know to read them, such as a turn whose end was not
        /// seen.
        public var notes: [Swift.String]
        /// The folder that the paths of the files start from, where the newer side of each can
        /// be opened. Absent when there is none, as for an agent whose worktree is gone.
        public var root: Swift.String?
        public var view: Servo.ChangeView

        public init(
            about: Swift.String,
            files: [Servo.ChangedFile],
            notes: [Swift.String] = [],
            root: Swift.String? = nil,
            view: Servo.ChangeView
        ) {
            self.about = about
            self.files = files
            self.notes = notes
            self.root = root
            self.view = view
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case about
            case files
            case notes
            case root
            case view
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            about = try box.decode(Swift.String.self, forKey: .about)
            files = try box.decode([Servo.ChangedFile].self, forKey: .files)
            notes = try box.decodeIfPresent([Swift.String].self, forKey: .notes) ?? []
            root = try box.decodeIfPresent(Swift.String.self, forKey: .root)
            view = try box.decode(Servo.ChangeView.self, forKey: .view)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(about, forKey: .about)
            try box.encode(files, forKey: .files)
            if notes != [] { try box.encode(notes, forKey: .notes) }
            try box.encodeIfPresent(root, forKey: .root)
            try box.encode(view, forKey: .view)
        }
    }

    /// How a file differs.
    public enum ChangeStatus: RawRepresentable, Codable, Hashable, Sendable {
        case added
        case modified
        case deleted
        /// It has another name, and may have other lines too.
        case renamed
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "added": self = .added
            case "modified": self = .modified
            case "deleted": self = .deleted
            case "renamed": self = .renamed
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .added: "added"
            case .modified: "modified"
            case .deleted: "deleted"
            case .renamed: "renamed"
            case .newer(let word): word
            }
        }
    }

    /// Two states of the files that can be compared.
    public enum ChangeView: Codable, Hashable, Sendable {
        /// From when the last turn started until it ended, or until now while it runs.
        case turn
        /// The same for one turn, whatever started since. A source keeps it for the last few
        /// turns only, and offers it in no list.
        case oneTurn(OneTurn)
        /// From before the session's first turn until now.
        case session
        /// From the last commit until now, new files included.
        case uncommitted
        /// From where this branch left the default branch until now.
        case branch
        /// What an agent did in the worktree it has of its own.
        case agent(Agent)
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        /// The same for one turn, whatever started since. A source keeps it for the last few
        /// turns only, and offers it in no list.
        public struct OneTurn: Codable, Hashable, Sendable {
            public var turnId: Servo.TurnId

            public init(
                turnId: Servo.TurnId
            ) {
                self.turnId = turnId
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case turnId = "turn_id"
            }
        }

        /// What an agent did in the worktree it has of its own.
        public struct Agent: Codable, Hashable, Sendable {
            /// As the session names it, which is `AgentInfo::id`.
            public var id: Swift.String

            public init(
                id: Swift.String
            ) {
                self.id = id
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case id
            }
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case kind
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            switch try box.decode(Swift.String.self, forKey: .kind) {
            case "turn": self = .turn
            case "one_turn": self = .oneTurn(try OneTurn(from: decoder))
            case "session": self = .session
            case "uncommitted": self = .uncommitted
            case "branch": self = .branch
            case "agent": self = .agent(try Agent(from: decoder))
            default: self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .turn:
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("turn", forKey: .kind)
            case .oneTurn(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("one_turn", forKey: .kind)
                try it.encode(to: encoder)
            case .session:
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("session", forKey: .kind)
            case .uncommitted:
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("uncommitted", forKey: .kind)
            case .branch:
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("branch", forKey: .kind)
            case .agent(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("agent", forKey: .kind)
                try it.encode(to: encoder)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// The states of the files that can be compared, in the order to offer them.
    public struct ChangeViews: Codable, Hashable, Sendable {
        public var views: [Servo.ChangeView]

        public init(
            views: [Servo.ChangeView]
        ) {
            self.views = views
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case views
        }
    }

    /// One file that differs.
    ///
    /// Names that are not valid text have a replacement character where they are not.
    public struct ChangedFile: Codable, Hashable, Sendable {
        /// What changed it during the session, oldest first. Empty when nothing did. Absent
        /// when nothing recorded it.
        public var causes: [Servo.ChangeCause]?
        /// What the source reads its content by, before and after. Only the source knows what
        /// they mean.
        public var content: [Swift.String?]
        /// Absent for a file that has no lines to count: a binary one, or a filtered one.
        public var counts: Servo.LineCounts?
        /// Whether a git filter stands between the file and what git keeps of it, as for a
        /// file in Git LFS. The filter is a program and is not run, so the two sides do not
        /// compare.
        public var filtered: Swift.Bool
        /// Where it is, from the top of the checkout, or where it was when it is deleted.
        public var path: Swift.String
        /// Where it was, when it has another name now.
        public var renamedFrom: Swift.String?
        /// Its size in bytes before and after, where there is such a file and its size is
        /// known.
        public var sizes: [Swift.UInt64?]
        public var status: Servo.ChangeStatus

        public init(
            causes: [Servo.ChangeCause]? = nil,
            content: [Swift.String?],
            counts: Servo.LineCounts? = nil,
            filtered: Swift.Bool = false,
            path: Swift.String,
            renamedFrom: Swift.String? = nil,
            sizes: [Swift.UInt64?],
            status: Servo.ChangeStatus
        ) {
            self.causes = causes
            self.content = content
            self.counts = counts
            self.filtered = filtered
            self.path = path
            self.renamedFrom = renamedFrom
            self.sizes = sizes
            self.status = status
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case causes
            case content
            case counts
            case filtered
            case path
            case renamedFrom = "renamed_from"
            case sizes
            case status
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            causes = try box.decodeIfPresent([Servo.ChangeCause].self, forKey: .causes)
            content = try box.decode([Swift.String?].self, forKey: .content)
            counts = try box.decodeIfPresent(Servo.LineCounts.self, forKey: .counts)
            filtered = try box.decodeIfPresent(Swift.Bool.self, forKey: .filtered) ?? false
            path = try box.decode(Swift.String.self, forKey: .path)
            renamedFrom = try box.decodeIfPresent(Swift.String.self, forKey: .renamedFrom)
            sizes = try box.decode([Swift.UInt64?].self, forKey: .sizes)
            status = try box.decode(Servo.ChangeStatus.self, forKey: .status)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(causes, forKey: .causes)
            try box.encode(content, forKey: .content)
            try box.encodeIfPresent(counts, forKey: .counts)
            if filtered != false { try box.encode(filtered, forKey: .filtered) }
            try box.encode(path, forKey: .path)
            try box.encodeIfPresent(renamedFrom, forKey: .renamedFrom)
            try box.encode(sizes, forKey: .sizes)
            try box.encode(status, forKey: .status)
        }
    }

    public struct Changelog: Codable, Hashable, Sendable {
        /// The newest first.
        public var releases: [Servo.ReleaseNotes]

        public init(
            releases: [Servo.ReleaseNotes]
        ) {
            self.releases = releases
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case releases
        }
    }

    /// Ask whether a glob would cover what a permission question that waits asks about, before
    /// it is answered with that glob. Nothing is remembered.
    public struct CheckGlob: Codable, Hashable, Sendable {
        public var glob: Swift.String
        /// Which of the `items` of the question, counted from 0.
        public var item: Swift.Int
        public var permissionId: Servo.PermissionId

        public init(
            glob: Swift.String,
            item: Swift.Int = 0,
            permissionId: Servo.PermissionId
        ) {
            self.glob = glob
            self.item = item
            self.permissionId = permissionId
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case glob
            case item
            case permissionId = "permission_id"
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            glob = try box.decode(Swift.String.self, forKey: .glob)
            item = try box.decodeIfPresent(Swift.Int.self, forKey: .item) ?? 0
            permissionId = try box.decode(Servo.PermissionId.self, forKey: .permissionId)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(glob, forKey: .glob)
            if item != 0 { try box.encode(item, forKey: .item) }
            try box.encode(permissionId, forKey: .permissionId)
        }
    }

    /// Ask what would happen to a line if the model ran it now. Nothing of it is run.
    public struct CheckPermissions: Codable, Hashable, Sendable {
        public var line: Swift.String

        public init(
            line: Swift.String
        ) {
            self.line = line
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case line
        }
    }

    /// Ask a provider for its models, which is also how its key is checked. It is free, and
    /// writes nothing.
    public struct CheckProvider: Codable, Hashable, Sendable {
        /// The API, for one that is not built in.
        public var api: Swift.String?
        /// Where it is, when that is not what its preset says.
        public var baseUrl: Swift.String?
        /// The effort that model is asked for, when it is not left to the model.
        public var defaultEffort: Swift.String?
        /// The model that new sessions start on from now on.
        public var defaultModel: Swift.String?
        public var key: Servo.SetupKey?
        /// What the config calls it.
        public var name: Swift.String
        /// The permission mode that new sessions start in from now on.
        public var permissions: Servo.PermissionMode?
        public var preset: Swift.String?
        /// The model of it that reviews commands from now on.
        public var reviewer: Swift.String?

        public init(
            api: Swift.String? = nil,
            baseUrl: Swift.String? = nil,
            defaultEffort: Swift.String? = nil,
            defaultModel: Swift.String? = nil,
            key: Servo.SetupKey? = nil,
            name: Swift.String,
            permissions: Servo.PermissionMode? = nil,
            preset: Swift.String? = nil,
            reviewer: Swift.String? = nil
        ) {
            self.api = api
            self.baseUrl = baseUrl
            self.defaultEffort = defaultEffort
            self.defaultModel = defaultModel
            self.key = key
            self.name = name
            self.permissions = permissions
            self.preset = preset
            self.reviewer = reviewer
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case api
            case baseUrl = "base_url"
            case defaultEffort = "default_effort"
            case defaultModel = "default_model"
            case key
            case name
            case permissions
            case preset
            case reviewer
        }
    }

    public enum CheckStatus: RawRepresentable, Codable, Hashable, Sendable {
        case pass
        case warn
        case fail
        /// It could not be checked.
        case skip
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "pass": self = .pass
            case "warn": self = .warn
            case "fail": self = .fail
            case "skip": self = .skip
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .pass: "pass"
            case .warn: "warn"
            case .fail: "fail"
            case .skip: "skip"
            case .newer(let word): word
            }
        }
    }

    /// How a child session came to exist.
    public enum ChildKind: RawRepresentable, Codable, Hashable, Sendable {
        /// A plugin started it with a task of its own.
        case child
        /// It was seeded from this transcript.
        case fork
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "child": self = .child
            case "fork": self = .fork
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .child: "child"
            case .fork: "fork"
            case .newer(let word): word
            }
        }
    }

    /// The spec a child was started with, as recorded in `child.spawned`.
    public struct ChildSpawnSpec: Codable, Hashable, Sendable {
        public var commands: Servo.CommandFilter
        public var cwd: Swift.String?
        public var definition: Servo.AgentDefinition?
        public var effort: Servo.ReasoningEffort?
        /// Whether it started with a copy of this session's conversation.
        public var fork: Swift.Bool
        public var granted: [Swift.String]?
        /// Instructions added after the base prompt.
        public var instructions: Swift.String?
        public var limits: Servo.SpendLimits?
        public var maxDepth: Swift.Int
        /// How many agents could work at once below the top session, when that is who
        /// started this one.
        public var maxRunning: Swift.Int?
        public var model: Swift.String?
        public var modelRole: Servo.ModelRole?
        public var noTools: Swift.Bool
        public var readOnly: Swift.Bool
        /// The skills it has read when it starts, by name.
        public var skills: [Swift.String]
        /// The step of a workflow that the agent does, as `Test#3`. Its endings go to the run,
        /// also when this process no longer has that run.
        public var step: Swift.String?
        public var systemPrompt: Swift.String?
        public var task: Swift.String
        /// Whether nothing held it to `read_only`: the owner allowed that.
        public var unenforced: Swift.Bool
        public var worktree: Servo.AgentWorktree?

        public init(
            commands: Servo.CommandFilter = Servo.CommandFilter.all,
            cwd: Swift.String? = nil,
            definition: Servo.AgentDefinition? = nil,
            effort: Servo.ReasoningEffort? = nil,
            fork: Swift.Bool = false,
            granted: [Swift.String]? = nil,
            instructions: Swift.String? = nil,
            limits: Servo.SpendLimits? = nil,
            maxDepth: Swift.Int = 2,
            maxRunning: Swift.Int? = nil,
            model: Swift.String? = nil,
            modelRole: Servo.ModelRole? = nil,
            noTools: Swift.Bool = false,
            readOnly: Swift.Bool = false,
            skills: [Swift.String] = [],
            step: Swift.String? = nil,
            systemPrompt: Swift.String? = nil,
            task: Swift.String = "",
            unenforced: Swift.Bool = false,
            worktree: Servo.AgentWorktree? = nil
        ) {
            self.commands = commands
            self.cwd = cwd
            self.definition = definition
            self.effort = effort
            self.fork = fork
            self.granted = granted
            self.instructions = instructions
            self.limits = limits
            self.maxDepth = maxDepth
            self.maxRunning = maxRunning
            self.model = model
            self.modelRole = modelRole
            self.noTools = noTools
            self.readOnly = readOnly
            self.skills = skills
            self.step = step
            self.systemPrompt = systemPrompt
            self.task = task
            self.unenforced = unenforced
            self.worktree = worktree
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case commands
            case cwd
            case definition
            case effort
            case fork
            case granted
            case instructions
            case limits
            case maxDepth = "max_depth"
            case maxRunning = "max_running"
            case model
            case modelRole = "model_role"
            case noTools = "no_tools"
            case readOnly = "read_only"
            case skills
            case step
            case systemPrompt = "system_prompt"
            case task
            case unenforced
            case worktree
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            commands = try box.decodeIfPresent(Servo.CommandFilter.self, forKey: .commands) ?? Servo.CommandFilter.all
            cwd = try box.decodeIfPresent(Swift.String.self, forKey: .cwd)
            definition = try box.decodeIfPresent(Servo.AgentDefinition.self, forKey: .definition)
            effort = try box.decodeIfPresent(Servo.ReasoningEffort.self, forKey: .effort)
            fork = try box.decodeIfPresent(Swift.Bool.self, forKey: .fork) ?? false
            granted = try box.decodeIfPresent([Swift.String].self, forKey: .granted)
            instructions = try box.decodeIfPresent(Swift.String.self, forKey: .instructions)
            limits = try box.decodeIfPresent(Servo.SpendLimits.self, forKey: .limits)
            maxDepth = try box.decodeIfPresent(Swift.Int.self, forKey: .maxDepth) ?? 2
            maxRunning = try box.decodeIfPresent(Swift.Int.self, forKey: .maxRunning)
            model = try box.decodeIfPresent(Swift.String.self, forKey: .model)
            modelRole = try box.decodeIfPresent(Servo.ModelRole.self, forKey: .modelRole)
            noTools = try box.decodeIfPresent(Swift.Bool.self, forKey: .noTools) ?? false
            readOnly = try box.decodeIfPresent(Swift.Bool.self, forKey: .readOnly) ?? false
            skills = try box.decodeIfPresent([Swift.String].self, forKey: .skills) ?? []
            step = try box.decodeIfPresent(Swift.String.self, forKey: .step)
            systemPrompt = try box.decodeIfPresent(Swift.String.self, forKey: .systemPrompt)
            task = try box.decodeIfPresent(Swift.String.self, forKey: .task) ?? ""
            unenforced = try box.decodeIfPresent(Swift.Bool.self, forKey: .unenforced) ?? false
            worktree = try box.decodeIfPresent(Servo.AgentWorktree.self, forKey: .worktree)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if commands != Servo.CommandFilter.all { try box.encode(commands, forKey: .commands) }
            try box.encodeIfPresent(cwd, forKey: .cwd)
            try box.encodeIfPresent(definition, forKey: .definition)
            try box.encodeIfPresent(effort, forKey: .effort)
            if fork != false { try box.encode(fork, forKey: .fork) }
            try box.encodeIfPresent(granted, forKey: .granted)
            try box.encodeIfPresent(instructions, forKey: .instructions)
            try box.encodeIfPresent(limits, forKey: .limits)
            if maxDepth != 2 { try box.encode(maxDepth, forKey: .maxDepth) }
            try box.encodeIfPresent(maxRunning, forKey: .maxRunning)
            try box.encodeIfPresent(model, forKey: .model)
            try box.encodeIfPresent(modelRole, forKey: .modelRole)
            if noTools != false { try box.encode(noTools, forKey: .noTools) }
            if readOnly != false { try box.encode(readOnly, forKey: .readOnly) }
            if skills != [] { try box.encode(skills, forKey: .skills) }
            try box.encodeIfPresent(step, forKey: .step)
            try box.encodeIfPresent(systemPrompt, forKey: .systemPrompt)
            if task != "" { try box.encode(task, forKey: .task) }
            if unenforced != false { try box.encode(unenforced, forKey: .unenforced) }
            try box.encodeIfPresent(worktree, forKey: .worktree)
        }
    }

    /// What connects, which decides how much its presence counts.
    public enum ClientKind: RawRepresentable, Codable, Hashable, Sendable {
        /// A person's screen.
        case surface
        /// A look at a session from somewhere else.
        case preview
        /// A program, with nobody at it.
        case script
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "surface": self = .surface
            case "preview": self = .preview
            case "script": self = .script
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .surface: "surface"
            case .preview: "preview"
            case .script: "script"
            case .newer(let word): word
            }
        }
    }

    /// Close an aside, which ends the work behind it.
    public struct CloseAside: Codable, Hashable, Sendable {
        public var asideId: Swift.UInt64

        public init(
            asideId: Swift.UInt64
        ) {
            self.asideId = asideId
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case asideId = "aside_id"
        }
    }

    /// Let go of the records.
    public struct CloseRecords: Codable, Hashable, Sendable {
        public var inspect: Swift.String

        public init(
            inspect: Swift.String
        ) {
            self.inspect = inspect
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case inspect
        }
    }

    /// Let go of a session, which goes on without this app. Its handle is good for nothing after.
    public struct CloseSession: Codable, Hashable, Sendable {
        /// End the session too when nobody else has it open, and otherwise only interrupt its
        /// turn.
        public var end: Swift.Bool
        public var handle: Swift.String

        public init(
            end: Swift.Bool = false,
            handle: Swift.String
        ) {
            self.end = end
            self.handle = handle
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case end
            case handle
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            end = try box.decodeIfPresent(Swift.Bool.self, forKey: .end) ?? false
            handle = try box.decode(Swift.String.self, forKey: .handle)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if end != false { try box.encode(end, forKey: .end) }
            try box.encode(handle, forKey: .handle)
        }
    }

    /// What a `SlashCommand` does, in the words a surface shows while it runs.
    ///
    /// It is data rather than a function, so that a surface in another process has the words
    /// before the command begins. Each begins with a verb in its `-ing` form and names the thing:
    ///
    /// ```
    /// # use servo_agent_sdk::CommandActivity;
    /// let jobs = CommandActivity::new("Opening background jobs")
    ///     .with_form("logs", "Reading the log")
    ///     .with_form("kill", "Stopping {}");
    /// assert_eq!(jobs.of(""), "Opening background jobs");
    /// assert_eq!(jobs.of("logs dev --tail 5"), "Reading the log");
    /// assert_eq!(jobs.of("kill dev"), "Stopping dev");
    /// ```
    public struct CommandActivity: Codable, Hashable, Sendable {
        /// What it does with words after its name that begin no form. `{}` stands for them.
        public var argument: Swift.String?
        /// What each of its forms does.
        public var forms: [Servo.FormActivity]
        /// What it does with nothing after its name.
        public var text: Swift.String

        public init(
            argument: Swift.String? = nil,
            forms: [Servo.FormActivity] = [],
            text: Swift.String
        ) {
            self.argument = argument
            self.forms = forms
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case argument
            case forms
            case text
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            argument = try box.decodeIfPresent(Swift.String.self, forKey: .argument)
            forms = try box.decodeIfPresent([Servo.FormActivity].self, forKey: .forms) ?? []
            text = try box.decode(Swift.String.self, forKey: .text)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(argument, forKey: .argument)
            if forms != [] { try box.encode(forms, forKey: .forms) }
            try box.encode(text, forKey: .text)
        }
    }

    /// A `BlockKind::Command` or a `BlockKind::Shell`.
    public struct CommandBlock: Codable, Hashable, Sendable {
        /// Its call, once the model has named it.
        public var callId: Servo.CallId?
        public var command: Swift.String
        /// What the model says that it is for.
        public var description: Swift.String?
        /// The folder it leaves its shell in.
        public var dir: Swift.String?
        public var exitCode: Swift.Int?
        /// The background job that it goes on as.
        public var job: Swift.String?
        /// What it did to memories.
        public var memories: [Servo.MemoryTouch]
        public var output: Servo.CommandOutput?
        /// Why it did not run.
        public var problem: Servo.Problem?
        public var ran: Servo.CommandState
        /// The first of the Servo commands that it ran, such as those of an MCP server.
        public var servo: [Servo.ServoCommand]
        /// The named shell it runs in, when that is not the usual one.
        public var shell: Swift.String?
        public var signal: Swift.Int?
        public var timedOut: Swift.Bool
        public var tookMs: Swift.UInt64?

        public init(
            callId: Servo.CallId? = nil,
            command: Swift.String,
            description: Swift.String? = nil,
            dir: Swift.String? = nil,
            exitCode: Swift.Int? = nil,
            job: Swift.String? = nil,
            memories: [Servo.MemoryTouch] = [],
            output: Servo.CommandOutput? = nil,
            problem: Servo.Problem? = nil,
            ran: Servo.CommandState,
            servo: [Servo.ServoCommand] = [],
            shell: Swift.String? = nil,
            signal: Swift.Int? = nil,
            timedOut: Swift.Bool = false,
            tookMs: Swift.UInt64? = nil
        ) {
            self.callId = callId
            self.command = command
            self.description = description
            self.dir = dir
            self.exitCode = exitCode
            self.job = job
            self.memories = memories
            self.output = output
            self.problem = problem
            self.ran = ran
            self.servo = servo
            self.shell = shell
            self.signal = signal
            self.timedOut = timedOut
            self.tookMs = tookMs
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case callId = "call_id"
            case command
            case description
            case dir
            case exitCode = "exit_code"
            case job
            case memories
            case output
            case problem
            case ran
            case servo
            case shell
            case signal
            case timedOut = "timed_out"
            case tookMs = "took_ms"
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            callId = try box.decodeIfPresent(Servo.CallId.self, forKey: .callId)
            command = try box.decode(Swift.String.self, forKey: .command)
            description = try box.decodeIfPresent(Swift.String.self, forKey: .description)
            dir = try box.decodeIfPresent(Swift.String.self, forKey: .dir)
            exitCode = try box.decodeIfPresent(Swift.Int.self, forKey: .exitCode)
            job = try box.decodeIfPresent(Swift.String.self, forKey: .job)
            memories = try box.decodeIfPresent([Servo.MemoryTouch].self, forKey: .memories) ?? []
            output = try box.decodeIfPresent(Servo.CommandOutput.self, forKey: .output)
            problem = try box.decodeIfPresent(Servo.Problem.self, forKey: .problem)
            ran = try box.decode(Servo.CommandState.self, forKey: .ran)
            servo = try box.decodeIfPresent([Servo.ServoCommand].self, forKey: .servo) ?? []
            shell = try box.decodeIfPresent(Swift.String.self, forKey: .shell)
            signal = try box.decodeIfPresent(Swift.Int.self, forKey: .signal)
            timedOut = try box.decodeIfPresent(Swift.Bool.self, forKey: .timedOut) ?? false
            tookMs = try box.decodeIfPresent(Swift.UInt64.self, forKey: .tookMs)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(callId, forKey: .callId)
            try box.encode(command, forKey: .command)
            try box.encodeIfPresent(description, forKey: .description)
            try box.encodeIfPresent(dir, forKey: .dir)
            try box.encodeIfPresent(exitCode, forKey: .exitCode)
            try box.encodeIfPresent(job, forKey: .job)
            if memories != [] { try box.encode(memories, forKey: .memories) }
            try box.encodeIfPresent(output, forKey: .output)
            try box.encodeIfPresent(problem, forKey: .problem)
            try box.encode(ran, forKey: .ran)
            if servo != [] { try box.encode(servo, forKey: .servo) }
            try box.encodeIfPresent(shell, forKey: .shell)
            try box.encodeIfPresent(signal, forKey: .signal)
            if timedOut != false { try box.encode(timedOut, forKey: .timedOut) }
            try box.encodeIfPresent(tookMs, forKey: .tookMs)
        }
    }

    /// One command as `/help` reads it.
    ///
    /// It is the command's own answers gathered once, because a listing is written
    /// from the list the loop routes against: a command that exists is a command that
    /// is described, in the one place both are read from.
    ///
    /// A frontend builds one with `CommandDoc::new` and the `with_*` methods, not as
    /// a struct literal: the struct is `#[non_exhaustive]` so that a field added later,
    /// as `kind` was, does not stop a frontend from compiling.
    public struct CommandDoc: Codable, Hashable, Sendable {
        /// The other spellings it answers to.
        public var aliases: [Swift.String]
        /// What it does in full, for `/help <name>`.
        public var details: Swift.String
        /// The names of the inputs it takes as `name=value`.
        public var inputs: [Swift.String]
        /// What kind of command it is, when it is not an ordinary one.
        public var kind: Swift.String?
        /// The name, without the slash.
        public var name: Swift.String
        /// What it adds to `/help` besides itself.
        public var section: Servo.HelpSection?
        /// The subcommands it takes, each documented like a command of its own.
        public var subcommands: [Servo.CommandDoc]
        /// One line, for the listing.
        public var summary: Swift.String
        /// What it is for, which is where `/help` lists it.
        public var topic: Servo.HelpTopic?
        /// The arguments it takes, without the name: `[session-id]`.
        public var usage: Swift.String

        public init(
            aliases: [Swift.String] = [],
            details: Swift.String = "",
            inputs: [Swift.String] = [],
            kind: Swift.String? = nil,
            name: Swift.String,
            section: Servo.HelpSection? = nil,
            subcommands: [Servo.CommandDoc] = [],
            summary: Swift.String,
            topic: Servo.HelpTopic? = nil,
            usage: Swift.String = ""
        ) {
            self.aliases = aliases
            self.details = details
            self.inputs = inputs
            self.kind = kind
            self.name = name
            self.section = section
            self.subcommands = subcommands
            self.summary = summary
            self.topic = topic
            self.usage = usage
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case aliases
            case details
            case inputs
            case kind
            case name
            case section
            case subcommands
            case summary
            case topic
            case usage
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            aliases = try box.decodeIfPresent([Swift.String].self, forKey: .aliases) ?? []
            details = try box.decodeIfPresent(Swift.String.self, forKey: .details) ?? ""
            inputs = try box.decodeIfPresent([Swift.String].self, forKey: .inputs) ?? []
            kind = try box.decodeIfPresent(Swift.String.self, forKey: .kind)
            name = try box.decode(Swift.String.self, forKey: .name)
            section = try box.decodeIfPresent(Servo.HelpSection.self, forKey: .section)
            subcommands = try box.decodeIfPresent([Servo.CommandDoc].self, forKey: .subcommands) ?? []
            summary = try box.decode(Swift.String.self, forKey: .summary)
            topic = try box.decodeIfPresent(Servo.HelpTopic.self, forKey: .topic)
            usage = try box.decodeIfPresent(Swift.String.self, forKey: .usage) ?? ""
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if aliases != [] { try box.encode(aliases, forKey: .aliases) }
            if details != "" { try box.encode(details, forKey: .details) }
            if inputs != [] { try box.encode(inputs, forKey: .inputs) }
            try box.encodeIfPresent(kind, forKey: .kind)
            try box.encode(name, forKey: .name)
            try box.encodeIfPresent(section, forKey: .section)
            if subcommands != [] { try box.encode(subcommands, forKey: .subcommands) }
            try box.encode(summary, forKey: .summary)
            try box.encodeIfPresent(topic, forKey: .topic)
            if usage != "" { try box.encode(usage, forKey: .usage) }
        }
    }

    /// Which of the session's commands a child may see.
    ///
    /// The filter applies to both the index line in the prompt and the `PATH` shim, so
    /// a child cannot run a command it was not told about. A name the session does not
    /// host is ignored rather than an error: a filter is a wish, and the session it is
    /// handed to is the one that knows what it hosts.
    public enum CommandFilter: Codable, Hashable, Sendable {
        /// Every command the session hosts.
        case all
        /// Only the named ones.
        case only([Swift.String])
        /// Every one but the named.
        case except([Swift.String])
        /// The ones a pattern names, where `*` stands for any run of characters. A
        /// pattern that starts with `!` takes names away, whatever the others allow.
        case globs([Swift.String])
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        private enum CodingKeys: Swift.String, CodingKey {
            case only
            case except
            case globs
        }

        public init(from decoder: any Decoder) throws {
            let whole = try decoder.singleValueContainer()
            if let word = try? whole.decode(Swift.String.self) {
                switch word {
                case "all": self = .all
                default: self = .newer(.string(word))
                }
                return
            }
            let box = try decoder.container(keyedBy: CodingKeys.self)
            if box.contains(.only) {
                self = .only(try box.decode([Swift.String].self, forKey: .only))
            } else if box.contains(.except) {
                self = .except(try box.decode([Swift.String].self, forKey: .except))
            } else if box.contains(.globs) {
                self = .globs(try box.decode([Swift.String].self, forKey: .globs))
            } else {
                self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .all:
                var box = encoder.singleValueContainer()
                try box.encode("all")
            case .only(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(it, forKey: .only)
            case .except(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(it, forKey: .except)
            case .globs(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(it, forKey: .globs)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// How much of a command a surface shows by default.
    ///
    /// A command is evidence in two parts — what the agent said it was doing and what
    /// it actually ran — and a third a reader opts into: what came back. The level is
    /// one setting for every surface, so the terminal and the streamed log agree about
    /// how much of the transcript is the record.
    public enum CommandLevel: RawRepresentable, Codable, Hashable, Sendable {
        /// What the agent said it was doing, and nothing under it.
        case description
        /// The description and the command that was run.
        case command
        /// Both, and the output beneath them.
        case output
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "description": self = .description
            case "command": self = .command
            case "output": self = .output
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .description: "description"
            case .command: "command"
            case .output: "output"
            case .newer(let word): word
            }
        }
    }

    /// What a command printed: all of it, or its first and last part.
    public struct CommandOutput: Codable, Hashable, Sendable {
        public var binary: Swift.Bool
        public var bytes: Swift.UInt64
        /// The end of it, or all.
        public var end: Swift.String
        /// How many lines it has, once it is complete.
        public var lines: Swift.UInt64?
        /// Whether anything is missing between the two, or before `end`.
        public var more: Swift.Bool
        /// The event to give `output.read`, which has all of it. Absent while the command runs,
        /// and when none of it was left out.
        public var saved: Swift.UInt64?
        /// How it began. Absent when `end` has all of it.
        public var start: Swift.String?

        public init(
            binary: Swift.Bool = false,
            bytes: Swift.UInt64,
            end: Swift.String,
            lines: Swift.UInt64? = nil,
            more: Swift.Bool = false,
            saved: Swift.UInt64? = nil,
            start: Swift.String? = nil
        ) {
            self.binary = binary
            self.bytes = bytes
            self.end = end
            self.lines = lines
            self.more = more
            self.saved = saved
            self.start = start
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case binary
            case bytes
            case end
            case lines
            case more
            case saved
            case start
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            binary = try box.decodeIfPresent(Swift.Bool.self, forKey: .binary) ?? false
            bytes = try box.decode(Swift.UInt64.self, forKey: .bytes)
            end = try box.decode(Swift.String.self, forKey: .end)
            lines = try box.decodeIfPresent(Swift.UInt64.self, forKey: .lines)
            more = try box.decodeIfPresent(Swift.Bool.self, forKey: .more) ?? false
            saved = try box.decodeIfPresent(Swift.UInt64.self, forKey: .saved)
            start = try box.decodeIfPresent(Swift.String.self, forKey: .start)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if binary != false { try box.encode(binary, forKey: .binary) }
            try box.encode(bytes, forKey: .bytes)
            try box.encode(end, forKey: .end)
            try box.encodeIfPresent(lines, forKey: .lines)
            if more != false { try box.encode(more, forKey: .more) }
            try box.encodeIfPresent(saved, forKey: .saved)
            try box.encodeIfPresent(start, forKey: .start)
        }
    }

    /// How far a command is, or how it ended.
    public enum CommandState: RawRepresentable, Codable, Hashable, Sendable {
        case running
        case ok
        case failed
        /// The model is still writing it.
        case writing
        /// It waits for a command before it, or for whoever decides whether it may run.
        case waiting
        /// It was interrupted.
        case stopped
        /// A person, an entry of the config, or a plugin did not let it run.
        case refused
        /// It goes on as a background job.
        case job
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "running": self = .running
            case "ok": self = .ok
            case "failed": self = .failed
            case "writing": self = .writing
            case "waiting": self = .waiting
            case "stopped": self = .stopped
            case "refused": self = .refused
            case "job": self = .job
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .running: "running"
            case .ok: "ok"
            case .failed: "failed"
            case .writing: "writing"
            case .waiting: "waiting"
            case .stopped: "stopped"
            case .refused: "refused"
            case .job: "job"
            case .newer(let word): word
            }
        }
    }

    /// Ask for the ways to finish what the person at this client types. It changes nothing,
    /// so a client asks again as they go on typing, and reads only the last answer.
    ///
    /// What `State` says already is not asked for: the commands and the skills there are.
    public enum Complete: Codable, Hashable, Sendable {
        /// The name of a file: see `SessionOps::complete`.
        case file(File)
        /// What the project numbers: see
        /// `SessionOps::complete_reference`.
        case reference(Reference)
        /// The arguments of a slash command, as the command offers them.
        case arguments(Arguments)
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        /// The name of a file: see `SessionOps::complete`.
        public struct File: Codable, Hashable, Sendable {
            /// What was typed after the `@`, without the quotes around it.
            public var typed: Swift.String

            public init(
                typed: Swift.String
            ) {
                self.typed = typed
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case typed
            }
        }

        /// What the project numbers: see
        /// `SessionOps::complete_reference`.
        public struct Reference: Codable, Hashable, Sendable {
            /// The digits typed after the `#`.
            public var typed: Swift.String

            public init(
                typed: Swift.String
            ) {
                self.typed = typed
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case typed
            }
        }

        /// The arguments of a slash command, as the command offers them.
        public struct Arguments: Codable, Hashable, Sendable {
            /// The name or an alias, without the slash.
            public var command: Swift.String
            /// Everything typed after the name.
            public var typed: Swift.String

            public init(
                command: Swift.String,
                typed: Swift.String
            ) {
                self.command = command
                self.typed = typed
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case command
                case typed
            }
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case kind
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            switch try box.decode(Swift.String.self, forKey: .kind) {
            case "file": self = .file(try File(from: decoder))
            case "reference": self = .reference(try Reference(from: decoder))
            case "arguments": self = .arguments(try Arguments(from: decoder))
            default: self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .file(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("file", forKey: .kind)
                try it.encode(to: encoder)
            case .reference(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("reference", forKey: .kind)
                try it.encode(to: encoder)
            case .arguments(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("arguments", forKey: .kind)
                try it.encode(to: encoder)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// One way to finish what a person types: the arguments of a `SlashCommand`, or the
    /// name of a file.
    public struct Completion: Codable, Hashable, Sendable {
        /// What the row says about it.
        public var detail: Swift.String
        /// What it is, when it is not what the list is of.
        public var kind: Servo.CompletionKind?
        /// What the row shows, when the value is not what a person reads.
        public var label: Swift.String?
        /// How the issue or the pull request it names stands, for the color of its number.
        public var state: Servo.GithubState?
        /// What replaces what was typed: everything after the command's name, or everything
        /// after the `@` of a file or the `#` of a number.
        public var value: Swift.String

        public init(
            detail: Swift.String = "",
            kind: Servo.CompletionKind? = nil,
            label: Swift.String? = nil,
            state: Servo.GithubState? = nil,
            value: Swift.String
        ) {
            self.detail = detail
            self.kind = kind
            self.label = label
            self.state = state
            self.value = value
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case detail
            case kind
            case label
            case state
            case value
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            detail = try box.decodeIfPresent(Swift.String.self, forKey: .detail) ?? ""
            kind = try box.decodeIfPresent(Servo.CompletionKind.self, forKey: .kind)
            label = try box.decodeIfPresent(Swift.String.self, forKey: .label)
            state = try box.decodeIfPresent(Servo.GithubState.self, forKey: .state)
            value = try box.decode(Swift.String.self, forKey: .value)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if detail != "" { try box.encode(detail, forKey: .detail) }
            try box.encodeIfPresent(kind, forKey: .kind)
            try box.encodeIfPresent(label, forKey: .label)
            try box.encodeIfPresent(state, forKey: .state)
            try box.encode(value, forKey: .value)
        }
    }

    /// What a `Completion` names among the files.
    public enum CompletionKind: RawRepresentable, Codable, Hashable, Sendable {
        /// An agent the session can start, by the name of its definition.
        case agent
        /// An input that the command takes as `name=value`. The row shows the name with its `=`.
        case input
        /// A file that is the value of an input. The row shows it with an `@`.
        case file
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "agent": self = .agent
            case "input": self = .input
            case "file": self = .file
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .agent: "agent"
            case .input: "input"
            case .file: "file"
            case .newer(let word): word
            }
        }
    }

    /// The ways to finish what a person types, best first.
    public struct Completions: Codable, Hashable, Sendable {
        /// Whether there is nothing here that could be named like that, so that no list opens.
        public var absent: Swift.Bool
        /// Why nobody can say what there is, for the list to show in place of rows.
        public var problem: Swift.String?
        /// Whether the files or a server are still being read, so that asking again can find more.
        public var reading: Swift.Bool
        public var rows: [Servo.Completion]

        public init(
            absent: Swift.Bool = false,
            problem: Swift.String? = nil,
            reading: Swift.Bool = false,
            rows: [Servo.Completion] = []
        ) {
            self.absent = absent
            self.problem = problem
            self.reading = reading
            self.rows = rows
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case absent
            case problem
            case reading
            case rows
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            absent = try box.decodeIfPresent(Swift.Bool.self, forKey: .absent) ?? false
            problem = try box.decodeIfPresent(Swift.String.self, forKey: .problem)
            reading = try box.decodeIfPresent(Swift.Bool.self, forKey: .reading) ?? false
            rows = try box.decodeIfPresent([Servo.Completion].self, forKey: .rows) ?? []
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if absent != false { try box.encode(absent, forKey: .absent) }
            try box.encodeIfPresent(problem, forKey: .problem)
            if reading != false { try box.encode(reading, forKey: .reading) }
            if rows != [] { try box.encode(rows, forKey: .rows) }
        }
    }

    /// When a changed config applies, for `SessionDriver::apply_config`.
    public enum ConfigApplied: Codable, Hashable, Sendable {
        /// It applies already.
        case now(Servo.ReloadReport)
        /// It applies when the work that is running ends.
        case afterTurn
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        private enum CodingKeys: Swift.String, CodingKey {
            case when
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            switch try box.decode(Swift.String.self, forKey: .when) {
            case "now": self = .now(try Servo.ReloadReport(from: decoder))
            case "after_turn": self = .afterTurn
            default: self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .now(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("now", forKey: .when)
                try it.encode(to: encoder)
            case .afterTurn:
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("after_turn", forKey: .when)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// When a change to one user-config key reaches a running `servo`.
    ///
    /// Ordered from soonest to latest, so the latest of several keys is their
    /// maximum.
    public enum ConfigApply: RawRepresentable, Codable, Hashable, Sendable {
        /// A running session picks it up on its next `/reload`.
        case reload
        /// Sessions opened from now on read it; a running one keeps what it had.
        case nextSession
        /// Read once per process, so only a new `servo` sees it.
        case restart
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "reload": self = .reload
            case "next_session": self = .nextSession
            case "restart": self = .restart
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .reload: "reload"
            case .nextSession: "next_session"
            case .restart: "restart"
            case .newer(let word): word
            }
        }
    }

    /// The result of setting or removing one user-config key.
    public struct ConfigChange: Codable, Hashable, Sendable {
        /// When the change reaches a running `servo`.
        public var apply: Servo.ConfigApply
        /// Whether the file changed (false when it already held that state).
        public var changed: Swift.Bool
        /// Where the user config was written, when a path is known.
        public var configPath: Swift.String?
        /// The key path as it is typed.
        public var key: Swift.String

        public init(
            apply: Servo.ConfigApply,
            changed: Swift.Bool,
            configPath: Swift.String? = nil,
            key: Swift.String
        ) {
            self.apply = apply
            self.changed = changed
            self.configPath = configPath
            self.key = key
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case apply
            case changed
            case configPath = "config_path"
            case key
        }
    }

    /// The value that is used in place of the user config file's.
    public struct ConfigOverridden: Codable, Hashable, Sendable {
        /// What sets it: the path of a project's file, a variable such as `$SERVO_MODEL`, or
        /// `-c`.
        public var source: Swift.String
        public var value: JSONValue

        public init(
            source: Swift.String,
            value: JSONValue
        ) {
            self.source = source
            self.value = value
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case source
            case value
        }
    }

    /// Where a configuration file sits in the lookup order.
    public enum ConfigScope: RawRepresentable, Codable, Hashable, Sendable {
        /// The user's own configuration file.
        case user
        /// A `.servo.json` in the project, admitted by project trust.
        case project
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "user": self = .user
            case "project": self = .project
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .user: "user"
            case .project: "project"
            case .newer(let word): word
            }
        }
    }

    /// One setting a person can change, whether or not their config sets it.
    ///
    /// A map whose names the person chooses, such as `providers`, is one setting.
    public struct ConfigSetting: Codable, Hashable, Sendable {
        /// What it does, as an editor shows it in the config file.
        public var about: Swift.String
        /// When a change to it reaches a running `servo`.
        public var apply: Servo.ConfigApply
        /// What it is when nothing sets it. `None` when no one value says that, and `about`
        /// may then say it in words.
        public var `default`: JSONValue?
        /// The key path as it is typed.
        public var key: Swift.String
        public var kind: Servo.ConfigSettingKind
        /// What wins over the user config file for the session.
        public var overridden: Servo.ConfigOverridden?
        /// What the user config file sets it to.
        public var set: JSONValue?

        public init(
            about: Swift.String,
            apply: Servo.ConfigApply,
            `default`: JSONValue? = nil,
            key: Swift.String,
            kind: Servo.ConfigSettingKind,
            overridden: Servo.ConfigOverridden? = nil,
            set: JSONValue? = nil
        ) {
            self.about = about
            self.apply = apply
            self.default = `default`
            self.key = key
            self.kind = kind
            self.overridden = overridden
            self.set = set
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case about
            case apply
            case `default`
            case key
            case kind
            case overridden
            case set
        }
    }

    /// What the value of a `ConfigSetting` is, which is how a person is asked for one.
    public enum ConfigSettingKind: Codable, Hashable, Sendable {
        case number
        case text
        /// One of these.
        case choice([Swift.String])
        /// `true` or `false`.
        case `switch`
        /// A list or an object, written as JSON.
        case json
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        private enum CodingKeys: Swift.String, CodingKey {
            case choice
        }

        public init(from decoder: any Decoder) throws {
            let whole = try decoder.singleValueContainer()
            if let word = try? whole.decode(Swift.String.self) {
                switch word {
                case "number": self = .number
                case "text": self = .text
                case "switch": self = .`switch`
                case "json": self = .json
                default: self = .newer(.string(word))
                }
                return
            }
            let box = try decoder.container(keyedBy: CodingKeys.self)
            if box.contains(.choice) {
                self = .choice(try box.decode([Swift.String].self, forKey: .choice))
            } else {
                self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .number:
                var box = encoder.singleValueContainer()
                try box.encode("number")
            case .text:
                var box = encoder.singleValueContainer()
                try box.encode("text")
            case .choice(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(it, forKey: .choice)
            case .`switch`:
                var box = encoder.singleValueContainer()
                try box.encode("switch")
            case .json:
                var box = encoder.singleValueContainer()
                try box.encode("json")
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// One configured provider.
    public struct ConfiguredProvider: Codable, Hashable, Sendable {
        /// The API it is asked over, or a word for one that is asked over several.
        public var api: Swift.String
        /// Where it is asked, without anything that could be a secret.
        public var baseUrl: Swift.String
        /// The default model, when this provider serves it.
        public var defaultModel: Swift.String?
        /// Where its key comes from and whether it is there, in words. Never the key.
        public var key: Swift.String
        /// Whether its key is known not to be there. The keychain is only asked for names, which
        /// opens no prompt.
        public var keyMissing: Swift.Bool
        public var name: Swift.String
        /// The built-in provider it is, if it is one.
        public var preset: Swift.String?
        /// What it calls itself, for a built-in one.
        public var title: Swift.String?

        public init(
            api: Swift.String,
            baseUrl: Swift.String = "",
            defaultModel: Swift.String? = nil,
            key: Swift.String,
            keyMissing: Swift.Bool = false,
            name: Swift.String,
            preset: Swift.String? = nil,
            title: Swift.String? = nil
        ) {
            self.api = api
            self.baseUrl = baseUrl
            self.defaultModel = defaultModel
            self.key = key
            self.keyMissing = keyMissing
            self.name = name
            self.preset = preset
            self.title = title
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case api
            case baseUrl = "base_url"
            case defaultModel = "default_model"
            case key
            case keyMissing = "key_missing"
            case name
            case preset
            case title
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            api = try box.decode(Swift.String.self, forKey: .api)
            baseUrl = try box.decodeIfPresent(Swift.String.self, forKey: .baseUrl) ?? ""
            defaultModel = try box.decodeIfPresent(Swift.String.self, forKey: .defaultModel)
            key = try box.decode(Swift.String.self, forKey: .key)
            keyMissing = try box.decodeIfPresent(Swift.Bool.self, forKey: .keyMissing) ?? false
            name = try box.decode(Swift.String.self, forKey: .name)
            preset = try box.decodeIfPresent(Swift.String.self, forKey: .preset)
            title = try box.decodeIfPresent(Swift.String.self, forKey: .title)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(api, forKey: .api)
            if baseUrl != "" { try box.encode(baseUrl, forKey: .baseUrl) }
            try box.encodeIfPresent(defaultModel, forKey: .defaultModel)
            try box.encode(key, forKey: .key)
            if keyMissing != false { try box.encode(keyMissing, forKey: .keyMissing) }
            try box.encode(name, forKey: .name)
            try box.encodeIfPresent(preset, forKey: .preset)
            try box.encodeIfPresent(title, forKey: .title)
        }
    }

    public enum ContentKind: RawRepresentable, Codable, Hashable, Sendable {
        case text
        case picture
        /// It has more than the 4 MiB of a text or the 32 MiB of a picture that are read.
        case large
        /// Neither text nor a picture, or a kind that this build does not know.
        case other
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "text": self = .text
            case "picture": self = .picture
            case "large": self = .large
            case "other": self = .other
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .text: "text"
            case .picture: "picture"
            case .large: "large"
            case .other: "other"
            case .newer(let word): word
            }
        }
    }

    /// A piece of user content.
    ///
    /// An attachment never carries its bytes: `blob` names a payload in the
    /// session's blob store, so the log stays small and a fork or a replay finds the
    /// same bytes by hash. A request carries the bytes beside its messages, in
    /// `ModelRequest::media`.
    ///
    /// Non-exhaustive so a provider plugin's wildcard arm is where it reports a
    /// part its dialect cannot send, and a later kind of part does not break it.
    public enum ContentPart: Codable, Hashable, Sendable {
        case text(Text)
        case image(Image)
        /// A document the model reads whole, such as a PDF.
        case document(Document)
        /// A recording the model listens to. It mirrors `ContentPart::Document`: the
        /// bytes live in the blob store, and the name is what the endpoint is told and
        /// a surface shows.
        case audio(Audio)
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        public struct Text: Codable, Hashable, Sendable {
            public var text: Swift.String

            public init(
                text: Swift.String
            ) {
                self.text = text
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case text
            }
        }

        public struct Image: Codable, Hashable, Sendable {
            public var blob: Servo.BlobRef
            public var mediaType: Swift.String
            /// What the person called it, usually the file name. Absent in a log
            /// written before attachments shipped.
            public var name: Swift.String?

            public init(
                blob: Servo.BlobRef,
                mediaType: Swift.String,
                name: Swift.String? = nil
            ) {
                self.blob = blob
                self.mediaType = mediaType
                self.name = name
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case blob
                case mediaType = "media_type"
                case name
            }
        }

        /// A document the model reads whole, such as a PDF.
        public struct Document: Codable, Hashable, Sendable {
            public var blob: Servo.BlobRef
            public var mediaType: Swift.String
            /// The name the endpoint is told and a surface shows.
            public var name: Swift.String

            public init(
                blob: Servo.BlobRef,
                mediaType: Swift.String,
                name: Swift.String
            ) {
                self.blob = blob
                self.mediaType = mediaType
                self.name = name
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case blob
                case mediaType = "media_type"
                case name
            }
        }

        /// A recording the model listens to. It mirrors `ContentPart::Document`: the
        /// bytes live in the blob store, and the name is what the endpoint is told and
        /// a surface shows.
        public struct Audio: Codable, Hashable, Sendable {
            public var blob: Servo.BlobRef
            public var mediaType: Swift.String
            public var name: Swift.String

            public init(
                blob: Servo.BlobRef,
                mediaType: Swift.String,
                name: Swift.String
            ) {
                self.blob = blob
                self.mediaType = mediaType
                self.name = name
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case blob
                case mediaType = "media_type"
                case name
            }
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case type
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            switch try box.decode(Swift.String.self, forKey: .type) {
            case "text": self = .text(try Text(from: decoder))
            case "image": self = .image(try Image(from: decoder))
            case "document": self = .document(try Document(from: decoder))
            case "audio": self = .audio(try Audio(from: decoder))
            default: self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .text(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("text", forKey: .type)
                try it.encode(to: encoder)
            case .image(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("image", forKey: .type)
                try it.encode(to: encoder)
            case .document(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("document", forKey: .type)
                try it.encode(to: encoder)
            case .audio(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("audio", forKey: .type)
                try it.encode(to: encoder)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// What a context edit does to the model's view of the transcript.
    ///
    /// The log is never rewritten: an edit is its own record, and the view a policy
    /// builds from the log changes while the stored messages stay as they were.
    public enum ContextOp: RawRepresentable, Codable, Hashable, Sendable {
        /// Leave the messages out of the view.
        case drop
        /// Replace the messages in the view with one summary.
        case summarize
        /// Protect the messages from a later `drop` or `summarize`.
        case pin
        /// Withdraw a pin.
        case unpin
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "drop": self = .drop
            case "summarize": self = .summarize
            case "pin": self = .pin
            case "unpin": self = .unpin
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .drop: "drop"
            case .summarize: "summarize"
            case .pin: "pin"
            case .unpin: "unpin"
            case .newer(let word): word
            }
        }
    }

    /// How full a session's context is.
    public struct ContextUse: Codable, Hashable, Sendable {
        /// The input tokens of the last request, when they are known and nothing was edited
        /// since.
        public var used: Swift.UInt64?
        /// The model's context window in tokens, when anything states it.
        public var window: Swift.UInt64?

        public init(
            used: Swift.UInt64? = nil,
            window: Swift.UInt64? = nil
        ) {
            self.used = used
            self.window = window
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case used
            case window
        }
    }

    /// What a block adds to the line that stands for folded blocks. What is left out is 0.
    public struct Counts: Codable, Hashable, Sendable {
        public var agentsFinished: Swift.UInt64
        public var agentsStarted: Swift.UInt64
        /// Commands that none of the others count.
        public var commands: Swift.UInt64
        public var jobs: Swift.UInt64
        public var mcpCalls: Swift.UInt64
        /// What became of memories.
        public var memories: Servo.MemoryCounts?
        /// Questions that a command asked the owner.
        public var questions: Swift.UInt64
        public var skills: Swift.UInt64
        /// Time spent thinking.
        public var thoughtMs: Swift.UInt64

        public init(
            agentsFinished: Swift.UInt64 = 0,
            agentsStarted: Swift.UInt64 = 0,
            commands: Swift.UInt64 = 0,
            jobs: Swift.UInt64 = 0,
            mcpCalls: Swift.UInt64 = 0,
            memories: Servo.MemoryCounts? = nil,
            questions: Swift.UInt64 = 0,
            skills: Swift.UInt64 = 0,
            thoughtMs: Swift.UInt64 = 0
        ) {
            self.agentsFinished = agentsFinished
            self.agentsStarted = agentsStarted
            self.commands = commands
            self.jobs = jobs
            self.mcpCalls = mcpCalls
            self.memories = memories
            self.questions = questions
            self.skills = skills
            self.thoughtMs = thoughtMs
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case agentsFinished = "agents_finished"
            case agentsStarted = "agents_started"
            case commands
            case jobs
            case mcpCalls = "mcp_calls"
            case memories
            case questions
            case skills
            case thoughtMs = "thought_ms"
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            agentsFinished = try box.decodeIfPresent(Swift.UInt64.self, forKey: .agentsFinished) ?? 0
            agentsStarted = try box.decodeIfPresent(Swift.UInt64.self, forKey: .agentsStarted) ?? 0
            commands = try box.decodeIfPresent(Swift.UInt64.self, forKey: .commands) ?? 0
            jobs = try box.decodeIfPresent(Swift.UInt64.self, forKey: .jobs) ?? 0
            mcpCalls = try box.decodeIfPresent(Swift.UInt64.self, forKey: .mcpCalls) ?? 0
            memories = try box.decodeIfPresent(Servo.MemoryCounts.self, forKey: .memories)
            questions = try box.decodeIfPresent(Swift.UInt64.self, forKey: .questions) ?? 0
            skills = try box.decodeIfPresent(Swift.UInt64.self, forKey: .skills) ?? 0
            thoughtMs = try box.decodeIfPresent(Swift.UInt64.self, forKey: .thoughtMs) ?? 0
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if agentsFinished != 0 { try box.encode(agentsFinished, forKey: .agentsFinished) }
            if agentsStarted != 0 { try box.encode(agentsStarted, forKey: .agentsStarted) }
            if commands != 0 { try box.encode(commands, forKey: .commands) }
            if jobs != 0 { try box.encode(jobs, forKey: .jobs) }
            if mcpCalls != 0 { try box.encode(mcpCalls, forKey: .mcpCalls) }
            try box.encodeIfPresent(memories, forKey: .memories)
            if questions != 0 { try box.encode(questions, forKey: .questions) }
            if skills != 0 { try box.encode(skills, forKey: .skills) }
            if thoughtMs != 0 { try box.encode(thoughtMs, forKey: .thoughtMs) }
        }
    }

    /// Make the folder of a new project, which is trusted, since nothing is in it.
    ///
    /// Refused with `exists` when something is at `path`. The folder it is made in has to be
    /// there.
    public struct CreateWorkspace: Codable, Hashable, Sendable {
        /// Whether to make it a git repository, which has no commit yet.
        public var git: Swift.Bool
        /// As `SetWorkspace::name`.
        public var name: Swift.String?
        public var path: Swift.String

        public init(
            git: Swift.Bool = false,
            name: Swift.String? = nil,
            path: Swift.String
        ) {
            self.git = git
            self.name = name
            self.path = path
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case git
            case name
            case path
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            git = try box.decodeIfPresent(Swift.Bool.self, forKey: .git) ?? false
            name = try box.decodeIfPresent(Swift.String.self, forKey: .name)
            path = try box.decode(Swift.String.self, forKey: .path)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if git != false { try box.encode(git, forKey: .git) }
            try box.encodeIfPresent(name, forKey: .name)
            try box.encode(path, forKey: .path)
        }
    }

    /// The answer to `ReadData`.
    public enum Data: Codable, Hashable, Sendable {
        case prompt(Prompt)
        case request(Request)
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        public struct Prompt: Codable, Hashable, Sendable {
            public var report: Servo.PromptReport

            public init(
                report: Servo.PromptReport
            ) {
                self.report = report
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case report
            }
        }

        public struct Request: Codable, Hashable, Sendable {
            public var request: Servo.StoredRequest

            public init(
                request: Servo.StoredRequest
            ) {
                self.request = request
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case request
            }
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case source
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            switch try box.decode(Swift.String.self, forKey: .source) {
            case "prompt": self = .prompt(try Prompt(from: decoder))
            case "request": self = .request(try Request(from: decoder))
            default: self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .prompt(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("prompt", forKey: .source)
                try it.encode(to: encoder)
            case .request(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("request", forKey: .source)
                try it.encode(to: encoder)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// The default model was written.
    public struct DefaultModelSet: Codable, Hashable, Sendable {
        /// The config file that names it.
        public var path: Swift.String

        public init(
            path: Swift.String
        ) {
            self.path = path
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case path
        }
    }

    /// What a definition file says, but for its instructions.
    public struct DefinedAgent: Codable, Hashable, Sendable {
        public var description: Swift.String
        /// Whether an app can change it. One in a folder of another tool it cannot.
        public var editable: Swift.Bool
        public var effort: Servo.ReasoningEffort?
        public var limits: Servo.SpendLimits?
        /// As it is written, so it may be a short name. Absent for the model of the session
        /// that starts it.
        public var model: Swift.String?
        public var name: Swift.String
        public var path: Swift.String
        public var readOnly: Swift.Bool
        public var scope: Servo.ConfigScope
        public var worktree: Swift.Bool

        public init(
            description: Swift.String,
            editable: Swift.Bool = false,
            effort: Servo.ReasoningEffort? = nil,
            limits: Servo.SpendLimits? = nil,
            model: Swift.String? = nil,
            name: Swift.String,
            path: Swift.String,
            readOnly: Swift.Bool = false,
            scope: Servo.ConfigScope,
            worktree: Swift.Bool = false
        ) {
            self.description = description
            self.editable = editable
            self.effort = effort
            self.limits = limits
            self.model = model
            self.name = name
            self.path = path
            self.readOnly = readOnly
            self.scope = scope
            self.worktree = worktree
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case description
            case editable
            case effort
            case limits
            case model
            case name
            case path
            case readOnly = "read_only"
            case scope
            case worktree
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            description = try box.decode(Swift.String.self, forKey: .description)
            editable = try box.decodeIfPresent(Swift.Bool.self, forKey: .editable) ?? false
            effort = try box.decodeIfPresent(Servo.ReasoningEffort.self, forKey: .effort)
            limits = try box.decodeIfPresent(Servo.SpendLimits.self, forKey: .limits)
            model = try box.decodeIfPresent(Swift.String.self, forKey: .model)
            name = try box.decode(Swift.String.self, forKey: .name)
            path = try box.decode(Swift.String.self, forKey: .path)
            readOnly = try box.decodeIfPresent(Swift.Bool.self, forKey: .readOnly) ?? false
            scope = try box.decode(Servo.ConfigScope.self, forKey: .scope)
            worktree = try box.decodeIfPresent(Swift.Bool.self, forKey: .worktree) ?? false
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(description, forKey: .description)
            if editable != false { try box.encode(editable, forKey: .editable) }
            try box.encodeIfPresent(effort, forKey: .effort)
            try box.encodeIfPresent(limits, forKey: .limits)
            try box.encodeIfPresent(model, forKey: .model)
            try box.encode(name, forKey: .name)
            try box.encode(path, forKey: .path)
            if readOnly != false { try box.encode(readOnly, forKey: .readOnly) }
            try box.encode(scope, forKey: .scope)
            if worktree != false { try box.encode(worktree, forKey: .worktree) }
        }
    }

    public struct DefinedAgents: Codable, Hashable, Sendable {
        /// By name. Of two with one name, only the one that is used.
        public var agents: [Servo.DefinedAgent]
        /// The files that could not be read.
        public var warnings: [Servo.Warning]

        public init(
            agents: [Servo.DefinedAgent],
            warnings: [Servo.Warning] = []
        ) {
            self.agents = agents
            self.warnings = warnings
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case agents
            case warnings
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            agents = try box.decode([Servo.DefinedAgent].self, forKey: .agents)
            warnings = try box.decodeIfPresent([Servo.Warning].self, forKey: .warnings) ?? []
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(agents, forKey: .agents)
            if warnings != [] { try box.encode(warnings, forKey: .warnings) }
        }
    }

    /// Delete a definition that an app can change.
    public struct DeleteAgent: Codable, Hashable, Sendable {
        public var cwd: Swift.String?
        public var hash: Servo.Sha256Hex
        public var path: Swift.String

        public init(
            cwd: Swift.String? = nil,
            hash: Servo.Sha256Hex,
            path: Swift.String
        ) {
            self.cwd = cwd
            self.hash = hash
            self.path = path
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case cwd
            case hash
            case path
        }
    }

    /// Delete a session for good, as the person agreed to.
    public struct DeleteSession: Codable, Hashable, Sendable {
        /// What the person was shown, as it was given. When something else would go now, nothing
        /// is deleted.
        public var agreed: Servo.Deletion

        public init(
            agreed: Servo.Deletion
        ) {
            self.agreed = agreed
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case agreed
        }
    }

    /// A session that is deleted.
    public struct Deleted: Codable, Hashable, Sendable {
        /// What stays for good, though it was to go: a hook blocked its removal.
        public var kept: [Servo.Kept]
        /// What could not be removed, and is tried again at the next start.
        public var left: [Swift.String]

        public init(
            kept: [Servo.Kept],
            left: [Swift.String]
        ) {
            self.kept = kept
            self.left = left
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case kept
            case left
        }
    }

    /// What goes with a session that is deleted, for the person to agree to.
    public struct Deletion: Codable, Hashable, Sendable {
        /// How many agents go with it.
        public var agents: Swift.Int
        /// What it takes on disk with its agents.
        public var bytes: Swift.UInt64
        public var id: Servo.SessionId
        /// Whether the person keeps it.
        public var kept: Swift.Bool
        /// When it or an agent of it was last used, as RFC 3339 UTC.
        public var lastUsed: Swift.String
        /// How many messages the person and the model wrote in it, without its agents.
        public var messages: Swift.Int
        /// Whether the only copy of some uncommitted work goes with it, or may.
        public var onlyCopy: Swift.Bool
        public var stays: [Servo.Stays]
        /// What a listing calls it.
        public var title: Swift.String?

        public init(
            agents: Swift.Int,
            bytes: Swift.UInt64,
            id: Servo.SessionId,
            kept: Swift.Bool,
            lastUsed: Swift.String,
            messages: Swift.Int,
            onlyCopy: Swift.Bool,
            stays: [Servo.Stays],
            title: Swift.String? = nil
        ) {
            self.agents = agents
            self.bytes = bytes
            self.id = id
            self.kept = kept
            self.lastUsed = lastUsed
            self.messages = messages
            self.onlyCopy = onlyCopy
            self.stays = stays
            self.title = title
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case agents
            case bytes
            case id
            case kept
            case lastUsed = "last_used"
            case messages
            case onlyCopy = "only_copy"
            case stays
            case title
        }
    }

    /// Where a steered message went.
    public enum DeliveryKind: RawRepresentable, Codable, Hashable, Sendable {
        /// Into the running turn.
        case steered
        /// Into the queue, as a turn of its own.
        case queued
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "steered": self = .steered
            case "queued": self = .queued
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .steered: "steered"
            case .queued: "queued"
            case .newer(let word): word
            }
        }
    }

    /// One thing the sandbox refused a command.
    public struct Denial: Codable, Hashable, Sendable {
        /// The executor's name for the refused operation, e.g. `file-write-create`.
        public var operation: Swift.String
        /// The path or address it was refused on.
        public var target: Swift.String

        public init(
            operation: Swift.String,
            target: Swift.String
        ) {
            self.operation = operation
            self.target = target
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case operation
            case target
        }
    }

    /// The text behind a row.
    public struct DetailText: Codable, Hashable, Sendable {
        /// What is behind a row of a browser.
        public var parts: [Servo.PagePart]
        /// What is behind a row of a table.
        public var text: Swift.String

        public init(
            parts: [Servo.PagePart] = [],
            text: Swift.String = ""
        ) {
            self.parts = parts
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case parts
            case text
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            parts = try box.decodeIfPresent([Servo.PagePart].self, forKey: .parts) ?? []
            text = try box.decodeIfPresent(Swift.String.self, forKey: .text) ?? ""
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if parts != [] { try box.encode(parts, forKey: .parts) }
            if text != "" { try box.encode(text, forKey: .text) }
        }
    }

    /// What a `PageContent::Diagram` draws.
    public struct Diagram: Codable, Hashable, Sendable {
        /// What can be done whatever box the person is on.
        public var actions: [Servo.PageAction]
        public var boxes: [Servo.DiagramBox]
        public var groups: [Servo.DiagramGroup]
        public var links: [Servo.DiagramLink]
        /// The box the page opens on, by its place. When the page is shown anew, one other than
        /// the first takes the person there.
        public var start: Swift.Int
        /// The workflow that the title of its page begins with, as it is written there.
        public var workflow: Swift.String?

        public init(
            actions: [Servo.PageAction] = [],
            boxes: [Servo.DiagramBox],
            groups: [Servo.DiagramGroup] = [],
            links: [Servo.DiagramLink] = [],
            start: Swift.Int = 0,
            workflow: Swift.String? = nil
        ) {
            self.actions = actions
            self.boxes = boxes
            self.groups = groups
            self.links = links
            self.start = start
            self.workflow = workflow
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case actions
            case boxes
            case groups
            case links
            case start
            case workflow
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            actions = try box.decodeIfPresent([Servo.PageAction].self, forKey: .actions) ?? []
            boxes = try box.decode([Servo.DiagramBox].self, forKey: .boxes)
            groups = try box.decodeIfPresent([Servo.DiagramGroup].self, forKey: .groups) ?? []
            links = try box.decodeIfPresent([Servo.DiagramLink].self, forKey: .links) ?? []
            start = try box.decodeIfPresent(Swift.Int.self, forKey: .start) ?? 0
            workflow = try box.decodeIfPresent(Swift.String.self, forKey: .workflow)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if actions != [] { try box.encode(actions, forKey: .actions) }
            try box.encode(boxes, forKey: .boxes)
            if groups != [] { try box.encode(groups, forKey: .groups) }
            if links != [] { try box.encode(links, forKey: .links) }
            if start != 0 { try box.encode(start, forKey: .start) }
            try box.encodeIfPresent(workflow, forKey: .workflow)
        }
    }

    /// One box.
    public struct DiagramBox: Codable, Hashable, Sendable {
        /// What is said of it under the diagram while the person is on it.
        public var about: Servo.BrowserCell?
        /// What can be done to it, the most likely first.
        public var actions: [Servo.PageAction]
        /// What stays the same when the page is shown anew, and what
        /// `PageAct::rows` calls it.
        public var id: Swift.String
        /// The group that it is in, by its place.
        public var inside: Swift.Int?
        /// The line at its top.
        public var name: Swift.String
        /// The line under that, such as how it stands. A space goes between two cells.
        public var state: [Servo.BrowserCell]

        public init(
            about: Servo.BrowserCell? = nil,
            actions: [Servo.PageAction] = [],
            id: Swift.String,
            inside: Swift.Int? = nil,
            name: Swift.String,
            state: [Servo.BrowserCell] = []
        ) {
            self.about = about
            self.actions = actions
            self.id = id
            self.inside = inside
            self.name = name
            self.state = state
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case about
            case actions
            case id
            case inside
            case name
            case state
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            about = try box.decodeIfPresent(Servo.BrowserCell.self, forKey: .about)
            actions = try box.decodeIfPresent([Servo.PageAction].self, forKey: .actions) ?? []
            id = try box.decode(Swift.String.self, forKey: .id)
            inside = try box.decodeIfPresent(Swift.Int.self, forKey: .inside)
            name = try box.decode(Swift.String.self, forKey: .name)
            state = try box.decodeIfPresent([Servo.BrowserCell].self, forKey: .state) ?? []
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(about, forKey: .about)
            if actions != [] { try box.encode(actions, forKey: .actions) }
            try box.encode(id, forKey: .id)
            try box.encodeIfPresent(inside, forKey: .inside)
            try box.encode(name, forKey: .name)
            if state != [] { try box.encode(state, forKey: .state) }
        }
    }

    /// What an arrow begins or ends at, by its place.
    public enum DiagramEnd: Codable, Hashable, Sendable {
        case box(Swift.Int)
        case group(Swift.Int)
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        private enum CodingKeys: Swift.String, CodingKey {
            case box
            case group
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            if box.contains(.box) {
                self = .box(try box.decode(Swift.Int.self, forKey: .box))
            } else if box.contains(.group) {
                self = .group(try box.decode(Swift.Int.self, forKey: .group))
            } else {
                self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .box(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(it, forKey: .box)
            case .group(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(it, forKey: .group)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// A frame around boxes that belong together.
    public struct DiagramGroup: Codable, Hashable, Sendable {
        /// The group that it is in, by its place, which is before its own.
        public var inside: Swift.Int?
        /// What stands in its edge.
        public var title: Swift.String

        public init(
            inside: Swift.Int? = nil,
            title: Swift.String
        ) {
            self.inside = inside
            self.title = title
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case inside
            case title
        }
    }

    /// An arrow.
    public struct DiagramLink: Codable, Hashable, Sendable {
        public var from: Servo.DiagramEnd
        public var to: Servo.DiagramEnd

        public init(
            from: Servo.DiagramEnd,
            to: Servo.DiagramEnd
        ) {
            self.from = from
            self.to = to
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case from
            case to
        }
    }

    /// The places the wire format of one API varies between endpoints, as the encoder
    /// sees them.
    ///
    /// The default is the encoder's original behavior, so a request that sets none of
    /// these encodes to the same bytes as before.
    public struct Dialect: Codable, Hashable, Sendable {
        /// Whether a structured answer is asked for with the `responseFormat` of
        /// Google's own Generate Content API, and not the older `responseJsonSchema`.
        public var googleResponseFormat: Swift.Bool
        public var reasoningEcho: Servo.ReasoningEcho
        /// Whether each tool schema is rewritten to the strict form the endpoint
        /// validates arguments against.
        public var strictTools: Swift.Bool
        public var systemRole: Servo.SystemRole

        public init(
            googleResponseFormat: Swift.Bool = false,
            reasoningEcho: Servo.ReasoningEcho = Servo.ReasoningEcho.undeclared,
            strictTools: Swift.Bool = false,
            systemRole: Servo.SystemRole = Servo.SystemRole.system
        ) {
            self.googleResponseFormat = googleResponseFormat
            self.reasoningEcho = reasoningEcho
            self.strictTools = strictTools
            self.systemRole = systemRole
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case googleResponseFormat = "google_response_format"
            case reasoningEcho = "reasoning_echo"
            case strictTools = "strict_tools"
            case systemRole = "system_role"
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            googleResponseFormat = try box.decodeIfPresent(Swift.Bool.self, forKey: .googleResponseFormat) ?? false
            reasoningEcho = try box.decodeIfPresent(Servo.ReasoningEcho.self, forKey: .reasoningEcho) ?? Servo.ReasoningEcho.undeclared
            strictTools = try box.decodeIfPresent(Swift.Bool.self, forKey: .strictTools) ?? false
            systemRole = try box.decodeIfPresent(Servo.SystemRole.self, forKey: .systemRole) ?? Servo.SystemRole.system
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if googleResponseFormat != false { try box.encode(googleResponseFormat, forKey: .googleResponseFormat) }
            if reasoningEcho != Servo.ReasoningEcho.undeclared { try box.encode(reasoningEcho, forKey: .reasoningEcho) }
            if strictTools != false { try box.encode(strictTools, forKey: .strictTools) }
            if systemRole != Servo.SystemRole.system { try box.encode(systemRole, forKey: .systemRole) }
        }
    }

    /// One line of a comparison.
    public struct DiffLine: Codable, Hashable, Sendable {
        public var side: Servo.LineSide
        /// Without its line break, and otherwise as it is in the file.
        public var text: Swift.String
        /// Whether the file ends here without a line break.
        public var unended: Swift.Bool

        public init(
            side: Servo.LineSide,
            text: Swift.String,
            unended: Swift.Bool = false
        ) {
            self.side = side
            self.text = text
            self.unended = unended
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case side
            case text
            case unended
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            side = try box.decode(Servo.LineSide.self, forKey: .side)
            text = try box.decode(Swift.String.self, forKey: .text)
            unended = try box.decodeIfPresent(Swift.Bool.self, forKey: .unended) ?? false
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(side, forKey: .side)
            try box.encode(text, forKey: .text)
            if unended != false { try box.encode(unended, forKey: .unended) }
        }
    }

    public struct DoctorCheck: Codable, Hashable, Sendable {
        /// What to do about it.
        public var hint: Swift.String?
        /// Which check it is, such as `credentials`.
        public var id: Swift.String
        public var status: Servo.CheckStatus
        /// What was found, on one line.
        public var summary: Swift.String

        public init(
            hint: Swift.String? = nil,
            id: Swift.String,
            status: Servo.CheckStatus,
            summary: Swift.String
        ) {
            self.hint = hint
            self.id = id
            self.status = status
            self.summary = summary
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case hint
            case id
            case status
            case summary
        }
    }

    public struct DoctorReport: Codable, Hashable, Sendable {
        public var checks: [Servo.DoctorCheck]
        /// The worst of all checks.
        public var status: Servo.CheckStatus
        /// What `servo --version` prints.
        public var version: Swift.String

        public init(
            checks: [Servo.DoctorCheck],
            status: Servo.CheckStatus,
            version: Swift.String
        ) {
            self.checks = checks
            self.status = status
            self.version = version
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case checks
            case status
            case version
        }
    }

    /// Drop a message that nobody has read yet, or that was not sent.
    public struct DropQueued: Codable, Hashable, Sendable {
        public var queueId: Servo.QueueId

        public init(
            queueId: Servo.QueueId
        ) {
            self.queueId = queueId
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case queueId = "queue_id"
        }
    }

    /// How keys edit the line in the prompt field.
    public enum EditingMode: RawRepresentable, Codable, Hashable, Sendable {
        /// A plain character is always text.
        case `default`
        /// Vim-style modes: a plain character is text in INSERT and a command in NORMAL.
        case vim
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "default": self = .`default`
            case "vim": self = .vim
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .`default`: "default"
            case .vim: "vim"
            case .newer(let word): word
            }
        }
    }

    /// The result of a method that answers only that it was done.
    public struct EmptyResult: Codable, Hashable, Sendable {

        public init() {}
    }

    /// How a session that was open came to an end.
    public enum Ending: RawRepresentable, Codable, Hashable, Sendable {
        /// It ended in order: somebody stopped it, or there was nothing left for it to do.
        case ended
        /// Its host was lost.
        case crashed
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "ended": self = .ended
            case "crashed": self = .crashed
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .ended: "ended"
            case .crashed: "crashed"
            case .newer(let word): word
            }
        }
    }

    public enum EntryKind: RawRepresentable, Codable, Hashable, Sendable {
        case folder
        case file
        /// It is not followed, wherever it leads.
        case link
        /// Something else, such as a socket, or a kind that this build does not know.
        case other
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "folder": self = .folder
            case "file": self = .file
            case "link": self = .link
            case "other": self = .other
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .folder: "folder"
            case .file: "file"
            case .link: "link"
            case .other: "other"
            case .newer(let word): word
            }
        }
    }

    /// A stable, wire-facing classification for an `Error`.
    ///
    /// Unlike the Rust enum it is open to new variants without breaking existing
    /// matches: consumers serialize the code and keep the message for people.
    public enum ErrorCode: RawRepresentable, Codable, Hashable, Sendable {
        /// Endpoint unreachable.
        case connect
        /// Deadline exceeded.
        case timeout
        /// Provider returned a non-success status.
        case providerStatus
        /// Provider refused the request before sending it.
        case providerRefused
        /// Stream broke or ended early.
        case stream
        /// Body or arguments did not decode.
        case decode
        /// Child process failure.
        case process
        /// Request rejected before work.
        case invalid
        /// Turn asked within its own turn.
        case reentrant
        /// Session writer lock held elsewhere.
        case locked
        /// Secret-store failure.
        case secret
        /// Plugin failure.
        case plugin
        /// An app named a session that it does not have open.
        case notOpen
        /// An app has as many of these under way as it may.
        case tooMany
        /// There is no session by that name.
        case notFound
        /// Something is there already.
        case exists
        /// Servo keeps it from being read.
        case denied
        /// It is not any more as it was read.
        case changed
        /// It takes a project that its owner trusts as it is.
        case untrusted
        /// Something is under way that this would get in the way of.
        case busy
        /// It is off, not installed, or not for whoever asked.
        case notAvailable
        /// Unclassified failure, including codes from a newer peer.
        case other
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "connect": self = .connect
            case "timeout": self = .timeout
            case "provider_status": self = .providerStatus
            case "provider_refused": self = .providerRefused
            case "stream": self = .stream
            case "decode": self = .decode
            case "process": self = .process
            case "invalid": self = .invalid
            case "reentrant": self = .reentrant
            case "locked": self = .locked
            case "secret": self = .secret
            case "plugin": self = .plugin
            case "not_open": self = .notOpen
            case "too_many": self = .tooMany
            case "not_found": self = .notFound
            case "exists": self = .exists
            case "denied": self = .denied
            case "changed": self = .changed
            case "untrusted": self = .untrusted
            case "busy": self = .busy
            case "not_available": self = .notAvailable
            case "other": self = .other
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .connect: "connect"
            case .timeout: "timeout"
            case .providerStatus: "provider_status"
            case .providerRefused: "provider_refused"
            case .stream: "stream"
            case .decode: "decode"
            case .process: "process"
            case .invalid: "invalid"
            case .reentrant: "reentrant"
            case .locked: "locked"
            case .secret: "secret"
            case .plugin: "plugin"
            case .notOpen: "not_open"
            case .tooMany: "too_many"
            case .notFound: "not_found"
            case .exists: "exists"
            case .denied: "denied"
            case .changed: "changed"
            case .untrusted: "untrusted"
            case .busy: "busy"
            case .notAvailable: "not_available"
            case .other: "other"
            case .newer(let word): word
            }
        }
    }

    /// The serializable wire shape of an `Error`.
    ///
    /// Safe to log freely: it never carries a secret value. The code is serialized
    /// as a string, so a future classification reads as an unknown string rather
    /// than failing the log.
    public struct ErrorEnvelope: Codable, Hashable, Sendable {
        /// Stable classification.
        public var code: Servo.ErrorCode
        /// What the person can do about it, when the error knows.
        public var hint: Swift.String?
        /// Human-readable explanation, already safe to record.
        public var message: Swift.String
        /// Whether retrying the same operation could help.
        public var retryable: Swift.Bool
        /// HTTP status, for a provider refusal.
        public var status: Swift.Int?

        public init(
            code: Servo.ErrorCode,
            hint: Swift.String? = nil,
            message: Swift.String,
            retryable: Swift.Bool,
            status: Swift.Int? = nil
        ) {
            self.code = code
            self.hint = hint
            self.message = message
            self.retryable = retryable
            self.status = status
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case code
            case hint
            case message
            case retryable
            case status
        }
    }

    /// The class of a model-endpoint failure. The spec does not enumerate these, so
    /// it is an open string: a new class must not break stored logs.
    public struct ErrorKind: RawRepresentable, Codable, Hashable, Sendable {
        public var rawValue: Swift.String

        public init(rawValue: Swift.String) {
            self.rawValue = rawValue
        }
    }

    /// Why a rerun is being asked about.
    public struct Escalation: Codable, Hashable, Sendable {
        public var denials: [Servo.Denial]
        /// How the denied run ended.
        public var exitCode: Swift.Int?
        /// The narrow grant on offer. Absent when only an unsandboxed run would
        /// get past the denials.
        public var grant: Servo.Capabilities?
        /// One of the denials is a file the owner's entries refuse. A run without the
        /// sandbox would touch it, so that choice is not on offer either.
        public var guarded: Swift.Bool

        public init(
            denials: [Servo.Denial],
            exitCode: Swift.Int? = nil,
            grant: Servo.Capabilities? = nil,
            guarded: Swift.Bool = false
        ) {
            self.denials = denials
            self.exitCode = exitCode
            self.grant = grant
            self.guarded = guarded
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case denials
            case exitCode = "exit_code"
            case grant
            case guarded
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            denials = try box.decode([Servo.Denial].self, forKey: .denials)
            exitCode = try box.decodeIfPresent(Swift.Int.self, forKey: .exitCode)
            grant = try box.decodeIfPresent(Servo.Capabilities.self, forKey: .grant)
            guarded = try box.decodeIfPresent(Swift.Bool.self, forKey: .guarded) ?? false
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(denials, forKey: .denials)
            try box.encodeIfPresent(exitCode, forKey: .exitCode)
            try box.encodeIfPresent(grant, forKey: .grant)
            if guarded != false { try box.encode(guarded, forKey: .guarded) }
        }
    }

    /// The part of what was used that no provider counted, because a request was cut off.
    public struct Estimated: Codable, Hashable, Sendable {
        /// What that cost, in trillionths of a US dollar. Absent when some of it has no known
        /// price.
        public var cost: Swift.UInt64?
        /// How many times a request was cut off. One that was tried again can be several.
        public var requests: Swift.UInt64

        public init(
            cost: Swift.UInt64? = nil,
            requests: Swift.UInt64
        ) {
            self.cost = cost
            self.requests = requests
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case cost
            case requests
        }
    }

    /// One line of `events.jsonl` and of the live broadcast.
    ///
    /// `seq` is present exactly when the event was committed to the log, so a
    /// transient delta carries neither `seq` nor `ts`.
    public struct Event: Codable, Hashable, Sendable {
        public var seq: Swift.UInt64?
        /// RFC 3339 UTC with millisecond precision. The core stamps it, so this
        /// crate stays clock-free.
        public var ts: Swift.String?
        /// What it is, with what only that has.
        public var content: Content

        public enum Content: Codable, Hashable, Sendable {
            case sessionCreated(SessionCreated)
            case sessionResumed(SessionResumed)
            case modelChanged(ModelChanged)
            case modelBackupSkipped(ModelBackupSkipped)
            case sessionReloaded(SessionReloaded)
            case promptRenewed(PromptRenewed)
            case reasoningChanged(ReasoningChanged)
            case sessionRenamed(SessionRenamed)
            case sessionMoved(SessionMoved)
            case forkTaken(ForkTaken)
            case forkUntaken(ForkUntaken)
            case sessionReadOnly
            case userMessage(UserMessage)
            case outsideMessage(OutsideMessage)
            case messageQueued(MessageQueued)
            case messageWithdrawn(MessageWithdrawn)
            case steerRefused(SteerRefused)
            case developerMessage(DeveloperMessage)
            case agentReport(AgentReport)
            case hookContext(HookContext)
            case agentDirected(AgentDirected)
            case agentDirections(AgentDirections)
            case turnStarted(TurnStarted)
            case modelRequest(ModelRequest)
            case thinkingDropped(ThinkingDropped)
            case modelRetry(ModelRetry)
            case modelResponse(ModelResponse)
            case modelSideRequest(ModelSideRequest)
            case modelUnfinished(ModelUnfinished)
            case modelError(ModelError)
            case toolStarted(ToolStarted)
            /// How a command ended, shared by `tool.finished` and `shell.finished`.
            case toolFinished(ToolFinished)
            case toolVetoed(ToolVetoed)
            case shellStarted(ShellStarted)
            /// How a command ended, shared by `tool.finished` and `shell.finished`.
            case shellFinished(ShellFinished)
            case pluginError(PluginError)
            case hookCompleted(HookCompleted)
            case mcpElicitationRequested(McpElicitationRequested)
            case mcpElicitationResolved(McpElicitationResolved)
            case childSpawned(ChildSpawned)
            case agentQueued(AgentQueued)
            case agentEnded(AgentEnded)
            /// One `context.edit` the log recorded, in the shape a context policy reads it.
            case contextEdit(ContextEdit)
            case turnFinished(TurnFinished)
            case commandReaped(CommandReaped)
            case commandInvoked(CommandInvoked)
            case commandFinished(CommandFinished)
            case approvalRequested(ApprovalRequested)
            case approvalResolved(ApprovalResolved)
            case permissionReviewed(PermissionReviewed)
            case permissionRequested(PermissionRequested)
            case permissionResolved(PermissionResolved)
            case permissionRemembered(PermissionRemembered)
            case permissionForgotten(PermissionForgotten)
            case permissionModeChanged(PermissionModeChanged)
            case budgetChanged(BudgetChanged)
            case grantRequested(GrantRequested)
            case grantResolved(GrantResolved)
            case grantForgotten(GrantForgotten)
            /// What a surface shows of a question beside its words.
            case questionRequested(QuestionRequested)
            case questionResolved(QuestionResolved)
            case sessionWarning(SessionWarning)
            case sessionNotice(SessionNotice)
            /// The checked answer of a run: its value, or why it does not fit.
            case runResult(RunResult)
            /// What a run holds its session to until it ends. After that the session has what its
            /// config says again.
            case runStarted(RunStarted)
            case runEnded(RunEnded)
            case pluginEvent(PluginEvent)
            /// Broadcast only: input steered into `from_turn` was not read by it and now
            /// opens `turn_id` as the next turn.
            case steeringRequeued(SteeringRequeued)
            /// Broadcast only: the streamed reasoning, text, and tool-call fragments.
            case modelDelta(ModelDelta)
            /// Broadcast only: output as it arrives.
            case toolOutput(ToolOutput)
            /// Broadcast only: a command's output as it arrives, already redacted.
            case shellOutput(ShellOutput)
            /// Broadcast only: something a plugin is busy with now. The `session.notice` or
            /// warning that says how it went takes its place, so it is never logged: a log
            /// must not say that something is running which no longer is.
            case sessionProgress(SessionProgress)
            /// Broadcast only: the messages that wait to be read, whole, each time the list
            /// changes.
            case queueChanged(QueueChanged)
            /// Broadcast only: the session needs its owner, stopped with an error, or has
            /// finished. A session with nobody to tell, such as a headless run's, sends none.
            case sessionAttention(SessionAttention)
            /// A form that is newer than this app, as it was sent.
            case newer(JSONValue)

            public struct SessionCreated: Codable, Hashable, Sendable {
                /// The encoder implementation serving `provider`.
                public var api: Swift.String
                /// The automation that started this session. A fork of it was started by a person.
                public var automation: Servo.AutomationRun?
                /// Whether it began as a chat, in a folder of its own that is no project.
                public var chat: Swift.Bool
                public var cwd: Swift.String
                /// How many spawns separate this session from one a person started.
                public var depth: Swift.Int
                public var executor: Swift.String
                /// The session and turn this one was copied from, when it is a fork.
                /// Absent for a session started from nothing.
                public var forkedFrom: Servo.ForkedFrom?
                public var model: Swift.String
                public var parentId: Servo.SessionId?
                public var plugins: [Servo.PluginRef]
                /// The configured endpoint name, not the encoder.
                public var provider: Swift.String
                /// The effort the session started on, when its model supports effort
                /// control. Absent means the model's default or no control at all.
                public var reasoningEffort: Servo.ReasoningEffort?
                public var schemaVersion: Swift.Int
                public var servoVersion: Swift.String
                public var sessionId: Servo.SessionId
                /// What the person or program used that started it. Absent for one from before this
                /// was recorded, and for an agent's.
                public var source: Servo.SessionSource?
                public var systemPromptBlob: Servo.BlobRef
                /// What the prompt was put together from. Absent where a reader finds it in an
                /// earlier record of the same prompt, and in a log written before it was kept.
                public var systemPromptLayout: Servo.PromptLayout?
                public var systemPromptSha256: Servo.Sha256Hex

                public init(
                    api: Swift.String,
                    automation: Servo.AutomationRun? = nil,
                    chat: Swift.Bool = false,
                    cwd: Swift.String,
                    depth: Swift.Int = 0,
                    executor: Swift.String,
                    forkedFrom: Servo.ForkedFrom? = nil,
                    model: Swift.String,
                    parentId: Servo.SessionId? = nil,
                    plugins: [Servo.PluginRef],
                    provider: Swift.String,
                    reasoningEffort: Servo.ReasoningEffort? = nil,
                    schemaVersion: Swift.Int,
                    servoVersion: Swift.String,
                    sessionId: Servo.SessionId,
                    source: Servo.SessionSource? = nil,
                    systemPromptBlob: Servo.BlobRef,
                    systemPromptLayout: Servo.PromptLayout? = nil,
                    systemPromptSha256: Servo.Sha256Hex
                ) {
                    self.api = api
                    self.automation = automation
                    self.chat = chat
                    self.cwd = cwd
                    self.depth = depth
                    self.executor = executor
                    self.forkedFrom = forkedFrom
                    self.model = model
                    self.parentId = parentId
                    self.plugins = plugins
                    self.provider = provider
                    self.reasoningEffort = reasoningEffort
                    self.schemaVersion = schemaVersion
                    self.servoVersion = servoVersion
                    self.sessionId = sessionId
                    self.source = source
                    self.systemPromptBlob = systemPromptBlob
                    self.systemPromptLayout = systemPromptLayout
                    self.systemPromptSha256 = systemPromptSha256
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case api
                    case automation
                    case chat
                    case cwd
                    case depth
                    case executor
                    case forkedFrom = "forked_from"
                    case model
                    case parentId = "parent_id"
                    case plugins
                    case provider
                    case reasoningEffort = "reasoning_effort"
                    case schemaVersion = "schema_version"
                    case servoVersion = "servo_version"
                    case sessionId = "session_id"
                    case source
                    case systemPromptBlob = "system_prompt_blob"
                    case systemPromptLayout = "system_prompt_layout"
                    case systemPromptSha256 = "system_prompt_sha256"
                }

                public init(from decoder: any Decoder) throws {
                    let box = try decoder.container(keyedBy: CodingKeys.self)
                    api = try box.decode(Swift.String.self, forKey: .api)
                    automation = try box.decodeIfPresent(Servo.AutomationRun.self, forKey: .automation)
                    chat = try box.decodeIfPresent(Swift.Bool.self, forKey: .chat) ?? false
                    cwd = try box.decode(Swift.String.self, forKey: .cwd)
                    depth = try box.decodeIfPresent(Swift.Int.self, forKey: .depth) ?? 0
                    executor = try box.decode(Swift.String.self, forKey: .executor)
                    forkedFrom = try box.decodeIfPresent(Servo.ForkedFrom.self, forKey: .forkedFrom)
                    model = try box.decode(Swift.String.self, forKey: .model)
                    parentId = try box.decodeIfPresent(Servo.SessionId.self, forKey: .parentId)
                    plugins = try box.decode([Servo.PluginRef].self, forKey: .plugins)
                    provider = try box.decode(Swift.String.self, forKey: .provider)
                    reasoningEffort = try box.decodeIfPresent(Servo.ReasoningEffort.self, forKey: .reasoningEffort)
                    schemaVersion = try box.decode(Swift.Int.self, forKey: .schemaVersion)
                    servoVersion = try box.decode(Swift.String.self, forKey: .servoVersion)
                    sessionId = try box.decode(Servo.SessionId.self, forKey: .sessionId)
                    source = try box.decodeIfPresent(Servo.SessionSource.self, forKey: .source)
                    systemPromptBlob = try box.decode(Servo.BlobRef.self, forKey: .systemPromptBlob)
                    systemPromptLayout = try box.decodeIfPresent(Servo.PromptLayout.self, forKey: .systemPromptLayout)
                    systemPromptSha256 = try box.decode(Servo.Sha256Hex.self, forKey: .systemPromptSha256)
                }

                public func encode(to encoder: any Encoder) throws {
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode(api, forKey: .api)
                    try box.encodeIfPresent(automation, forKey: .automation)
                    if chat != false { try box.encode(chat, forKey: .chat) }
                    try box.encode(cwd, forKey: .cwd)
                    if depth != 0 { try box.encode(depth, forKey: .depth) }
                    try box.encode(executor, forKey: .executor)
                    try box.encodeIfPresent(forkedFrom, forKey: .forkedFrom)
                    try box.encode(model, forKey: .model)
                    try box.encodeIfPresent(parentId, forKey: .parentId)
                    try box.encode(plugins, forKey: .plugins)
                    try box.encode(provider, forKey: .provider)
                    try box.encodeIfPresent(reasoningEffort, forKey: .reasoningEffort)
                    try box.encode(schemaVersion, forKey: .schemaVersion)
                    try box.encode(servoVersion, forKey: .servoVersion)
                    try box.encode(sessionId, forKey: .sessionId)
                    try box.encodeIfPresent(source, forKey: .source)
                    try box.encode(systemPromptBlob, forKey: .systemPromptBlob)
                    try box.encodeIfPresent(systemPromptLayout, forKey: .systemPromptLayout)
                    try box.encode(systemPromptSha256, forKey: .systemPromptSha256)
                }
            }

            public struct SessionResumed: Codable, Hashable, Sendable {
                /// Bytes dropped from a torn tail, so a reader can say a line was lost.
                public var droppedBytes: Swift.UInt64
                /// Present only when this run's model differs from the one the log
                /// recorded, which is what `-m` on a resume does.
                public var model: Swift.String?
                public var provider: Swift.String?
                /// The effort this run resumed on, when it differs from what the log
                /// recorded because `--effort` named one. Absent leaves the recorded
                /// effort in place.
                public var reasoningEffort: Servo.ReasoningEffort?
                /// Committed events the log held when it was opened, including the ones
                /// recovery synthesized.
                public var recoveredEvents: Swift.UInt64
                /// The event-log schema version that wrote this record. A resumed run's
                /// `--json` stream starts here, so it is the stream's schema version too.
                /// A record written before this field existed reads as schema 1.
                public var schemaVersion: Swift.Int
                public var servoVersion: Swift.String
                public var systemPromptBlob: Servo.BlobRef
                /// What the prompt was put together from. Absent where a reader finds it in an
                /// earlier record of the same prompt, and in a log written before it was kept.
                public var systemPromptLayout: Servo.PromptLayout?
                public var systemPromptSha256: Servo.Sha256Hex

                public init(
                    droppedBytes: Swift.UInt64,
                    model: Swift.String? = nil,
                    provider: Swift.String? = nil,
                    reasoningEffort: Servo.ReasoningEffort? = nil,
                    recoveredEvents: Swift.UInt64,
                    schemaVersion: Swift.Int = 13,
                    servoVersion: Swift.String,
                    systemPromptBlob: Servo.BlobRef,
                    systemPromptLayout: Servo.PromptLayout? = nil,
                    systemPromptSha256: Servo.Sha256Hex
                ) {
                    self.droppedBytes = droppedBytes
                    self.model = model
                    self.provider = provider
                    self.reasoningEffort = reasoningEffort
                    self.recoveredEvents = recoveredEvents
                    self.schemaVersion = schemaVersion
                    self.servoVersion = servoVersion
                    self.systemPromptBlob = systemPromptBlob
                    self.systemPromptLayout = systemPromptLayout
                    self.systemPromptSha256 = systemPromptSha256
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case droppedBytes = "dropped_bytes"
                    case model
                    case provider
                    case reasoningEffort = "reasoning_effort"
                    case recoveredEvents = "recovered_events"
                    case schemaVersion = "schema_version"
                    case servoVersion = "servo_version"
                    case systemPromptBlob = "system_prompt_blob"
                    case systemPromptLayout = "system_prompt_layout"
                    case systemPromptSha256 = "system_prompt_sha256"
                }

                public init(from decoder: any Decoder) throws {
                    let box = try decoder.container(keyedBy: CodingKeys.self)
                    droppedBytes = try box.decode(Swift.UInt64.self, forKey: .droppedBytes)
                    model = try box.decodeIfPresent(Swift.String.self, forKey: .model)
                    provider = try box.decodeIfPresent(Swift.String.self, forKey: .provider)
                    reasoningEffort = try box.decodeIfPresent(Servo.ReasoningEffort.self, forKey: .reasoningEffort)
                    recoveredEvents = try box.decode(Swift.UInt64.self, forKey: .recoveredEvents)
                    schemaVersion = try box.decodeIfPresent(Swift.Int.self, forKey: .schemaVersion) ?? 13
                    servoVersion = try box.decode(Swift.String.self, forKey: .servoVersion)
                    systemPromptBlob = try box.decode(Servo.BlobRef.self, forKey: .systemPromptBlob)
                    systemPromptLayout = try box.decodeIfPresent(Servo.PromptLayout.self, forKey: .systemPromptLayout)
                    systemPromptSha256 = try box.decode(Servo.Sha256Hex.self, forKey: .systemPromptSha256)
                }

                public func encode(to encoder: any Encoder) throws {
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode(droppedBytes, forKey: .droppedBytes)
                    try box.encodeIfPresent(model, forKey: .model)
                    try box.encodeIfPresent(provider, forKey: .provider)
                    try box.encodeIfPresent(reasoningEffort, forKey: .reasoningEffort)
                    try box.encode(recoveredEvents, forKey: .recoveredEvents)
                    if schemaVersion != 13 { try box.encode(schemaVersion, forKey: .schemaVersion) }
                    try box.encode(servoVersion, forKey: .servoVersion)
                    try box.encode(systemPromptBlob, forKey: .systemPromptBlob)
                    try box.encodeIfPresent(systemPromptLayout, forKey: .systemPromptLayout)
                    try box.encode(systemPromptSha256, forKey: .systemPromptSha256)
                }
            }

            public struct ModelChanged: Codable, Hashable, Sendable {
                /// The encoder implementation serving `provider`. A switch may cross
                /// encoders, and the transcript is servo's own, so it re-encodes.
                public var api: Swift.String
                /// For a backup, how that model failed.
                public var errorKind: Servo.ErrorKind?
                /// For a backup, the model that could not be reached.
                public var from: Servo.ModelRef?
                public var model: Swift.String
                /// The configured endpoint name, not the encoder.
                public var provider: Swift.String
                /// Who or what chose it. Absent means the owner did.
                public var reason: Servo.ModelChangeReason?

                public init(
                    api: Swift.String,
                    errorKind: Servo.ErrorKind? = nil,
                    from: Servo.ModelRef? = nil,
                    model: Swift.String,
                    provider: Swift.String,
                    reason: Servo.ModelChangeReason? = nil
                ) {
                    self.api = api
                    self.errorKind = errorKind
                    self.from = from
                    self.model = model
                    self.provider = provider
                    self.reason = reason
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case api
                    case errorKind = "error_kind"
                    case from
                    case model
                    case provider
                    case reason
                }
            }

            public struct ModelBackupSkipped: Codable, Hashable, Sendable {
                public var model: Swift.String
                public var provider: Swift.String
                /// Why, as the owner is told.
                public var reason: Swift.String

                public init(
                    model: Swift.String,
                    provider: Swift.String,
                    reason: Swift.String
                ) {
                    self.model = model
                    self.provider = provider
                    self.reason = reason
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case model
                    case provider
                    case reason
                }
            }

            public struct SessionReloaded: Codable, Hashable, Sendable {
                /// The encoder serving the session's provider from here on. A reload
                /// keeps the provider and model names, and the config behind them may
                /// have changed. Absent leaves the recorded one in place.
                public var api: Swift.String?
                /// The executor commands run under from here on, on the same terms.
                public var executor: Swift.String?
                /// The enabled plugins after the reload.
                public var plugins: [Servo.PluginRef]
                /// The reload also withdrew the effort override, because the reloaded
                /// model does not declare it. Part of this record rather than a
                /// `reasoning.changed` after it, so a log never holds the reload
                /// without the withdrawal.
                public var reasoningEffortCleared: Swift.Bool
                /// That prompt's blob.
                public var systemPromptBlob: Servo.BlobRef
                /// What the prompt was put together from. Absent where a reader finds it in an
                /// earlier record of the same prompt, and in a log written before it was kept.
                public var systemPromptLayout: Servo.PromptLayout?
                /// The sha256 of the prompt the session goes on with, which is the one it had
                /// where the model can be told what changed instead.
                public var systemPromptSha256: Servo.Sha256Hex

                public init(
                    api: Swift.String? = nil,
                    executor: Swift.String? = nil,
                    plugins: [Servo.PluginRef],
                    reasoningEffortCleared: Swift.Bool = false,
                    systemPromptBlob: Servo.BlobRef,
                    systemPromptLayout: Servo.PromptLayout? = nil,
                    systemPromptSha256: Servo.Sha256Hex
                ) {
                    self.api = api
                    self.executor = executor
                    self.plugins = plugins
                    self.reasoningEffortCleared = reasoningEffortCleared
                    self.systemPromptBlob = systemPromptBlob
                    self.systemPromptLayout = systemPromptLayout
                    self.systemPromptSha256 = systemPromptSha256
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case api
                    case executor
                    case plugins
                    case reasoningEffortCleared = "reasoning_effort_cleared"
                    case systemPromptBlob = "system_prompt_blob"
                    case systemPromptLayout = "system_prompt_layout"
                    case systemPromptSha256 = "system_prompt_sha256"
                }

                public init(from decoder: any Decoder) throws {
                    let box = try decoder.container(keyedBy: CodingKeys.self)
                    api = try box.decodeIfPresent(Swift.String.self, forKey: .api)
                    executor = try box.decodeIfPresent(Swift.String.self, forKey: .executor)
                    plugins = try box.decode([Servo.PluginRef].self, forKey: .plugins)
                    reasoningEffortCleared = try box.decodeIfPresent(Swift.Bool.self, forKey: .reasoningEffortCleared) ?? false
                    systemPromptBlob = try box.decode(Servo.BlobRef.self, forKey: .systemPromptBlob)
                    systemPromptLayout = try box.decodeIfPresent(Servo.PromptLayout.self, forKey: .systemPromptLayout)
                    systemPromptSha256 = try box.decode(Servo.Sha256Hex.self, forKey: .systemPromptSha256)
                }

                public func encode(to encoder: any Encoder) throws {
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encodeIfPresent(api, forKey: .api)
                    try box.encodeIfPresent(executor, forKey: .executor)
                    try box.encode(plugins, forKey: .plugins)
                    if reasoningEffortCleared != false { try box.encode(reasoningEffortCleared, forKey: .reasoningEffortCleared) }
                    try box.encode(systemPromptBlob, forKey: .systemPromptBlob)
                    try box.encodeIfPresent(systemPromptLayout, forKey: .systemPromptLayout)
                    try box.encode(systemPromptSha256, forKey: .systemPromptSha256)
                }
            }

            public struct PromptRenewed: Codable, Hashable, Sendable {
                public var systemPromptBlob: Servo.BlobRef
                public var systemPromptLayout: Servo.PromptLayout
                public var systemPromptSha256: Servo.Sha256Hex

                public init(
                    systemPromptBlob: Servo.BlobRef,
                    systemPromptLayout: Servo.PromptLayout,
                    systemPromptSha256: Servo.Sha256Hex
                ) {
                    self.systemPromptBlob = systemPromptBlob
                    self.systemPromptLayout = systemPromptLayout
                    self.systemPromptSha256 = systemPromptSha256
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case systemPromptBlob = "system_prompt_blob"
                    case systemPromptLayout = "system_prompt_layout"
                    case systemPromptSha256 = "system_prompt_sha256"
                }
            }

            public struct ReasoningChanged: Codable, Hashable, Sendable {
                /// The effort the next request carries, or absent to return to the
                /// model's own default (or no effort control at all).
                public var reasoningEffort: Servo.ReasoningEffort?

                public init(
                    reasoningEffort: Servo.ReasoningEffort? = nil
                ) {
                    self.reasoningEffort = reasoningEffort
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case reasoningEffort = "reasoning_effort"
                }
            }

            public struct SessionRenamed: Codable, Hashable, Sendable {
                /// The name came from the summarizer model, not from a person.
                public var generated: Swift.Bool
                /// The name as it is shown: trimmed, with no control characters, and cut
                /// to the length a title is shown at.
                public var title: Swift.String

                public init(
                    generated: Swift.Bool = false,
                    title: Swift.String
                ) {
                    self.generated = generated
                    self.title = title
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case generated
                    case title
                }

                public init(from decoder: any Decoder) throws {
                    let box = try decoder.container(keyedBy: CodingKeys.self)
                    generated = try box.decodeIfPresent(Swift.Bool.self, forKey: .generated) ?? false
                    title = try box.decode(Swift.String.self, forKey: .title)
                }

                public func encode(to encoder: any Encoder) throws {
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    if generated != false { try box.encode(generated, forKey: .generated) }
                    try box.encode(title, forKey: .title)
                }
            }

            public struct SessionMoved: Codable, Hashable, Sendable {
                /// Where a fork went when it was made. Absent when the owner moved the session.
                public var fork: Servo.ForkWorkspace?
                /// The folder it had, absolute.
                public var from: Swift.String
                /// The folder it has now, absolute.
                public var to: Swift.String

                public init(
                    fork: Servo.ForkWorkspace? = nil,
                    from: Swift.String,
                    to: Swift.String
                ) {
                    self.fork = fork
                    self.from = from
                    self.to = to
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case fork
                    case from
                    case to
                }
            }

            public struct ForkTaken: Codable, Hashable, Sendable {
                /// The files that were changed, by their paths in it.
                public var files: [Swift.String]
                /// The commit that holds the files of the fork as they were.
                public var snapshot: Swift.String
                /// The top of the checkout they went into, absolute.
                public var to: Swift.String

                public init(
                    files: [Swift.String],
                    snapshot: Swift.String,
                    to: Swift.String
                ) {
                    self.files = files
                    self.snapshot = snapshot
                    self.to = to
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case files
                    case snapshot
                    case to
                }
            }

            public struct ForkUntaken: Codable, Hashable, Sendable {
                /// The commit that take had.
                public var snapshot: Swift.String

                public init(
                    snapshot: Swift.String
                ) {
                    self.snapshot = snapshot
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case snapshot
                }
            }

            public struct UserMessage: Codable, Hashable, Sendable {
                public var content: [Servo.ContentPart]
                public var msgId: Servo.MsgId
                /// What the message was queued as, when `message.queued` recorded it. It is no
                /// longer queued from here on, and a record of its own would leave a crash
                /// between the two in which the message is sent twice.
                public var queueId: Servo.QueueId?
                /// Delivered into a turn that was already running, rather than opening
                /// one. Absent for the message that starts a turn, so a log written before
                /// steering existed reads as it always did.
                public var steered: Swift.Bool
                /// What the owner typed, before hooks and expansion added to it. Absent when
                /// that is all the content is, or nobody typed it.
                public var typed: Swift.String?

                public init(
                    content: [Servo.ContentPart],
                    msgId: Servo.MsgId,
                    queueId: Servo.QueueId? = nil,
                    steered: Swift.Bool = false,
                    typed: Swift.String? = nil
                ) {
                    self.content = content
                    self.msgId = msgId
                    self.queueId = queueId
                    self.steered = steered
                    self.typed = typed
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case content
                    case msgId = "msg_id"
                    case queueId = "queue_id"
                    case steered
                    case typed
                }

                public init(from decoder: any Decoder) throws {
                    let box = try decoder.container(keyedBy: CodingKeys.self)
                    content = try box.decode([Servo.ContentPart].self, forKey: .content)
                    msgId = try box.decode(Servo.MsgId.self, forKey: .msgId)
                    queueId = try box.decodeIfPresent(Servo.QueueId.self, forKey: .queueId)
                    steered = try box.decodeIfPresent(Swift.Bool.self, forKey: .steered) ?? false
                    typed = try box.decodeIfPresent(Swift.String.self, forKey: .typed)
                }

                public func encode(to encoder: any Encoder) throws {
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode(content, forKey: .content)
                    try box.encode(msgId, forKey: .msgId)
                    try box.encodeIfPresent(queueId, forKey: .queueId)
                    if steered != false { try box.encode(steered, forKey: .steered) }
                    try box.encodeIfPresent(typed, forKey: .typed)
                }
            }

            public struct OutsideMessage: Codable, Hashable, Sendable {
                /// As the model reads it. The first and the last part are Servo's: they say where
                /// the text came from, and hold a token that it cannot know. Between them are the
                /// files and the text, which `outside_words` reads.
                public var content: [Servo.ContentPart]
                /// What the sender calls the place it came from.
                public var from: Swift.String
                public var msgId: Servo.MsgId
                /// What it was queued as, as in `user.message`.
                public var queueId: Servo.QueueId?
                /// Delivered into a turn that was already running, rather than opening one.
                public var steered: Swift.Bool

                public init(
                    content: [Servo.ContentPart],
                    from: Swift.String,
                    msgId: Servo.MsgId,
                    queueId: Servo.QueueId? = nil,
                    steered: Swift.Bool = false
                ) {
                    self.content = content
                    self.from = from
                    self.msgId = msgId
                    self.queueId = queueId
                    self.steered = steered
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case content
                    case from
                    case msgId = "msg_id"
                    case queueId = "queue_id"
                    case steered
                }

                public init(from decoder: any Decoder) throws {
                    let box = try decoder.container(keyedBy: CodingKeys.self)
                    content = try box.decode([Servo.ContentPart].self, forKey: .content)
                    from = try box.decode(Swift.String.self, forKey: .from)
                    msgId = try box.decode(Servo.MsgId.self, forKey: .msgId)
                    queueId = try box.decodeIfPresent(Servo.QueueId.self, forKey: .queueId)
                    steered = try box.decodeIfPresent(Swift.Bool.self, forKey: .steered) ?? false
                }

                public func encode(to encoder: any Encoder) throws {
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode(content, forKey: .content)
                    try box.encode(from, forKey: .from)
                    try box.encode(msgId, forKey: .msgId)
                    try box.encodeIfPresent(queueId, forKey: .queueId)
                    if steered != false { try box.encode(steered, forKey: .steered) }
                }
            }

            public struct MessageQueued: Codable, Hashable, Sendable {
                /// The files that came with it.
                public var attachments: [Servo.ContentPart]
                /// Lines of files that the person selected, redacted.
                public var excerpts: [Servo.Excerpt]
                /// Where in `text` the person typed the name of a file or a skill, in bytes. What
                /// they name is read when the turn that carries the message starts, so only
                /// `user.message` holds it.
                public var expand: [Servo.Range_of_uint]
                /// Where the text came from, when it is not the sender's own. The model then reads
                /// it as an `outside.message`.
                public var from: Swift.String?
                /// It went ahead of the turns that waited, rather than behind them.
                public var front: Swift.Bool
                public var queueId: Servo.QueueId
                /// The turn that was to read it, when its sender chose the `queue_id`. A sender that
                /// heard no answer asks again with the same one, also after the session was closed.
                public var reader: Servo.TurnId?
                /// It was left for the turn that was running, which reads it at its next round,
                /// rather than for a turn of its own.
                public var steering: Swift.Bool
                /// As it was typed, redacted.
                public var text: Swift.String
                /// The line as the person typed it, when `text` is not that.
                public var typed: Swift.String?

                public init(
                    attachments: [Servo.ContentPart] = [],
                    excerpts: [Servo.Excerpt] = [],
                    expand: [Servo.Range_of_uint] = [],
                    from: Swift.String? = nil,
                    front: Swift.Bool = false,
                    queueId: Servo.QueueId,
                    reader: Servo.TurnId? = nil,
                    steering: Swift.Bool = false,
                    text: Swift.String,
                    typed: Swift.String? = nil
                ) {
                    self.attachments = attachments
                    self.excerpts = excerpts
                    self.expand = expand
                    self.from = from
                    self.front = front
                    self.queueId = queueId
                    self.reader = reader
                    self.steering = steering
                    self.text = text
                    self.typed = typed
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case attachments
                    case excerpts
                    case expand
                    case from
                    case front
                    case queueId = "queue_id"
                    case reader
                    case steering
                    case text
                    case typed
                }

                public init(from decoder: any Decoder) throws {
                    let box = try decoder.container(keyedBy: CodingKeys.self)
                    attachments = try box.decodeIfPresent([Servo.ContentPart].self, forKey: .attachments) ?? []
                    excerpts = try box.decodeIfPresent([Servo.Excerpt].self, forKey: .excerpts) ?? []
                    expand = try box.decodeIfPresent([Servo.Range_of_uint].self, forKey: .expand) ?? []
                    from = try box.decodeIfPresent(Swift.String.self, forKey: .from)
                    front = try box.decodeIfPresent(Swift.Bool.self, forKey: .front) ?? false
                    queueId = try box.decode(Servo.QueueId.self, forKey: .queueId)
                    reader = try box.decodeIfPresent(Servo.TurnId.self, forKey: .reader)
                    steering = try box.decodeIfPresent(Swift.Bool.self, forKey: .steering) ?? false
                    text = try box.decode(Swift.String.self, forKey: .text)
                    typed = try box.decodeIfPresent(Swift.String.self, forKey: .typed)
                }

                public func encode(to encoder: any Encoder) throws {
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    if attachments != [] { try box.encode(attachments, forKey: .attachments) }
                    if excerpts != [] { try box.encode(excerpts, forKey: .excerpts) }
                    if expand != [] { try box.encode(expand, forKey: .expand) }
                    try box.encodeIfPresent(from, forKey: .from)
                    if front != false { try box.encode(front, forKey: .front) }
                    try box.encode(queueId, forKey: .queueId)
                    try box.encodeIfPresent(reader, forKey: .reader)
                    if steering != false { try box.encode(steering, forKey: .steering) }
                    try box.encode(text, forKey: .text)
                    try box.encodeIfPresent(typed, forKey: .typed)
                }
            }

            public struct MessageWithdrawn: Codable, Hashable, Sendable {
                public var queueId: Servo.QueueId
                public var why: Servo.Withdrawal

                public init(
                    queueId: Servo.QueueId,
                    why: Servo.Withdrawal
                ) {
                    self.queueId = queueId
                    self.why = why
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case queueId = "queue_id"
                    case why
                }
            }

            public struct SteerRefused: Codable, Hashable, Sendable {
                public var turnId: Servo.TurnId

                public init(
                    turnId: Servo.TurnId
                ) {
                    self.turnId = turnId
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case turnId = "turn_id"
                }
            }

            public struct DeveloperMessage: Codable, Hashable, Sendable {
                public var content: Swift.String
                public var msgId: Servo.MsgId
                /// What it says is no longer as the system prompt has it.
                public var promptChanges: [Servo.PromptPart]
                /// Whether only the model needs it, because the owner sees what it says in another
                /// way. A surface shows no line for it.
                public var quiet: Swift.Bool
                /// Whether it reached a turn that was already running, rather than
                /// opening one.
                public var steered: Swift.Bool
                public var trigger: Servo.WakeTrigger?

                public init(
                    content: Swift.String,
                    msgId: Servo.MsgId,
                    promptChanges: [Servo.PromptPart] = [],
                    quiet: Swift.Bool = false,
                    steered: Swift.Bool = false,
                    trigger: Servo.WakeTrigger? = nil
                ) {
                    self.content = content
                    self.msgId = msgId
                    self.promptChanges = promptChanges
                    self.quiet = quiet
                    self.steered = steered
                    self.trigger = trigger
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case content
                    case msgId = "msg_id"
                    case promptChanges = "prompt_changes"
                    case quiet
                    case steered
                    case trigger
                }

                public init(from decoder: any Decoder) throws {
                    let box = try decoder.container(keyedBy: CodingKeys.self)
                    content = try box.decode(Swift.String.self, forKey: .content)
                    msgId = try box.decode(Servo.MsgId.self, forKey: .msgId)
                    promptChanges = try box.decodeIfPresent([Servo.PromptPart].self, forKey: .promptChanges) ?? []
                    quiet = try box.decodeIfPresent(Swift.Bool.self, forKey: .quiet) ?? false
                    steered = try box.decodeIfPresent(Swift.Bool.self, forKey: .steered) ?? false
                    trigger = try box.decodeIfPresent(Servo.WakeTrigger.self, forKey: .trigger)
                }

                public func encode(to encoder: any Encoder) throws {
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode(content, forKey: .content)
                    try box.encode(msgId, forKey: .msgId)
                    if promptChanges != [] { try box.encode(promptChanges, forKey: .promptChanges) }
                    if quiet != false { try box.encode(quiet, forKey: .quiet) }
                    if steered != false { try box.encode(steered, forKey: .steered) }
                    try box.encodeIfPresent(trigger, forKey: .trigger)
                }
            }

            public struct AgentReport: Codable, Hashable, Sendable {
                public var agents: [Servo.ReportedAgent]
                public var content: Swift.String
                public var msgId: Servo.MsgId

                public init(
                    agents: [Servo.ReportedAgent],
                    content: Swift.String,
                    msgId: Servo.MsgId
                ) {
                    self.agents = agents
                    self.content = content
                    self.msgId = msgId
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case agents
                    case content
                    case msgId = "msg_id"
                }
            }

            public struct HookContext: Codable, Hashable, Sendable {
                /// The text between two lines with a token, which
                /// `hook_words` reads.
                public var content: Swift.String
                /// The point the hook ran at.
                public var event: Servo.HookPoint
                /// `<type>#<index>`, as `hook.completed` names it.
                public var handler: Swift.String
                public var msgId: Servo.MsgId
                /// What a person knows the hook by, such as the name of its script.
                public var name: Swift.String
                /// Whether only the model needs it, because the owner sees what it is about in
                /// another way. A surface shows no line for it.
                public var quiet: Swift.Bool

                public init(
                    content: Swift.String,
                    event: Servo.HookPoint,
                    handler: Swift.String,
                    msgId: Servo.MsgId,
                    name: Swift.String,
                    quiet: Swift.Bool = false
                ) {
                    self.content = content
                    self.event = event
                    self.handler = handler
                    self.msgId = msgId
                    self.name = name
                    self.quiet = quiet
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case content
                    case event
                    case handler
                    case msgId = "msg_id"
                    case name
                    case quiet
                }

                public init(from decoder: any Decoder) throws {
                    let box = try decoder.container(keyedBy: CodingKeys.self)
                    content = try box.decode(Swift.String.self, forKey: .content)
                    event = try box.decode(Servo.HookPoint.self, forKey: .event)
                    handler = try box.decode(Swift.String.self, forKey: .handler)
                    msgId = try box.decode(Servo.MsgId.self, forKey: .msgId)
                    name = try box.decode(Swift.String.self, forKey: .name)
                    quiet = try box.decodeIfPresent(Swift.Bool.self, forKey: .quiet) ?? false
                }

                public func encode(to encoder: any Encoder) throws {
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode(content, forKey: .content)
                    try box.encode(event, forKey: .event)
                    try box.encode(handler, forKey: .handler)
                    try box.encode(msgId, forKey: .msgId)
                    try box.encode(name, forKey: .name)
                    if quiet != false { try box.encode(quiet, forKey: .quiet) }
                }
            }

            public struct AgentDirected: Codable, Hashable, Sendable {
                public var id: Swift.String
                public var label: Swift.String
                /// Whether it was started, rather than told something.
                public var started: Swift.Bool
                /// What the agent was told, redacted.
                public var text: Swift.String

                public init(
                    id: Swift.String,
                    label: Swift.String,
                    started: Swift.Bool,
                    text: Swift.String
                ) {
                    self.id = id
                    self.label = label
                    self.started = started
                    self.text = text
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case id
                    case label
                    case started
                    case text
                }
            }

            public struct AgentDirections: Codable, Hashable, Sendable {
                /// One part for each record in `directed`, in that order.
                public var content: [Servo.ContentPart]
                /// The `seq` of each `agent.directed` it tells of.
                public var directed: [Swift.UInt64]
                public var msgId: Servo.MsgId

                public init(
                    content: [Servo.ContentPart],
                    directed: [Swift.UInt64],
                    msgId: Servo.MsgId
                ) {
                    self.content = content
                    self.directed = directed
                    self.msgId = msgId
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case content
                    case directed
                    case msgId = "msg_id"
                }
            }

            public struct TurnStarted: Codable, Hashable, Sendable {
                public var turnId: Servo.TurnId

                public init(
                    turnId: Servo.TurnId
                ) {
                    self.turnId = turnId
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case turnId = "turn_id"
                }
            }

            public struct ModelRequest: Codable, Hashable, Sendable {
                public var api: Swift.String
                public var attempt: Swift.Int
                public var bodyLen: Swift.UInt64
                public var bodySha256: Servo.Sha256Hex
                /// The conversation whose prompt cache the request was sent under: this
                /// session's, or that of the session it was forked from or started by.
                /// Recorded for an API that takes such a key.
                public var cacheKey: Swift.String?
                /// Whether the encoder marked the request for the provider's prompt
                /// cache. Only the fact is recorded: the markers themselves are part of
                /// the wire bytes and never of the transcript. Absent means no markers.
                public var cacheMarkers: Swift.Bool
                /// How long the provider keeps the cache entries `cache_markers` asked
                /// for. Absent means its default.
                public var cacheTtl: Servo.CacheTtl?
                /// How many context edits were in force when the view was built.
                public var contextEdits: Swift.UInt64
                /// The context policy that shaped the request's message view.
                public var contextPolicy: Swift.String?
                /// The wire dialect the encoder wrote the request in, kept so a replay
                /// builds the same bytes without asking config or the catalog again.
                /// Absent means the default, which is how every earlier log reads.
                public var dialect: Servo.Dialect?
                public var encoderVersion: Swift.Int
                /// The output limit sent when `params` sets none, for an API that
                /// requires one.
                public var maxOutputTokens: Swift.UInt64?
                /// How many identified messages the transcript held when the request was
                /// built.
                public var messageCount: Swift.UInt64
                /// The transcript message ids this request cites, as schema v1-v3
                /// recorded them. Schema v4 records `message_count` and
                /// `message_ids_hash` instead; old logs remain readable.
                public var messageIds: [Servo.MsgId]
                /// A rolling hash of the identified message ids in transcript order.
                public var messageIdsHash: Swift.UInt64
                /// What differs between the messages sent and the ones the log gives, as
                /// `{"changes":[{"at":N,"removed":N,"messages":[...]}]}`. Each change
                /// puts its messages where the log's view has `removed` messages from
                /// index `at` on.
                ///
                /// The transcript the count and hash cite is what was sent unless a
                /// hook, redaction, or a context policy that cannot be replayed changed
                /// it. Absent means the transcript and `context_policy` fully determine
                /// the message list. Older logs cite the JSON array of every message
                /// sent instead.
                public var messagesBlob: Servo.BlobRef?
                public var model: Swift.String
                public var params: [Swift.String: JSONValue]
                public var provider: Swift.String
                /// The effort the request asked for, when one was in force.
                public var reasoningEffort: Servo.ReasoningEffort?
                public var reqId: Servo.ReqId
                public var systemPromptSha256: Servo.Sha256Hex
                /// A digest of the conversation as sent: the system prompt, the tools,
                /// every message, and which reasoning went back. A later request sends
                /// this reply's reasoning only where it matches. Recorded for an API that
                /// rejects reasoning when anything before it changed.
                public var thinkingDigest: Servo.Sha256Hex?
                /// The tool list a hook left in the request, as the JSON array of the
                /// `ToolDefinition` list, when the hook changed it. Absent means the
                /// built-in `bash` schema.
                public var toolsBlob: Servo.BlobRef?
                public var turnId: Servo.TurnId

                public init(
                    api: Swift.String,
                    attempt: Swift.Int,
                    bodyLen: Swift.UInt64,
                    bodySha256: Servo.Sha256Hex,
                    cacheKey: Swift.String? = nil,
                    cacheMarkers: Swift.Bool = false,
                    cacheTtl: Servo.CacheTtl? = nil,
                    contextEdits: Swift.UInt64 = 0,
                    contextPolicy: Swift.String? = nil,
                    dialect: Servo.Dialect? = nil,
                    encoderVersion: Swift.Int,
                    maxOutputTokens: Swift.UInt64? = nil,
                    messageCount: Swift.UInt64 = 0,
                    messageIds: [Servo.MsgId] = [],
                    messageIdsHash: Swift.UInt64 = 14695981039346656037,
                    messagesBlob: Servo.BlobRef? = nil,
                    model: Swift.String,
                    params: [Swift.String: JSONValue],
                    provider: Swift.String,
                    reasoningEffort: Servo.ReasoningEffort? = nil,
                    reqId: Servo.ReqId,
                    systemPromptSha256: Servo.Sha256Hex,
                    thinkingDigest: Servo.Sha256Hex? = nil,
                    toolsBlob: Servo.BlobRef? = nil,
                    turnId: Servo.TurnId
                ) {
                    self.api = api
                    self.attempt = attempt
                    self.bodyLen = bodyLen
                    self.bodySha256 = bodySha256
                    self.cacheKey = cacheKey
                    self.cacheMarkers = cacheMarkers
                    self.cacheTtl = cacheTtl
                    self.contextEdits = contextEdits
                    self.contextPolicy = contextPolicy
                    self.dialect = dialect
                    self.encoderVersion = encoderVersion
                    self.maxOutputTokens = maxOutputTokens
                    self.messageCount = messageCount
                    self.messageIds = messageIds
                    self.messageIdsHash = messageIdsHash
                    self.messagesBlob = messagesBlob
                    self.model = model
                    self.params = params
                    self.provider = provider
                    self.reasoningEffort = reasoningEffort
                    self.reqId = reqId
                    self.systemPromptSha256 = systemPromptSha256
                    self.thinkingDigest = thinkingDigest
                    self.toolsBlob = toolsBlob
                    self.turnId = turnId
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case api
                    case attempt
                    case bodyLen = "body_len"
                    case bodySha256 = "body_sha256"
                    case cacheKey = "cache_key"
                    case cacheMarkers = "cache_markers"
                    case cacheTtl = "cache_ttl"
                    case contextEdits = "context_edits"
                    case contextPolicy = "context_policy"
                    case dialect
                    case encoderVersion = "encoder_version"
                    case maxOutputTokens = "max_output_tokens"
                    case messageCount = "message_count"
                    case messageIds = "message_ids"
                    case messageIdsHash = "message_ids_hash"
                    case messagesBlob = "messages_blob"
                    case model
                    case params
                    case provider
                    case reasoningEffort = "reasoning_effort"
                    case reqId = "req_id"
                    case systemPromptSha256 = "system_prompt_sha256"
                    case thinkingDigest = "thinking_digest"
                    case toolsBlob = "tools_blob"
                    case turnId = "turn_id"
                }

                public init(from decoder: any Decoder) throws {
                    let box = try decoder.container(keyedBy: CodingKeys.self)
                    api = try box.decode(Swift.String.self, forKey: .api)
                    attempt = try box.decode(Swift.Int.self, forKey: .attempt)
                    bodyLen = try box.decode(Swift.UInt64.self, forKey: .bodyLen)
                    bodySha256 = try box.decode(Servo.Sha256Hex.self, forKey: .bodySha256)
                    cacheKey = try box.decodeIfPresent(Swift.String.self, forKey: .cacheKey)
                    cacheMarkers = try box.decodeIfPresent(Swift.Bool.self, forKey: .cacheMarkers) ?? false
                    cacheTtl = try box.decodeIfPresent(Servo.CacheTtl.self, forKey: .cacheTtl)
                    contextEdits = try box.decodeIfPresent(Swift.UInt64.self, forKey: .contextEdits) ?? 0
                    contextPolicy = try box.decodeIfPresent(Swift.String.self, forKey: .contextPolicy)
                    dialect = try box.decodeIfPresent(Servo.Dialect.self, forKey: .dialect)
                    encoderVersion = try box.decode(Swift.Int.self, forKey: .encoderVersion)
                    maxOutputTokens = try box.decodeIfPresent(Swift.UInt64.self, forKey: .maxOutputTokens)
                    messageCount = try box.decodeIfPresent(Swift.UInt64.self, forKey: .messageCount) ?? 0
                    messageIds = try box.decodeIfPresent([Servo.MsgId].self, forKey: .messageIds) ?? []
                    messageIdsHash = try box.decodeIfPresent(Swift.UInt64.self, forKey: .messageIdsHash) ?? 14695981039346656037
                    messagesBlob = try box.decodeIfPresent(Servo.BlobRef.self, forKey: .messagesBlob)
                    model = try box.decode(Swift.String.self, forKey: .model)
                    params = try box.decode([Swift.String: JSONValue].self, forKey: .params)
                    provider = try box.decode(Swift.String.self, forKey: .provider)
                    reasoningEffort = try box.decodeIfPresent(Servo.ReasoningEffort.self, forKey: .reasoningEffort)
                    reqId = try box.decode(Servo.ReqId.self, forKey: .reqId)
                    systemPromptSha256 = try box.decode(Servo.Sha256Hex.self, forKey: .systemPromptSha256)
                    thinkingDigest = try box.decodeIfPresent(Servo.Sha256Hex.self, forKey: .thinkingDigest)
                    toolsBlob = try box.decodeIfPresent(Servo.BlobRef.self, forKey: .toolsBlob)
                    turnId = try box.decode(Servo.TurnId.self, forKey: .turnId)
                }

                public func encode(to encoder: any Encoder) throws {
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode(api, forKey: .api)
                    try box.encode(attempt, forKey: .attempt)
                    try box.encode(bodyLen, forKey: .bodyLen)
                    try box.encode(bodySha256, forKey: .bodySha256)
                    try box.encodeIfPresent(cacheKey, forKey: .cacheKey)
                    if cacheMarkers != false { try box.encode(cacheMarkers, forKey: .cacheMarkers) }
                    try box.encodeIfPresent(cacheTtl, forKey: .cacheTtl)
                    if contextEdits != 0 { try box.encode(contextEdits, forKey: .contextEdits) }
                    try box.encodeIfPresent(contextPolicy, forKey: .contextPolicy)
                    try box.encodeIfPresent(dialect, forKey: .dialect)
                    try box.encode(encoderVersion, forKey: .encoderVersion)
                    try box.encodeIfPresent(maxOutputTokens, forKey: .maxOutputTokens)
                    if messageCount != 0 { try box.encode(messageCount, forKey: .messageCount) }
                    if messageIds != [] { try box.encode(messageIds, forKey: .messageIds) }
                    if messageIdsHash != 14695981039346656037 { try box.encode(messageIdsHash, forKey: .messageIdsHash) }
                    try box.encodeIfPresent(messagesBlob, forKey: .messagesBlob)
                    try box.encode(model, forKey: .model)
                    try box.encode(params, forKey: .params)
                    try box.encode(provider, forKey: .provider)
                    try box.encodeIfPresent(reasoningEffort, forKey: .reasoningEffort)
                    try box.encode(reqId, forKey: .reqId)
                    try box.encode(systemPromptSha256, forKey: .systemPromptSha256)
                    try box.encodeIfPresent(thinkingDigest, forKey: .thinkingDigest)
                    try box.encodeIfPresent(toolsBlob, forKey: .toolsBlob)
                    try box.encode(turnId, forKey: .turnId)
                }
            }

            public struct ThinkingDropped: Codable, Hashable, Sendable {
                public var reqId: Servo.ReqId
                public var through: Servo.MsgId

                public init(
                    reqId: Servo.ReqId,
                    through: Servo.MsgId
                ) {
                    self.reqId = reqId
                    self.through = through
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case reqId = "req_id"
                    case through
                }
            }

            public struct ModelRetry: Codable, Hashable, Sendable {
                /// The attempt that failed, counting from 1.
                public var attempt: Swift.Int
                public var errorKind: Servo.ErrorKind
                /// How many attempts the request gets, counting the first. Absent on a log
                /// written before it was recorded.
                public var maxAttempts: Swift.Int?
                /// Why the attempt failed, in the words `model.error` would use. Absent on a
                /// log written before it was recorded.
                public var message: Swift.String?
                public var reqId: Servo.ReqId
                public var retryInMs: Swift.UInt64
                public var status: Swift.Int?

                public init(
                    attempt: Swift.Int,
                    errorKind: Servo.ErrorKind,
                    maxAttempts: Swift.Int? = nil,
                    message: Swift.String? = nil,
                    reqId: Servo.ReqId,
                    retryInMs: Swift.UInt64,
                    status: Swift.Int? = nil
                ) {
                    self.attempt = attempt
                    self.errorKind = errorKind
                    self.maxAttempts = maxAttempts
                    self.message = message
                    self.reqId = reqId
                    self.retryInMs = retryInMs
                    self.status = status
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case attempt
                    case errorKind = "error_kind"
                    case maxAttempts = "max_attempts"
                    case message
                    case reqId = "req_id"
                    case retryInMs = "retry_in_ms"
                    case status
                }
            }

            public struct ModelResponse: Codable, Hashable, Sendable {
                /// The reply's ordered blocks, with any provider metadata each carries.
                public var blocks: [Servo.AssistantBlock]
                public var finishReason: Servo.FinishReason
                public var interrupted: Swift.Bool
                public var latencyMs: Swift.UInt64
                public var msgId: Servo.MsgId
                /// The structured entries of this reply's reasoning, verbatim, for an
                /// endpoint that sends them. The next request echoes them back unchanged
                /// where its dialect asks for that, so they are recorded rather than
                /// rebuilt from the reasoning blocks.
                public var reasoningDetails: [JSONValue]?
                /// The field the reasoning arrived in, when not `reasoning_content`, so a
                /// resumed session echoes it the way the live one did.
                public var reasoningField: Servo.ReasoningField?
                /// The blob holding Servo's decoded reply shape, written by schema
                /// v1-v3. Schema v4 records only `reply_sha256`: the inline blocks,
                /// finish reason, and usage already hold the reply, so storing it twice
                /// spent a file and an fsync per round. The alias keeps old `raw_blob`
                /// logs readable.
                public var replyBlob: Servo.BlobRef?
                /// The sha256 of the canonical parsed reply (`ParsedReply` JSON bytes),
                /// recorded without storing those bytes a second time.
                public var replySha256: Servo.Sha256Hex?
                public var reqId: Servo.ReqId
                /// Who the endpoint says served this reply. Event-only: it is a fact
                /// about the wire reply, not part of what the transcript replays.
                public var served: Servo.ServedBy?
                /// How long the model spent reasoning, in milliseconds: the window
                /// between its first thought and the first thing it said after thinking.
                /// `None` when the reply carried no reasoning at all, or when it was read
                /// back from a log that predates the measurement.
                ///
                /// One field records one window. A turn that thinks, answers and thinks
                /// again spends more windows than this, and the ones after the first are
                /// only ever seen live: a resumed surface draws the first, which is the
                /// answer to how long this reply's reasoning took.
                public var thoughtMs: Swift.UInt64?
                public var usage: Servo.Usage

                public init(
                    blocks: [Servo.AssistantBlock],
                    finishReason: Servo.FinishReason,
                    interrupted: Swift.Bool,
                    latencyMs: Swift.UInt64,
                    msgId: Servo.MsgId,
                    reasoningDetails: [JSONValue]? = nil,
                    reasoningField: Servo.ReasoningField? = nil,
                    replyBlob: Servo.BlobRef? = nil,
                    replySha256: Servo.Sha256Hex? = nil,
                    reqId: Servo.ReqId,
                    served: Servo.ServedBy? = nil,
                    thoughtMs: Swift.UInt64? = nil,
                    usage: Servo.Usage
                ) {
                    self.blocks = blocks
                    self.finishReason = finishReason
                    self.interrupted = interrupted
                    self.latencyMs = latencyMs
                    self.msgId = msgId
                    self.reasoningDetails = reasoningDetails
                    self.reasoningField = reasoningField
                    self.replyBlob = replyBlob
                    self.replySha256 = replySha256
                    self.reqId = reqId
                    self.served = served
                    self.thoughtMs = thoughtMs
                    self.usage = usage
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case blocks
                    case finishReason = "finish_reason"
                    case interrupted
                    case latencyMs = "latency_ms"
                    case msgId = "msg_id"
                    case reasoningDetails = "reasoning_details"
                    case reasoningField = "reasoning_field"
                    case replyBlob = "reply_blob"
                    case replySha256 = "reply_sha256"
                    case reqId = "req_id"
                    case served
                    case thoughtMs = "thought_ms"
                    case usage
                }
            }

            public struct ModelSideRequest: Codable, Hashable, Sendable {
                /// How long the provider was asked to keep what the request wrote to its cache.
                public var cacheTtl: Servo.CacheTtl?
                public var finishReason: Servo.FinishReason
                public var latencyMs: Swift.UInt64
                public var model: Swift.String
                public var provider: Swift.String
                /// What it was for, such as `compaction`.
                public var purpose: Swift.String
                public var reqId: Servo.ReqId
                public var usage: Servo.Usage

                public init(
                    cacheTtl: Servo.CacheTtl? = nil,
                    finishReason: Servo.FinishReason,
                    latencyMs: Swift.UInt64,
                    model: Swift.String,
                    provider: Swift.String,
                    purpose: Swift.String,
                    reqId: Servo.ReqId,
                    usage: Servo.Usage
                ) {
                    self.cacheTtl = cacheTtl
                    self.finishReason = finishReason
                    self.latencyMs = latencyMs
                    self.model = model
                    self.provider = provider
                    self.purpose = purpose
                    self.reqId = reqId
                    self.usage = usage
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case cacheTtl = "cache_ttl"
                    case finishReason = "finish_reason"
                    case latencyMs = "latency_ms"
                    case model
                    case provider
                    case purpose
                    case reqId = "req_id"
                    case usage
                }
            }

            public struct ModelUnfinished: Codable, Hashable, Sendable {
                public var cacheTtl: Servo.CacheTtl?
                public var model: Swift.String
                public var provider: Swift.String
                /// As in `model.side_request`. Absent for a request of the conversation.
                public var purpose: Swift.String?
                /// That of the `model.request`, or a new one for a request beside the
                /// conversation.
                public var reqId: Servo.ReqId
                /// An estimate, except for what the provider had already said.
                public var usage: Servo.Usage

                public init(
                    cacheTtl: Servo.CacheTtl? = nil,
                    model: Swift.String,
                    provider: Swift.String,
                    purpose: Swift.String? = nil,
                    reqId: Servo.ReqId,
                    usage: Servo.Usage
                ) {
                    self.cacheTtl = cacheTtl
                    self.model = model
                    self.provider = provider
                    self.purpose = purpose
                    self.reqId = reqId
                    self.usage = usage
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case cacheTtl = "cache_ttl"
                    case model
                    case provider
                    case purpose
                    case reqId = "req_id"
                    case usage
                }
            }

            public struct ModelError: Codable, Hashable, Sendable {
                public var errorKind: Servo.ErrorKind
                public var message: Swift.String
                public var reqId: Servo.ReqId
                public var status: Swift.Int?

                public init(
                    errorKind: Servo.ErrorKind,
                    message: Swift.String,
                    reqId: Servo.ReqId,
                    status: Swift.Int? = nil
                ) {
                    self.errorKind = errorKind
                    self.message = message
                    self.reqId = reqId
                    self.status = status
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case errorKind = "error_kind"
                    case message
                    case reqId = "req_id"
                    case status
                }
            }

            public struct ToolStarted: Codable, Hashable, Sendable {
                /// Why it was let run. Absent when a plugin answered the question about it, and in
                /// a log that was written before this was recorded.
                public var allowed: Servo.Allowance?
                public var callId: Servo.CallId
                public var command: Swift.String
                /// The model's one-line, human-readable label for the command. It is what
                /// a person reads instead of the command text.
                public var description: Swift.String
                public var shell: Swift.String?
                public var timeoutS: Swift.UInt64

                public init(
                    allowed: Servo.Allowance? = nil,
                    callId: Servo.CallId,
                    command: Swift.String,
                    description: Swift.String,
                    shell: Swift.String? = nil,
                    timeoutS: Swift.UInt64
                ) {
                    self.allowed = allowed
                    self.callId = callId
                    self.command = command
                    self.description = description
                    self.shell = shell
                    self.timeoutS = timeoutS
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case allowed
                    case callId = "call_id"
                    case command
                    case description
                    case shell
                    case timeoutS = "timeout_s"
                }
            }

            /// How a command ended, shared by `tool.finished` and `shell.finished`.
            public struct ToolFinished: Codable, Hashable, Sendable {
                /// What hooks recorded about the result, after redaction.
                public var annotations: [Servo.OutputAnnotation]
                public var binary: Swift.Bool
                public var callId: Servo.CallId
                public var cwd: Swift.String?
                public var durationMs: Swift.UInt64
                public var exitCode: Swift.Int?
                public var interrupted: Swift.Bool
                /// The background job the command goes on as, when it reached the default time
                /// limit. It has not ended, so it has neither an exit code nor a signal.
                public var job: Swift.String?
                public var outputBytes: Swift.UInt64
                public var outputInline: Swift.String
                public var outputLines: Swift.UInt64
                public var outputPath: Swift.String?
                /// Its name.
                public var shell: Swift.String?
                /// The folder its next command starts in.
                public var shellCwd: Swift.String?
                /// The shell that was dropped to make room for this one.
                public var shellReplaced: Swift.String?
                /// The named shell the call ran in started clean, because the session
                /// held nothing under that name.
                public var shellReset: Swift.Bool
                /// Why the command's folder and variables were not kept, when they were not.
                public var shellUnsaved: Swift.String?
                /// POSIX signal number when the command was killed.
                public var signal: Swift.Int?
                public var timedOut: Swift.Bool

                public init(
                    annotations: [Servo.OutputAnnotation] = [],
                    binary: Swift.Bool,
                    callId: Servo.CallId,
                    cwd: Swift.String? = nil,
                    durationMs: Swift.UInt64,
                    exitCode: Swift.Int? = nil,
                    interrupted: Swift.Bool,
                    job: Swift.String? = nil,
                    outputBytes: Swift.UInt64,
                    outputInline: Swift.String,
                    outputLines: Swift.UInt64,
                    outputPath: Swift.String? = nil,
                    shell: Swift.String? = nil,
                    shellCwd: Swift.String? = nil,
                    shellReplaced: Swift.String? = nil,
                    shellReset: Swift.Bool,
                    shellUnsaved: Swift.String? = nil,
                    signal: Swift.Int? = nil,
                    timedOut: Swift.Bool
                ) {
                    self.annotations = annotations
                    self.binary = binary
                    self.callId = callId
                    self.cwd = cwd
                    self.durationMs = durationMs
                    self.exitCode = exitCode
                    self.interrupted = interrupted
                    self.job = job
                    self.outputBytes = outputBytes
                    self.outputInline = outputInline
                    self.outputLines = outputLines
                    self.outputPath = outputPath
                    self.shell = shell
                    self.shellCwd = shellCwd
                    self.shellReplaced = shellReplaced
                    self.shellReset = shellReset
                    self.shellUnsaved = shellUnsaved
                    self.signal = signal
                    self.timedOut = timedOut
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case annotations
                    case binary
                    case callId = "call_id"
                    case cwd
                    case durationMs = "duration_ms"
                    case exitCode = "exit_code"
                    case interrupted
                    case job
                    case outputBytes = "output_bytes"
                    case outputInline = "output_inline"
                    case outputLines = "output_lines"
                    case outputPath = "output_path"
                    case shell
                    case shellCwd = "shell_cwd"
                    case shellReplaced = "shell_replaced"
                    case shellReset = "shell_reset"
                    case shellUnsaved = "shell_unsaved"
                    case signal
                    case timedOut = "timed_out"
                }

                public init(from decoder: any Decoder) throws {
                    let box = try decoder.container(keyedBy: CodingKeys.self)
                    annotations = try box.decodeIfPresent([Servo.OutputAnnotation].self, forKey: .annotations) ?? []
                    binary = try box.decode(Swift.Bool.self, forKey: .binary)
                    callId = try box.decode(Servo.CallId.self, forKey: .callId)
                    cwd = try box.decodeIfPresent(Swift.String.self, forKey: .cwd)
                    durationMs = try box.decode(Swift.UInt64.self, forKey: .durationMs)
                    exitCode = try box.decodeIfPresent(Swift.Int.self, forKey: .exitCode)
                    interrupted = try box.decode(Swift.Bool.self, forKey: .interrupted)
                    job = try box.decodeIfPresent(Swift.String.self, forKey: .job)
                    outputBytes = try box.decode(Swift.UInt64.self, forKey: .outputBytes)
                    outputInline = try box.decode(Swift.String.self, forKey: .outputInline)
                    outputLines = try box.decode(Swift.UInt64.self, forKey: .outputLines)
                    outputPath = try box.decodeIfPresent(Swift.String.self, forKey: .outputPath)
                    shell = try box.decodeIfPresent(Swift.String.self, forKey: .shell)
                    shellCwd = try box.decodeIfPresent(Swift.String.self, forKey: .shellCwd)
                    shellReplaced = try box.decodeIfPresent(Swift.String.self, forKey: .shellReplaced)
                    shellReset = try box.decode(Swift.Bool.self, forKey: .shellReset)
                    shellUnsaved = try box.decodeIfPresent(Swift.String.self, forKey: .shellUnsaved)
                    signal = try box.decodeIfPresent(Swift.Int.self, forKey: .signal)
                    timedOut = try box.decode(Swift.Bool.self, forKey: .timedOut)
                }

                public func encode(to encoder: any Encoder) throws {
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    if annotations != [] { try box.encode(annotations, forKey: .annotations) }
                    try box.encode(binary, forKey: .binary)
                    try box.encode(callId, forKey: .callId)
                    try box.encodeIfPresent(cwd, forKey: .cwd)
                    try box.encode(durationMs, forKey: .durationMs)
                    try box.encodeIfPresent(exitCode, forKey: .exitCode)
                    try box.encode(interrupted, forKey: .interrupted)
                    try box.encodeIfPresent(job, forKey: .job)
                    try box.encode(outputBytes, forKey: .outputBytes)
                    try box.encode(outputInline, forKey: .outputInline)
                    try box.encode(outputLines, forKey: .outputLines)
                    try box.encodeIfPresent(outputPath, forKey: .outputPath)
                    try box.encodeIfPresent(shell, forKey: .shell)
                    try box.encodeIfPresent(shellCwd, forKey: .shellCwd)
                    try box.encodeIfPresent(shellReplaced, forKey: .shellReplaced)
                    try box.encode(shellReset, forKey: .shellReset)
                    try box.encodeIfPresent(shellUnsaved, forKey: .shellUnsaved)
                    try box.encodeIfPresent(signal, forKey: .signal)
                    try box.encode(timedOut, forKey: .timedOut)
                }
            }

            public struct ToolVetoed: Codable, Hashable, Sendable {
                public var callId: Servo.CallId
                /// What the model reads of it, which starts with `Not run:`. A log from before this
                /// was written down has none, and there the model read
                /// `denied by <plugin>: <reason>`.
                public var content: Swift.String?
                /// The plugin that refused it, by id.
                public var plugin: Swift.String
                /// Why, in the plugin's own words.
                public var reason: Swift.String

                public init(
                    callId: Servo.CallId,
                    content: Swift.String? = nil,
                    plugin: Swift.String,
                    reason: Swift.String
                ) {
                    self.callId = callId
                    self.content = content
                    self.plugin = plugin
                    self.reason = reason
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case callId = "call_id"
                    case content
                    case plugin
                    case reason
                }
            }

            public struct ShellStarted: Codable, Hashable, Sendable {
                public var command: Swift.String
                public var shellId: Servo.CallId
                public var timeoutS: Swift.UInt64

                public init(
                    command: Swift.String,
                    shellId: Servo.CallId,
                    timeoutS: Swift.UInt64
                ) {
                    self.command = command
                    self.shellId = shellId
                    self.timeoutS = timeoutS
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case command
                    case shellId = "shell_id"
                    case timeoutS = "timeout_s"
                }
            }

            /// How a command ended, shared by `tool.finished` and `shell.finished`.
            public struct ShellFinished: Codable, Hashable, Sendable {
                public var binary: Swift.Bool
                /// The command as it was recorded, after redaction.
                public var command: Swift.String
                public var durationMs: Swift.UInt64
                public var exitCode: Swift.Int?
                public var interrupted: Swift.Bool
                /// The background job the command goes on as, when it reached the default time
                /// limit. It has not ended, so it has neither an exit code nor a signal.
                public var job: Swift.String?
                /// The message this result folds to, so `context.edit` can drop or
                /// summarize it.
                public var msgId: Servo.MsgId
                public var outputBytes: Swift.UInt64
                public var outputInline: Swift.String
                public var outputLines: Swift.UInt64
                public var outputPath: Swift.String?
                public var shellId: Servo.CallId
                /// POSIX signal number when the command was killed.
                public var signal: Swift.Int?
                public var timedOut: Swift.Bool

                public init(
                    binary: Swift.Bool,
                    command: Swift.String,
                    durationMs: Swift.UInt64,
                    exitCode: Swift.Int? = nil,
                    interrupted: Swift.Bool,
                    job: Swift.String? = nil,
                    msgId: Servo.MsgId,
                    outputBytes: Swift.UInt64,
                    outputInline: Swift.String,
                    outputLines: Swift.UInt64,
                    outputPath: Swift.String? = nil,
                    shellId: Servo.CallId,
                    signal: Swift.Int? = nil,
                    timedOut: Swift.Bool
                ) {
                    self.binary = binary
                    self.command = command
                    self.durationMs = durationMs
                    self.exitCode = exitCode
                    self.interrupted = interrupted
                    self.job = job
                    self.msgId = msgId
                    self.outputBytes = outputBytes
                    self.outputInline = outputInline
                    self.outputLines = outputLines
                    self.outputPath = outputPath
                    self.shellId = shellId
                    self.signal = signal
                    self.timedOut = timedOut
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case binary
                    case command
                    case durationMs = "duration_ms"
                    case exitCode = "exit_code"
                    case interrupted
                    case job
                    case msgId = "msg_id"
                    case outputBytes = "output_bytes"
                    case outputInline = "output_inline"
                    case outputLines = "output_lines"
                    case outputPath = "output_path"
                    case shellId = "shell_id"
                    case signal
                    case timedOut = "timed_out"
                }
            }

            public struct PluginError: Codable, Hashable, Sendable {
                public var message: Swift.String
                public var plugin: Swift.String
                public var point: Servo.HookPoint

                public init(
                    message: Swift.String,
                    plugin: Swift.String,
                    point: Servo.HookPoint
                ) {
                    self.message = message
                    self.plugin = plugin
                    self.point = point
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case message
                    case plugin
                    case point
                }
            }

            public struct HookCompleted: Codable, Hashable, Sendable {
                public var durationMs: Swift.UInt64
                public var event: Servo.HookPoint
                public var handler: Swift.String
                public var outcome: Swift.String
                public var reason: Swift.String?

                public init(
                    durationMs: Swift.UInt64,
                    event: Servo.HookPoint,
                    handler: Swift.String,
                    outcome: Swift.String,
                    reason: Swift.String? = nil
                ) {
                    self.durationMs = durationMs
                    self.event = event
                    self.handler = handler
                    self.outcome = outcome
                    self.reason = reason
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case durationMs = "duration_ms"
                    case event
                    case handler
                    case outcome
                    case reason
                }
            }

            public struct McpElicitationRequested: Codable, Hashable, Sendable {
                public var message: Swift.String
                public var mode: Swift.String
                public var requestId: Swift.String
                public var server: Swift.String

                public init(
                    message: Swift.String,
                    mode: Swift.String,
                    requestId: Swift.String,
                    server: Swift.String
                ) {
                    self.message = message
                    self.mode = mode
                    self.requestId = requestId
                    self.server = server
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case message
                    case mode
                    case requestId = "request_id"
                    case server
                }
            }

            public struct McpElicitationResolved: Codable, Hashable, Sendable {
                public var action: Swift.String
                public var mode: Swift.String
                public var reason: Swift.String?
                public var requestId: Swift.String
                public var server: Swift.String
                public var source: Swift.String

                public init(
                    action: Swift.String,
                    mode: Swift.String,
                    reason: Swift.String? = nil,
                    requestId: Swift.String,
                    server: Swift.String,
                    source: Swift.String
                ) {
                    self.action = action
                    self.mode = mode
                    self.reason = reason
                    self.requestId = requestId
                    self.server = server
                    self.source = source
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case action
                    case mode
                    case reason
                    case requestId = "request_id"
                    case server
                    case source
                }
            }

            public struct ChildSpawned: Codable, Hashable, Sendable {
                /// The id of the agent this session belongs to, when it is one.
                public var agentId: Swift.String?
                public var childId: Servo.SessionId
                public var kind: Servo.ChildKind
                /// The spec it was started with, typed so readers do not parse an
                /// unvalidated JSON value.
                public var spec: Servo.ChildSpawnSpec

                public init(
                    agentId: Swift.String? = nil,
                    childId: Servo.SessionId,
                    kind: Servo.ChildKind,
                    spec: Servo.ChildSpawnSpec
                ) {
                    self.agentId = agentId
                    self.childId = childId
                    self.kind = kind
                    self.spec = spec
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case agentId = "agent_id"
                    case childId = "child_id"
                    case kind
                    case spec
                }
            }

            public struct AgentQueued: Codable, Hashable, Sendable {
                public var id: Swift.String
                public var label: Swift.String
                public var spec: Servo.ChildSpawnSpec

                public init(
                    id: Swift.String,
                    label: Swift.String,
                    spec: Servo.ChildSpawnSpec
                ) {
                    self.id = id
                    self.label = label
                    self.spec = spec
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case id
                    case label
                    case spec
                }
            }

            public struct AgentEnded: Codable, Hashable, Sendable {
                /// Its session. Absent for an agent that never got one.
                public var childId: Servo.SessionId?
                public var id: Swift.String
                /// Whether nothing is owed to this session about it: the call that started
                /// it printed the answer, or this session stopped it itself. Otherwise an
                /// `agent.report` that names it has to follow.
                public var reported: Swift.Bool
                public var state: Servo.AgentState
                /// The turn that ended. Absent when none ran.
                public var turn: Servo.TurnId?

                public init(
                    childId: Servo.SessionId? = nil,
                    id: Swift.String,
                    reported: Swift.Bool,
                    state: Servo.AgentState,
                    turn: Servo.TurnId? = nil
                ) {
                    self.childId = childId
                    self.id = id
                    self.reported = reported
                    self.state = state
                    self.turn = turn
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case childId = "child_id"
                    case id
                    case reported
                    case state
                    case turn
                }
            }

            /// One `context.edit` the log recorded, in the shape a context policy reads it.
            public struct ContextEdit: Codable, Hashable, Sendable {
                public var msgIds: [Servo.MsgId]
                public var op: Servo.ContextOp
                /// The summary, for `ContextOp::Summarize` and for nothing else.
                public var text: Swift.String?

                public init(
                    msgIds: [Servo.MsgId],
                    op: Servo.ContextOp,
                    text: Swift.String? = nil
                ) {
                    self.msgIds = msgIds
                    self.op = op
                    self.text = text
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case msgIds = "msg_ids"
                    case op
                    case text
                }
            }

            public struct TurnFinished: Codable, Hashable, Sendable {
                public var reason: Servo.TurnReason
                public var stoppedBy: Servo.StoppedBy?
                public var turnId: Servo.TurnId

                public init(
                    reason: Servo.TurnReason,
                    stoppedBy: Servo.StoppedBy? = nil,
                    turnId: Servo.TurnId
                ) {
                    self.reason = reason
                    self.stoppedBy = stoppedBy
                    self.turnId = turnId
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case reason
                    case stoppedBy = "stopped_by"
                    case turnId = "turn_id"
                }
            }

            public struct CommandReaped: Codable, Hashable, Sendable {
                public var outcome: Servo.ReapOutcome
                /// The process group the record named.
                public var pid: Swift.Int
                /// Why nothing was signalled. Present exactly when `unverified`.
                public var reason: Swift.String?
                /// The descendant session the group belonged to. Present only when the
                /// group was one a resumed session settled on behalf of a descendant;
                /// absent means the command was this session's own.
                public var sessionId: Servo.SessionId?

                public init(
                    outcome: Servo.ReapOutcome,
                    pid: Swift.Int,
                    reason: Swift.String? = nil,
                    sessionId: Servo.SessionId? = nil
                ) {
                    self.outcome = outcome
                    self.pid = pid
                    self.reason = reason
                    self.sessionId = sessionId
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case outcome
                    case pid
                    case reason
                    case sessionId = "session_id"
                }
            }

            public struct CommandInvoked: Codable, Hashable, Sendable {
                public var argv: [Swift.String]
                public var callId: Servo.CallId?
                public var invocationId: Servo.InvocationId
                public var name: Swift.String

                public init(
                    argv: [Swift.String],
                    callId: Servo.CallId? = nil,
                    invocationId: Servo.InvocationId,
                    name: Swift.String
                ) {
                    self.argv = argv
                    self.callId = callId
                    self.invocationId = invocationId
                    self.name = name
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case argv
                    case callId = "call_id"
                    case invocationId = "invocation_id"
                    case name
                }
            }

            public struct CommandFinished: Codable, Hashable, Sendable {
                public var durationMs: Swift.UInt64
                public var exitCode: Swift.Int
                public var invocationId: Servo.InvocationId

                public init(
                    durationMs: Swift.UInt64,
                    exitCode: Swift.Int,
                    invocationId: Servo.InvocationId
                ) {
                    self.durationMs = durationMs
                    self.exitCode = exitCode
                    self.invocationId = invocationId
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case durationMs = "duration_ms"
                    case exitCode = "exit_code"
                    case invocationId = "invocation_id"
                }
            }

            public struct ApprovalRequested: Codable, Hashable, Sendable {
                public var approvalId: Servo.ApprovalId
                public var callId: Servo.CallId
                /// What is being asked, typed rather than an open string.
                public var detail: Servo.Escalation

                public init(
                    approvalId: Servo.ApprovalId,
                    callId: Servo.CallId,
                    detail: Servo.Escalation
                ) {
                    self.approvalId = approvalId
                    self.callId = callId
                    self.detail = detail
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case approvalId = "approval_id"
                    case callId = "call_id"
                    case detail
                }
            }

            public struct ApprovalResolved: Codable, Hashable, Sendable {
                public var approvalId: Servo.ApprovalId
                public var by: Servo.ApprovalBy
                public var decision: Servo.ApprovalDecision

                public init(
                    approvalId: Servo.ApprovalId,
                    by: Servo.ApprovalBy,
                    decision: Servo.ApprovalDecision
                ) {
                    self.approvalId = approvalId
                    self.by = by
                    self.decision = decision
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case approvalId = "approval_id"
                    case by
                    case decision
                }
            }

            public struct PermissionReviewed: Codable, Hashable, Sendable {
                /// Empty when the review failed or none was made.
                public var answers: [Servo.ReviewAnswer]
                /// The call the line belongs to. Absent for a job.
                public var callId: Servo.CallId?
                /// How much the reviewer was shown.
                public var context: Servo.ReviewContext
                /// What went wrong, for a review that failed.
                public var error: Swift.String?
                /// The probability from which a decision model's answer counted as a yes.
                public var flagAbove: Swift.Double?
                public var latencyMs: Swift.UInt64
                /// The whole line, after redaction.
                public var line: Swift.String
                /// Why it was flagged.
                public var reason: Swift.String?
                /// The `model.side_request` records of the review.
                public var reqIds: [Servo.ReqId]
                public var result: Servo.ReviewResult
                /// The version of the questions' wording. 0 when none was asked.
                public var wording: Swift.Int

                public init(
                    answers: [Servo.ReviewAnswer] = [],
                    callId: Servo.CallId? = nil,
                    context: Servo.ReviewContext,
                    error: Swift.String? = nil,
                    flagAbove: Swift.Double? = nil,
                    latencyMs: Swift.UInt64,
                    line: Swift.String,
                    reason: Swift.String? = nil,
                    reqIds: [Servo.ReqId] = [],
                    result: Servo.ReviewResult,
                    wording: Swift.Int = 0
                ) {
                    self.answers = answers
                    self.callId = callId
                    self.context = context
                    self.error = error
                    self.flagAbove = flagAbove
                    self.latencyMs = latencyMs
                    self.line = line
                    self.reason = reason
                    self.reqIds = reqIds
                    self.result = result
                    self.wording = wording
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case answers
                    case callId = "call_id"
                    case context
                    case error
                    case flagAbove = "flag_above"
                    case latencyMs = "latency_ms"
                    case line
                    case reason
                    case reqIds = "req_ids"
                    case result
                    case wording
                }

                public init(from decoder: any Decoder) throws {
                    let box = try decoder.container(keyedBy: CodingKeys.self)
                    answers = try box.decodeIfPresent([Servo.ReviewAnswer].self, forKey: .answers) ?? []
                    callId = try box.decodeIfPresent(Servo.CallId.self, forKey: .callId)
                    context = try box.decode(Servo.ReviewContext.self, forKey: .context)
                    error = try box.decodeIfPresent(Swift.String.self, forKey: .error)
                    flagAbove = try box.decodeIfPresent(Swift.Double.self, forKey: .flagAbove)
                    latencyMs = try box.decode(Swift.UInt64.self, forKey: .latencyMs)
                    line = try box.decode(Swift.String.self, forKey: .line)
                    reason = try box.decodeIfPresent(Swift.String.self, forKey: .reason)
                    reqIds = try box.decodeIfPresent([Servo.ReqId].self, forKey: .reqIds) ?? []
                    result = try box.decode(Servo.ReviewResult.self, forKey: .result)
                    wording = try box.decodeIfPresent(Swift.Int.self, forKey: .wording) ?? 0
                }

                public func encode(to encoder: any Encoder) throws {
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    if answers != [] { try box.encode(answers, forKey: .answers) }
                    try box.encodeIfPresent(callId, forKey: .callId)
                    try box.encode(context, forKey: .context)
                    try box.encodeIfPresent(error, forKey: .error)
                    try box.encodeIfPresent(flagAbove, forKey: .flagAbove)
                    try box.encode(latencyMs, forKey: .latencyMs)
                    try box.encode(line, forKey: .line)
                    try box.encodeIfPresent(reason, forKey: .reason)
                    if reqIds != [] { try box.encode(reqIds, forKey: .reqIds) }
                    try box.encode(result, forKey: .result)
                    if wording != 0 { try box.encode(wording, forKey: .wording) }
                }
            }

            public struct PermissionRequested: Codable, Hashable, Sendable {
                /// The agent that asks, when the question comes from one below the session
                /// that records it.
                public var agent: Servo.AskingAgent?
                /// The call the line belongs to. Absent for a Servo command that was
                /// invoked outside a call the session is still running.
                public var callId: Servo.CallId?
                /// The commands and files that raised the question. For a line that could
                /// not be read, the ones that were found in it, which may be none.
                public var items: [Servo.PermissionItem]
                /// The whole line, after redaction.
                public var line: Swift.String
                public var permissionId: Servo.PermissionId
                /// The line already ran once and was stopped at a guarded file, so
                /// allowing it runs the whole of it again.
                public var rerun: Swift.Bool
                /// The named shell the line runs in.
                public var shell: Servo.AskingShell?
                /// Why the line could not be read. It can then only be refused or run
                /// once, because no glob describes it.
                public var unreadable: Swift.String?

                public init(
                    agent: Servo.AskingAgent? = nil,
                    callId: Servo.CallId? = nil,
                    items: [Servo.PermissionItem] = [],
                    line: Swift.String,
                    permissionId: Servo.PermissionId,
                    rerun: Swift.Bool = false,
                    shell: Servo.AskingShell? = nil,
                    unreadable: Swift.String? = nil
                ) {
                    self.agent = agent
                    self.callId = callId
                    self.items = items
                    self.line = line
                    self.permissionId = permissionId
                    self.rerun = rerun
                    self.shell = shell
                    self.unreadable = unreadable
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case agent
                    case callId = "call_id"
                    case items
                    case line
                    case permissionId = "permission_id"
                    case rerun
                    case shell
                    case unreadable
                }

                public init(from decoder: any Decoder) throws {
                    let box = try decoder.container(keyedBy: CodingKeys.self)
                    agent = try box.decodeIfPresent(Servo.AskingAgent.self, forKey: .agent)
                    callId = try box.decodeIfPresent(Servo.CallId.self, forKey: .callId)
                    items = try box.decodeIfPresent([Servo.PermissionItem].self, forKey: .items) ?? []
                    line = try box.decode(Swift.String.self, forKey: .line)
                    permissionId = try box.decode(Servo.PermissionId.self, forKey: .permissionId)
                    rerun = try box.decodeIfPresent(Swift.Bool.self, forKey: .rerun) ?? false
                    shell = try box.decodeIfPresent(Servo.AskingShell.self, forKey: .shell)
                    unreadable = try box.decodeIfPresent(Swift.String.self, forKey: .unreadable)
                }

                public func encode(to encoder: any Encoder) throws {
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encodeIfPresent(agent, forKey: .agent)
                    try box.encodeIfPresent(callId, forKey: .callId)
                    if items != [] { try box.encode(items, forKey: .items) }
                    try box.encode(line, forKey: .line)
                    try box.encode(permissionId, forKey: .permissionId)
                    if rerun != false { try box.encode(rerun, forKey: .rerun) }
                    try box.encodeIfPresent(shell, forKey: .shell)
                    try box.encodeIfPresent(unreadable, forKey: .unreadable)
                }
            }

            public struct PermissionResolved: Codable, Hashable, Sendable {
                public var answer: Servo.PermissionDecision
                public var by: Servo.ApprovalBy
                public var permissionId: Servo.PermissionId
                /// Why it was refused, in the words of whoever refused it.
                public var reason: Swift.String?

                public init(
                    answer: Servo.PermissionDecision,
                    by: Servo.ApprovalBy,
                    permissionId: Servo.PermissionId,
                    reason: Swift.String? = nil
                ) {
                    self.answer = answer
                    self.by = by
                    self.permissionId = permissionId
                    self.reason = reason
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case answer
                    case by
                    case permissionId = "permission_id"
                    case reason
                }
            }

            public struct PermissionRemembered: Codable, Hashable, Sendable {
                public var access: Servo.PermissionAccess?
                public var kind: Servo.PermissionKind
                public var pattern: Swift.String

                public init(
                    access: Servo.PermissionAccess? = nil,
                    kind: Servo.PermissionKind,
                    pattern: Swift.String
                ) {
                    self.access = access
                    self.kind = kind
                    self.pattern = pattern
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case access
                    case kind
                    case pattern
                }
            }

            public struct PermissionForgotten: Codable, Hashable, Sendable {
                public var access: Servo.PermissionAccess?
                /// Absent when everything was taken back.
                public var kind: Servo.PermissionKind?
                /// Absent when everything was taken back.
                public var pattern: Swift.String?

                public init(
                    access: Servo.PermissionAccess? = nil,
                    kind: Servo.PermissionKind? = nil,
                    pattern: Swift.String? = nil
                ) {
                    self.access = access
                    self.kind = kind
                    self.pattern = pattern
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case access
                    case kind
                    case pattern
                }
            }

            public struct PermissionModeChanged: Codable, Hashable, Sendable {
                public var mode: Servo.PermissionMode

                public init(
                    mode: Servo.PermissionMode
                ) {
                    self.mode = mode
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case mode
                }
            }

            public struct BudgetChanged: Codable, Hashable, Sendable {
                /// Millionths of a US dollar. Absent for no limit.
                public var costMicros: Swift.UInt64?

                public init(
                    costMicros: Swift.UInt64? = nil
                ) {
                    self.costMicros = costMicros
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case costMicros = "cost_micros"
                }
            }

            public struct GrantRequested: Codable, Hashable, Sendable {
                /// The agent that asks, when it comes from one below the session that
                /// records it.
                public var agent: Servo.AskingAgent?
                /// The call that asked, when a live model call did.
                public var callId: Servo.CallId?
                public var grantId: Servo.GrantId
                public var request: Servo.GrantRequest

                public init(
                    agent: Servo.AskingAgent? = nil,
                    callId: Servo.CallId? = nil,
                    grantId: Servo.GrantId,
                    request: Servo.GrantRequest
                ) {
                    self.agent = agent
                    self.callId = callId
                    self.grantId = grantId
                    self.request = request
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case agent
                    case callId = "call_id"
                    case grantId = "grant_id"
                    case request
                }
            }

            public struct GrantResolved: Codable, Hashable, Sendable {
                public var by: Servo.ApprovalBy
                public var decision: Servo.GrantDecision
                public var grantId: Servo.GrantId

                public init(
                    by: Servo.ApprovalBy,
                    decision: Servo.GrantDecision,
                    grantId: Servo.GrantId
                ) {
                    self.by = by
                    self.decision = decision
                    self.grantId = grantId
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case by
                    case decision
                    case grantId = "grant_id"
                }
            }

            public struct GrantForgotten: Codable, Hashable, Sendable {
                /// Absent when every session grant was taken back.
                public var port: Swift.Int?

                public init(
                    port: Swift.Int? = nil
                ) {
                    self.port = port
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case port
                }
            }

            /// What a surface shows of a question beside its words.
            public struct QuestionRequested: Codable, Hashable, Sendable {
                /// What each choice does, in the order of the choices. Empty when they say it themselves.
                public var about: [Swift.String]
                /// Whether a free-form answer may be empty or whitespace-only.
                public var allowBlank: Swift.Bool
                public var callId: Servo.CallId
                public var choices: [Swift.String]
                /// The choice that is selected first, counted from 0.
                public var first: Swift.Int
                public var multiple: Swift.Bool
                /// Whether the choices are all there is to answer, so that no field offers more.
                public var onlyChoices: Swift.Bool
                /// Whether the owner may answer in their own words instead of with a choice.
                public var ownWords: Swift.Bool
                public var page: Servo.QuestionPage?
                public var question: Swift.String
                public var questionId: Servo.QuestionId
                public var title: Swift.String?
                /// One line on what is not as usual about it, which stands out.
                public var warning: Swift.String?
                /// The workflow that the title begins with, as it is written there.
                public var workflow: Swift.String?

                public init(
                    about: [Swift.String] = [],
                    allowBlank: Swift.Bool = false,
                    callId: Servo.CallId,
                    choices: [Swift.String] = [],
                    first: Swift.Int = 0,
                    multiple: Swift.Bool = false,
                    onlyChoices: Swift.Bool = false,
                    ownWords: Swift.Bool = false,
                    page: Servo.QuestionPage? = nil,
                    question: Swift.String,
                    questionId: Servo.QuestionId,
                    title: Swift.String? = nil,
                    warning: Swift.String? = nil,
                    workflow: Swift.String? = nil
                ) {
                    self.about = about
                    self.allowBlank = allowBlank
                    self.callId = callId
                    self.choices = choices
                    self.first = first
                    self.multiple = multiple
                    self.onlyChoices = onlyChoices
                    self.ownWords = ownWords
                    self.page = page
                    self.question = question
                    self.questionId = questionId
                    self.title = title
                    self.warning = warning
                    self.workflow = workflow
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case about
                    case allowBlank = "allow_blank"
                    case callId = "call_id"
                    case choices
                    case first
                    case multiple
                    case onlyChoices = "only_choices"
                    case ownWords = "own_words"
                    case page
                    case question
                    case questionId = "question_id"
                    case title
                    case warning
                    case workflow
                }

                public init(from decoder: any Decoder) throws {
                    let box = try decoder.container(keyedBy: CodingKeys.self)
                    about = try box.decodeIfPresent([Swift.String].self, forKey: .about) ?? []
                    allowBlank = try box.decodeIfPresent(Swift.Bool.self, forKey: .allowBlank) ?? false
                    callId = try box.decode(Servo.CallId.self, forKey: .callId)
                    choices = try box.decodeIfPresent([Swift.String].self, forKey: .choices) ?? []
                    first = try box.decodeIfPresent(Swift.Int.self, forKey: .first) ?? 0
                    multiple = try box.decodeIfPresent(Swift.Bool.self, forKey: .multiple) ?? false
                    onlyChoices = try box.decodeIfPresent(Swift.Bool.self, forKey: .onlyChoices) ?? false
                    ownWords = try box.decodeIfPresent(Swift.Bool.self, forKey: .ownWords) ?? false
                    page = try box.decodeIfPresent(Servo.QuestionPage.self, forKey: .page)
                    question = try box.decode(Swift.String.self, forKey: .question)
                    questionId = try box.decode(Servo.QuestionId.self, forKey: .questionId)
                    title = try box.decodeIfPresent(Swift.String.self, forKey: .title)
                    warning = try box.decodeIfPresent(Swift.String.self, forKey: .warning)
                    workflow = try box.decodeIfPresent(Swift.String.self, forKey: .workflow)
                }

                public func encode(to encoder: any Encoder) throws {
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    if about != [] { try box.encode(about, forKey: .about) }
                    if allowBlank != false { try box.encode(allowBlank, forKey: .allowBlank) }
                    try box.encode(callId, forKey: .callId)
                    if choices != [] { try box.encode(choices, forKey: .choices) }
                    if first != 0 { try box.encode(first, forKey: .first) }
                    if multiple != false { try box.encode(multiple, forKey: .multiple) }
                    if onlyChoices != false { try box.encode(onlyChoices, forKey: .onlyChoices) }
                    if ownWords != false { try box.encode(ownWords, forKey: .ownWords) }
                    try box.encodeIfPresent(page, forKey: .page)
                    try box.encode(question, forKey: .question)
                    try box.encode(questionId, forKey: .questionId)
                    try box.encodeIfPresent(title, forKey: .title)
                    try box.encodeIfPresent(warning, forKey: .warning)
                    try box.encodeIfPresent(workflow, forKey: .workflow)
                }
            }

            public struct QuestionResolved: Codable, Hashable, Sendable {
                public var outcome: Servo.QuestionOutcome
                public var questionId: Servo.QuestionId

                public init(
                    outcome: Servo.QuestionOutcome,
                    questionId: Servo.QuestionId
                ) {
                    self.outcome = outcome
                    self.questionId = questionId
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case outcome
                    case questionId = "question_id"
                }
            }

            public struct SessionWarning: Codable, Hashable, Sendable {
                public var code: Swift.String
                /// How to resolve it. Absent only on a warning written before hints
                /// became required; read such a record as a plain remark.
                public var hint: Swift.String?
                public var message: Swift.String

                public init(
                    code: Swift.String,
                    hint: Swift.String? = nil,
                    message: Swift.String
                ) {
                    self.code = code
                    self.hint = hint
                    self.message = message
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case code
                    case hint
                    case message
                }
            }

            public struct SessionNotice: Codable, Hashable, Sendable {
                public var kind: Swift.String
                public var message: Swift.String
                /// The ids of the models that `message` names, of the provider that is asked. A
                /// surface can show the names a person knows them by instead.
                public var models: [Swift.String]

                public init(
                    kind: Swift.String,
                    message: Swift.String,
                    models: [Swift.String] = []
                ) {
                    self.kind = kind
                    self.message = message
                    self.models = models
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case kind
                    case message
                    case models
                }

                public init(from decoder: any Decoder) throws {
                    let box = try decoder.container(keyedBy: CodingKeys.self)
                    kind = try box.decode(Swift.String.self, forKey: .kind)
                    message = try box.decode(Swift.String.self, forKey: .message)
                    models = try box.decodeIfPresent([Swift.String].self, forKey: .models) ?? []
                }

                public func encode(to encoder: any Encoder) throws {
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode(kind, forKey: .kind)
                    try box.encode(message, forKey: .message)
                    if models != [] { try box.encode(models, forKey: .models) }
                }
            }

            /// The checked answer of a run: its value, or why it does not fit.
            public struct RunResult: Codable, Hashable, Sendable {
                /// What the model said instead, when it does not fit: empty when it said nothing.
                public var answer: Swift.String?
                /// Why it does not fit.
                public var errors: [Servo.AnswerError]
                /// Whether the answer fits the schema.
                public var valid: Swift.Bool
                /// The answer, when it fits. An answer of `null` is one too.
                public var value: JSONValue?

                public init(
                    answer: Swift.String? = nil,
                    errors: [Servo.AnswerError] = [],
                    valid: Swift.Bool,
                    value: JSONValue? = nil
                ) {
                    self.answer = answer
                    self.errors = errors
                    self.valid = valid
                    self.value = value
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case answer
                    case errors
                    case valid
                    case value
                }

                public init(from decoder: any Decoder) throws {
                    let box = try decoder.container(keyedBy: CodingKeys.self)
                    answer = try box.decodeIfPresent(Swift.String.self, forKey: .answer)
                    errors = try box.decodeIfPresent([Servo.AnswerError].self, forKey: .errors) ?? []
                    valid = try box.decode(Swift.Bool.self, forKey: .valid)
                    value = try box.decodeIfPresent(JSONValue.self, forKey: .value)
                }

                public func encode(to encoder: any Encoder) throws {
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encodeIfPresent(answer, forKey: .answer)
                    if errors != [] { try box.encode(errors, forKey: .errors) }
                    try box.encode(valid, forKey: .valid)
                    try box.encodeIfPresent(value, forKey: .value)
                }
            }

            /// What a run holds its session to until it ends. After that the session has what its
            /// config says again.
            public struct RunStarted: Codable, Hashable, Sendable {
                /// How requests to go past the sandbox are answered, when whoever started the run
                /// said so.
                public var approve: Servo.ApprovalPolicy?
                /// How long a question waits before it is refused, also while somebody is there.
                public var askTimeoutMs: Swift.UInt64?
                /// The automation whose run it is, when one started it.
                public var automation: Servo.AutomationRun?
                /// What started the run, in the words of whoever did.
                public var from: Swift.String?
                /// What the session and everything below it may spend.
                public var limits: Servo.SpendLimits?
                /// How long the run may work, without the time in which a question of it
                /// waits for the owner. After a crash it starts over with the session.
                public var maxActiveMs: Swift.UInt64?
                /// How long the run may take, counted from when it began.
                public var maxTimeMs: Swift.UInt64?
                /// What becomes of a question. Absent when whoever started the run did not say.
                public var onAsk: Servo.OnAsk?
                /// The JSON Schema the answer has to fit.
                public var outputSchema: [Swift.String: JSONValue]?
                /// The mode of the run, in a session that has one of its own: the stricter of the two
                /// holds. What the owner allowed in the session before the run does not count in it, and
                /// neither does what they said there.
                public var permissions: Servo.PermissionMode?
                /// Which ends the owner is told of. Absent for what their config says.
                public var tells: Servo.RunTells?

                public init(
                    approve: Servo.ApprovalPolicy? = nil,
                    askTimeoutMs: Swift.UInt64? = nil,
                    automation: Servo.AutomationRun? = nil,
                    from: Swift.String? = nil,
                    limits: Servo.SpendLimits? = nil,
                    maxActiveMs: Swift.UInt64? = nil,
                    maxTimeMs: Swift.UInt64? = nil,
                    onAsk: Servo.OnAsk? = nil,
                    outputSchema: [Swift.String: JSONValue]? = nil,
                    permissions: Servo.PermissionMode? = nil,
                    tells: Servo.RunTells? = nil
                ) {
                    self.approve = approve
                    self.askTimeoutMs = askTimeoutMs
                    self.automation = automation
                    self.from = from
                    self.limits = limits
                    self.maxActiveMs = maxActiveMs
                    self.maxTimeMs = maxTimeMs
                    self.onAsk = onAsk
                    self.outputSchema = outputSchema
                    self.permissions = permissions
                    self.tells = tells
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case approve
                    case askTimeoutMs = "ask_timeout_ms"
                    case automation
                    case from
                    case limits
                    case maxActiveMs = "max_active_ms"
                    case maxTimeMs = "max_time_ms"
                    case onAsk = "on_ask"
                    case outputSchema = "output_schema"
                    case permissions
                    case tells
                }
            }

            public struct RunEnded: Codable, Hashable, Sendable {
                public var reason: Servo.TurnReason
                /// Whether its answer fits the schema it was given.
                public var result: Servo.AnswerResult?
                /// What stopped it, when something did.
                public var stoppedBy: Servo.StoppedBy?
                /// Its last turn. Absent when it had none.
                public var turnId: Servo.TurnId?

                public init(
                    reason: Servo.TurnReason,
                    result: Servo.AnswerResult? = nil,
                    stoppedBy: Servo.StoppedBy? = nil,
                    turnId: Servo.TurnId? = nil
                ) {
                    self.reason = reason
                    self.result = result
                    self.stoppedBy = stoppedBy
                    self.turnId = turnId
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case reason
                    case result
                    case stoppedBy = "stopped_by"
                    case turnId = "turn_id"
                }
            }

            public struct PluginEvent: Codable, Hashable, Sendable {
                public var data: JSONValue
                public var kind: Swift.String
                public var plugin: Swift.String

                public init(
                    data: JSONValue,
                    kind: Swift.String,
                    plugin: Swift.String
                ) {
                    self.data = data
                    self.kind = kind
                    self.plugin = plugin
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case data
                    case kind
                    case plugin
                }
            }

            /// Broadcast only: input steered into `from_turn` was not read by it and now
            /// opens `turn_id` as the next turn.
            public struct SteeringRequeued: Codable, Hashable, Sendable {
                public var fromTurn: Servo.TurnId
                public var turnId: Servo.TurnId

                public init(
                    fromTurn: Servo.TurnId,
                    turnId: Servo.TurnId
                ) {
                    self.fromTurn = fromTurn
                    self.turnId = turnId
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case fromTurn = "from_turn"
                    case turnId = "turn_id"
                }
            }

            /// Broadcast only: the streamed reasoning, text, and tool-call fragments.
            public struct ModelDelta: Codable, Hashable, Sendable {
                /// Which block of the reply `reasoning` or `text` belongs to, for an
                /// endpoint that says: pieces of one kind with the same number join.
                public var block: Swift.Int?
                /// Provider metadata for the chunk that carried this delta.
                public var opaque: Servo.ProviderOpaque?
                /// What the model is thinking before it answers.
                public var reasoning: Swift.String?
                public var reqId: Servo.ReqId
                public var text: Swift.String?
                public var toolCallDelta: Servo.ToolCallDelta?

                public init(
                    block: Swift.Int? = nil,
                    opaque: Servo.ProviderOpaque? = nil,
                    reasoning: Swift.String? = nil,
                    reqId: Servo.ReqId,
                    text: Swift.String? = nil,
                    toolCallDelta: Servo.ToolCallDelta? = nil
                ) {
                    self.block = block
                    self.opaque = opaque
                    self.reasoning = reasoning
                    self.reqId = reqId
                    self.text = text
                    self.toolCallDelta = toolCallDelta
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case block
                    case opaque
                    case reasoning
                    case reqId = "req_id"
                    case text
                    case toolCallDelta = "tool_call_delta"
                }
            }

            /// Broadcast only: output as it arrives.
            public struct ToolOutput: Codable, Hashable, Sendable {
                public var callId: Servo.CallId
                public var data: Swift.String

                public init(
                    callId: Servo.CallId,
                    data: Swift.String
                ) {
                    self.callId = callId
                    self.data = data
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case callId = "call_id"
                    case data
                }
            }

            /// Broadcast only: a command's output as it arrives, already redacted.
            public struct ShellOutput: Codable, Hashable, Sendable {
                public var data: Swift.String
                public var shellId: Servo.CallId

                public init(
                    data: Swift.String,
                    shellId: Servo.CallId
                ) {
                    self.data = data
                    self.shellId = shellId
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case data
                    case shellId = "shell_id"
                }
            }

            /// Broadcast only: something a plugin is busy with now. The `session.notice` or
            /// warning that says how it went takes its place, so it is never logged: a log
            /// must not say that something is running which no longer is.
            public struct SessionProgress: Codable, Hashable, Sendable {
                public var kind: Swift.String
                public var message: Swift.String

                public init(
                    kind: Swift.String,
                    message: Swift.String
                ) {
                    self.kind = kind
                    self.message = message
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case kind
                    case message
                }
            }

            /// Broadcast only: the messages that wait to be read, whole, each time the list
            /// changes.
            public struct QueueChanged: Codable, Hashable, Sendable {
                public var queue: [Servo.QueuedInput]
                /// Those left from when the session was last open, which wait for a person.
                public var unsent: [Servo.UnsentInput]

                public init(
                    queue: [Servo.QueuedInput],
                    unsent: [Servo.UnsentInput] = []
                ) {
                    self.queue = queue
                    self.unsent = unsent
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case queue
                    case unsent
                }

                public init(from decoder: any Decoder) throws {
                    let box = try decoder.container(keyedBy: CodingKeys.self)
                    queue = try box.decode([Servo.QueuedInput].self, forKey: .queue)
                    unsent = try box.decodeIfPresent([Servo.UnsentInput].self, forKey: .unsent) ?? []
                }

                public func encode(to encoder: any Encoder) throws {
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode(queue, forKey: .queue)
                    if unsent != [] { try box.encode(unsent, forKey: .unsent) }
                }
            }

            /// Broadcast only: the session needs its owner, stopped with an error, or has
            /// finished. A session with nobody to tell, such as a headless run's, sends none.
            public struct SessionAttention: Codable, Hashable, Sendable {
                /// How many agents of the session ended during the work, on `finished`.
                public var agents: Swift.Int?
                public var kind: Swift.String
                /// What to show, which is one of a few fixed lines and never holds a command, a
                /// question, or an answer.
                public var line: Swift.String
                /// How long the work took, on `finished`: from the owner's last message that was
                /// read, by the session or by an agent, or from the last agent they started.
                public var workMs: Swift.UInt64?

                public init(
                    agents: Swift.Int? = nil,
                    kind: Swift.String,
                    line: Swift.String,
                    workMs: Swift.UInt64? = nil
                ) {
                    self.agents = agents
                    self.kind = kind
                    self.line = line
                    self.workMs = workMs
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case agents
                    case kind
                    case line
                    case workMs = "work_ms"
                }
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case type
            }

            public init(from decoder: any Decoder) throws {
                let box = try decoder.container(keyedBy: CodingKeys.self)
                switch try box.decode(Swift.String.self, forKey: .type) {
                case "session.created": self = .sessionCreated(try SessionCreated(from: decoder))
                case "session.resumed": self = .sessionResumed(try SessionResumed(from: decoder))
                case "model.changed": self = .modelChanged(try ModelChanged(from: decoder))
                case "model.backup_skipped": self = .modelBackupSkipped(try ModelBackupSkipped(from: decoder))
                case "session.reloaded": self = .sessionReloaded(try SessionReloaded(from: decoder))
                case "prompt.renewed": self = .promptRenewed(try PromptRenewed(from: decoder))
                case "reasoning.changed": self = .reasoningChanged(try ReasoningChanged(from: decoder))
                case "session.renamed": self = .sessionRenamed(try SessionRenamed(from: decoder))
                case "session.moved": self = .sessionMoved(try SessionMoved(from: decoder))
                case "fork.taken": self = .forkTaken(try ForkTaken(from: decoder))
                case "fork.untaken": self = .forkUntaken(try ForkUntaken(from: decoder))
                case "session.read_only": self = .sessionReadOnly
                case "user.message": self = .userMessage(try UserMessage(from: decoder))
                case "outside.message": self = .outsideMessage(try OutsideMessage(from: decoder))
                case "message.queued": self = .messageQueued(try MessageQueued(from: decoder))
                case "message.withdrawn": self = .messageWithdrawn(try MessageWithdrawn(from: decoder))
                case "steer.refused": self = .steerRefused(try SteerRefused(from: decoder))
                case "developer.message": self = .developerMessage(try DeveloperMessage(from: decoder))
                case "agent.report": self = .agentReport(try AgentReport(from: decoder))
                case "hook.context": self = .hookContext(try HookContext(from: decoder))
                case "agent.directed": self = .agentDirected(try AgentDirected(from: decoder))
                case "agent.directions": self = .agentDirections(try AgentDirections(from: decoder))
                case "turn.started": self = .turnStarted(try TurnStarted(from: decoder))
                case "model.request": self = .modelRequest(try ModelRequest(from: decoder))
                case "thinking.dropped": self = .thinkingDropped(try ThinkingDropped(from: decoder))
                case "model.retry": self = .modelRetry(try ModelRetry(from: decoder))
                case "model.response": self = .modelResponse(try ModelResponse(from: decoder))
                case "model.side_request": self = .modelSideRequest(try ModelSideRequest(from: decoder))
                case "model.unfinished": self = .modelUnfinished(try ModelUnfinished(from: decoder))
                case "model.error": self = .modelError(try ModelError(from: decoder))
                case "tool.started": self = .toolStarted(try ToolStarted(from: decoder))
                case "tool.finished": self = .toolFinished(try ToolFinished(from: decoder))
                case "tool.vetoed": self = .toolVetoed(try ToolVetoed(from: decoder))
                case "shell.started": self = .shellStarted(try ShellStarted(from: decoder))
                case "shell.finished": self = .shellFinished(try ShellFinished(from: decoder))
                case "plugin.error": self = .pluginError(try PluginError(from: decoder))
                case "hook.completed": self = .hookCompleted(try HookCompleted(from: decoder))
                case "mcp.elicitation.requested": self = .mcpElicitationRequested(try McpElicitationRequested(from: decoder))
                case "mcp.elicitation.resolved": self = .mcpElicitationResolved(try McpElicitationResolved(from: decoder))
                case "child.spawned": self = .childSpawned(try ChildSpawned(from: decoder))
                case "agent.queued": self = .agentQueued(try AgentQueued(from: decoder))
                case "agent.ended": self = .agentEnded(try AgentEnded(from: decoder))
                case "context.edit": self = .contextEdit(try ContextEdit(from: decoder))
                case "turn.finished": self = .turnFinished(try TurnFinished(from: decoder))
                case "command.reaped": self = .commandReaped(try CommandReaped(from: decoder))
                case "command.invoked": self = .commandInvoked(try CommandInvoked(from: decoder))
                case "command.finished": self = .commandFinished(try CommandFinished(from: decoder))
                case "approval.requested": self = .approvalRequested(try ApprovalRequested(from: decoder))
                case "approval.resolved": self = .approvalResolved(try ApprovalResolved(from: decoder))
                case "permission.reviewed": self = .permissionReviewed(try PermissionReviewed(from: decoder))
                case "permission.requested": self = .permissionRequested(try PermissionRequested(from: decoder))
                case "permission.resolved": self = .permissionResolved(try PermissionResolved(from: decoder))
                case "permission.remembered": self = .permissionRemembered(try PermissionRemembered(from: decoder))
                case "permission.forgotten": self = .permissionForgotten(try PermissionForgotten(from: decoder))
                case "permission.mode_changed": self = .permissionModeChanged(try PermissionModeChanged(from: decoder))
                case "budget.changed": self = .budgetChanged(try BudgetChanged(from: decoder))
                case "grant.requested": self = .grantRequested(try GrantRequested(from: decoder))
                case "grant.resolved": self = .grantResolved(try GrantResolved(from: decoder))
                case "grant.forgotten": self = .grantForgotten(try GrantForgotten(from: decoder))
                case "question.requested": self = .questionRequested(try QuestionRequested(from: decoder))
                case "question.resolved": self = .questionResolved(try QuestionResolved(from: decoder))
                case "session.warning": self = .sessionWarning(try SessionWarning(from: decoder))
                case "session.notice": self = .sessionNotice(try SessionNotice(from: decoder))
                case "run.result": self = .runResult(try RunResult(from: decoder))
                case "run.started": self = .runStarted(try RunStarted(from: decoder))
                case "run.ended": self = .runEnded(try RunEnded(from: decoder))
                case "plugin.event": self = .pluginEvent(try PluginEvent(from: decoder))
                case "steering.requeued": self = .steeringRequeued(try SteeringRequeued(from: decoder))
                case "model.delta": self = .modelDelta(try ModelDelta(from: decoder))
                case "tool.output": self = .toolOutput(try ToolOutput(from: decoder))
                case "shell.output": self = .shellOutput(try ShellOutput(from: decoder))
                case "session.progress": self = .sessionProgress(try SessionProgress(from: decoder))
                case "queue.changed": self = .queueChanged(try QueueChanged(from: decoder))
                case "session.attention": self = .sessionAttention(try SessionAttention(from: decoder))
                default: self = .newer(try JSONValue(from: decoder))
                }
            }

            public func encode(to encoder: any Encoder) throws {
                switch self {
                case .sessionCreated(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("session.created", forKey: .type)
                    try it.encode(to: encoder)
                case .sessionResumed(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("session.resumed", forKey: .type)
                    try it.encode(to: encoder)
                case .modelChanged(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("model.changed", forKey: .type)
                    try it.encode(to: encoder)
                case .modelBackupSkipped(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("model.backup_skipped", forKey: .type)
                    try it.encode(to: encoder)
                case .sessionReloaded(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("session.reloaded", forKey: .type)
                    try it.encode(to: encoder)
                case .promptRenewed(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("prompt.renewed", forKey: .type)
                    try it.encode(to: encoder)
                case .reasoningChanged(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("reasoning.changed", forKey: .type)
                    try it.encode(to: encoder)
                case .sessionRenamed(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("session.renamed", forKey: .type)
                    try it.encode(to: encoder)
                case .sessionMoved(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("session.moved", forKey: .type)
                    try it.encode(to: encoder)
                case .forkTaken(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("fork.taken", forKey: .type)
                    try it.encode(to: encoder)
                case .forkUntaken(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("fork.untaken", forKey: .type)
                    try it.encode(to: encoder)
                case .sessionReadOnly:
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("session.read_only", forKey: .type)
                case .userMessage(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("user.message", forKey: .type)
                    try it.encode(to: encoder)
                case .outsideMessage(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("outside.message", forKey: .type)
                    try it.encode(to: encoder)
                case .messageQueued(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("message.queued", forKey: .type)
                    try it.encode(to: encoder)
                case .messageWithdrawn(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("message.withdrawn", forKey: .type)
                    try it.encode(to: encoder)
                case .steerRefused(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("steer.refused", forKey: .type)
                    try it.encode(to: encoder)
                case .developerMessage(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("developer.message", forKey: .type)
                    try it.encode(to: encoder)
                case .agentReport(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("agent.report", forKey: .type)
                    try it.encode(to: encoder)
                case .hookContext(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("hook.context", forKey: .type)
                    try it.encode(to: encoder)
                case .agentDirected(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("agent.directed", forKey: .type)
                    try it.encode(to: encoder)
                case .agentDirections(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("agent.directions", forKey: .type)
                    try it.encode(to: encoder)
                case .turnStarted(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("turn.started", forKey: .type)
                    try it.encode(to: encoder)
                case .modelRequest(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("model.request", forKey: .type)
                    try it.encode(to: encoder)
                case .thinkingDropped(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("thinking.dropped", forKey: .type)
                    try it.encode(to: encoder)
                case .modelRetry(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("model.retry", forKey: .type)
                    try it.encode(to: encoder)
                case .modelResponse(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("model.response", forKey: .type)
                    try it.encode(to: encoder)
                case .modelSideRequest(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("model.side_request", forKey: .type)
                    try it.encode(to: encoder)
                case .modelUnfinished(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("model.unfinished", forKey: .type)
                    try it.encode(to: encoder)
                case .modelError(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("model.error", forKey: .type)
                    try it.encode(to: encoder)
                case .toolStarted(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("tool.started", forKey: .type)
                    try it.encode(to: encoder)
                case .toolFinished(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("tool.finished", forKey: .type)
                    try it.encode(to: encoder)
                case .toolVetoed(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("tool.vetoed", forKey: .type)
                    try it.encode(to: encoder)
                case .shellStarted(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("shell.started", forKey: .type)
                    try it.encode(to: encoder)
                case .shellFinished(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("shell.finished", forKey: .type)
                    try it.encode(to: encoder)
                case .pluginError(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("plugin.error", forKey: .type)
                    try it.encode(to: encoder)
                case .hookCompleted(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("hook.completed", forKey: .type)
                    try it.encode(to: encoder)
                case .mcpElicitationRequested(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("mcp.elicitation.requested", forKey: .type)
                    try it.encode(to: encoder)
                case .mcpElicitationResolved(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("mcp.elicitation.resolved", forKey: .type)
                    try it.encode(to: encoder)
                case .childSpawned(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("child.spawned", forKey: .type)
                    try it.encode(to: encoder)
                case .agentQueued(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("agent.queued", forKey: .type)
                    try it.encode(to: encoder)
                case .agentEnded(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("agent.ended", forKey: .type)
                    try it.encode(to: encoder)
                case .contextEdit(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("context.edit", forKey: .type)
                    try it.encode(to: encoder)
                case .turnFinished(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("turn.finished", forKey: .type)
                    try it.encode(to: encoder)
                case .commandReaped(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("command.reaped", forKey: .type)
                    try it.encode(to: encoder)
                case .commandInvoked(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("command.invoked", forKey: .type)
                    try it.encode(to: encoder)
                case .commandFinished(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("command.finished", forKey: .type)
                    try it.encode(to: encoder)
                case .approvalRequested(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("approval.requested", forKey: .type)
                    try it.encode(to: encoder)
                case .approvalResolved(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("approval.resolved", forKey: .type)
                    try it.encode(to: encoder)
                case .permissionReviewed(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("permission.reviewed", forKey: .type)
                    try it.encode(to: encoder)
                case .permissionRequested(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("permission.requested", forKey: .type)
                    try it.encode(to: encoder)
                case .permissionResolved(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("permission.resolved", forKey: .type)
                    try it.encode(to: encoder)
                case .permissionRemembered(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("permission.remembered", forKey: .type)
                    try it.encode(to: encoder)
                case .permissionForgotten(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("permission.forgotten", forKey: .type)
                    try it.encode(to: encoder)
                case .permissionModeChanged(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("permission.mode_changed", forKey: .type)
                    try it.encode(to: encoder)
                case .budgetChanged(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("budget.changed", forKey: .type)
                    try it.encode(to: encoder)
                case .grantRequested(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("grant.requested", forKey: .type)
                    try it.encode(to: encoder)
                case .grantResolved(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("grant.resolved", forKey: .type)
                    try it.encode(to: encoder)
                case .grantForgotten(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("grant.forgotten", forKey: .type)
                    try it.encode(to: encoder)
                case .questionRequested(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("question.requested", forKey: .type)
                    try it.encode(to: encoder)
                case .questionResolved(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("question.resolved", forKey: .type)
                    try it.encode(to: encoder)
                case .sessionWarning(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("session.warning", forKey: .type)
                    try it.encode(to: encoder)
                case .sessionNotice(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("session.notice", forKey: .type)
                    try it.encode(to: encoder)
                case .runResult(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("run.result", forKey: .type)
                    try it.encode(to: encoder)
                case .runStarted(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("run.started", forKey: .type)
                    try it.encode(to: encoder)
                case .runEnded(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("run.ended", forKey: .type)
                    try it.encode(to: encoder)
                case .pluginEvent(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("plugin.event", forKey: .type)
                    try it.encode(to: encoder)
                case .steeringRequeued(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("steering.requeued", forKey: .type)
                    try it.encode(to: encoder)
                case .modelDelta(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("model.delta", forKey: .type)
                    try it.encode(to: encoder)
                case .toolOutput(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("tool.output", forKey: .type)
                    try it.encode(to: encoder)
                case .shellOutput(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("shell.output", forKey: .type)
                    try it.encode(to: encoder)
                case .sessionProgress(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("session.progress", forKey: .type)
                    try it.encode(to: encoder)
                case .queueChanged(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("queue.changed", forKey: .type)
                    try it.encode(to: encoder)
                case .sessionAttention(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("session.attention", forKey: .type)
                    try it.encode(to: encoder)
                case .newer(let it):
                    try it.encode(to: encoder)
                }
            }
        }

        public init(
            seq: Swift.UInt64? = nil,
            ts: Swift.String? = nil,
            content: Content
        ) {
            self.seq = seq
            self.ts = ts
            self.content = content
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case seq
            case ts
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            seq = try box.decodeIfPresent(Swift.UInt64.self, forKey: .seq)
            ts = try box.decodeIfPresent(Swift.String.self, forKey: .ts)
            content = try Content(from: decoder)
        }

        public func encode(to encoder: any Encoder) throws {
            try content.encode(to: encoder)
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(seq, forKey: .seq)
            try box.encodeIfPresent(ts, forKey: .ts)
        }
    }

    /// Lines of a text file, or of a change to one, that a person selected and sends with a
    /// message. The session puts them after the text of the message.
    public struct Excerpt: Codable, Hashable, Sendable {
        /// The number of the first line, from 1.
        public var first: Swift.UInt64
        public var last: Swift.UInt64
        /// Whether a change removed them, so that the file does not have them.
        public var old: Swift.Bool
        /// The file, inside the folder the session works in.
        public var path: Swift.String
        /// The lines as the person saw them. The session opens the file only to tell the model
        /// if it has other ones there by now.
        public var text: Swift.String

        public init(
            first: Swift.UInt64,
            last: Swift.UInt64,
            old: Swift.Bool = false,
            path: Swift.String,
            text: Swift.String
        ) {
            self.first = first
            self.last = last
            self.old = old
            self.path = path
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case first
            case last
            case old
            case path
            case text
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            first = try box.decode(Swift.UInt64.self, forKey: .first)
            last = try box.decode(Swift.UInt64.self, forKey: .last)
            old = try box.decodeIfPresent(Swift.Bool.self, forKey: .old) ?? false
            path = try box.decode(Swift.String.self, forKey: .path)
            text = try box.decode(Swift.String.self, forKey: .text)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(first, forKey: .first)
            try box.encode(last, forKey: .last)
            if old != false { try box.encode(old, forKey: .old) }
            try box.encode(path, forKey: .path)
            try box.encode(text, forKey: .text)
        }
    }

    /// What a session is written down as.
    public enum ExportFormat: RawRepresentable, Codable, Hashable, Sendable {
        /// The conversation, for reading.
        case markdown
        /// The session's log, one event on each line.
        case json
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "markdown": self = .markdown
            case "json": self = .json
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .markdown: "markdown"
            case .json: "json"
            case .newer(let word): word
            }
        }
    }

    /// Write a session down in a new file that only the owner can read. Secrets that Servo knows
    /// are taken out. Others can still be in it, which the app has to say.
    public struct ExportSession: Codable, Hashable, Sendable {
        public var format: Servo.ExportFormat
        public var id: Servo.SessionId
        /// The file, absolute, which must not exist. Left out, it is named after the title, in the
        /// exports of Servo's home.
        public var out: Swift.String?
        /// Whether Markdown has what the model thought. The log always has it.
        public var thinking: Swift.Bool

        public init(
            format: Servo.ExportFormat = Servo.ExportFormat.markdown,
            id: Servo.SessionId,
            out: Swift.String? = nil,
            thinking: Swift.Bool = false
        ) {
            self.format = format
            self.id = id
            self.out = out
            self.thinking = thinking
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case format
            case id
            case out
            case thinking
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            format = try box.decodeIfPresent(Servo.ExportFormat.self, forKey: .format) ?? Servo.ExportFormat.markdown
            id = try box.decode(Servo.SessionId.self, forKey: .id)
            out = try box.decodeIfPresent(Swift.String.self, forKey: .out)
            thinking = try box.decodeIfPresent(Swift.Bool.self, forKey: .thinking) ?? false
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if format != Servo.ExportFormat.markdown { try box.encode(format, forKey: .format) }
            try box.encode(id, forKey: .id)
            try box.encodeIfPresent(out, forKey: .out)
            if thinking != false { try box.encode(thinking, forKey: .thinking) }
        }
    }

    /// What to do about the failure that `Block::text` has.
    public struct FailureBlock: Codable, Hashable, Sendable {
        /// What went wrong with the model, in the words of `error_kind` in `model.error`:
        /// `invalid_key`, `quota`, `rate_limit`, `overloaded`, `connect`, `context_length`,
        /// `no_model`, and others. Absent when it was not the model that failed.
        public var cause: Servo.ErrorKind?
        public var hint: Swift.String?
        public var model: Swift.String?
        /// The provider and the model that it is about.
        public var provider: Swift.String?
        /// Whether the same message can go through when it is sent again as it is.
        public var retryable: Swift.Bool

        public init(
            cause: Servo.ErrorKind? = nil,
            hint: Swift.String? = nil,
            model: Swift.String? = nil,
            provider: Swift.String? = nil,
            retryable: Swift.Bool = false
        ) {
            self.cause = cause
            self.hint = hint
            self.model = model
            self.provider = provider
            self.retryable = retryable
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case cause
            case hint
            case model
            case provider
            case retryable
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            cause = try box.decodeIfPresent(Servo.ErrorKind.self, forKey: .cause)
            hint = try box.decodeIfPresent(Swift.String.self, forKey: .hint)
            model = try box.decodeIfPresent(Swift.String.self, forKey: .model)
            provider = try box.decodeIfPresent(Swift.String.self, forKey: .provider)
            retryable = try box.decodeIfPresent(Swift.Bool.self, forKey: .retryable) ?? false
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(cause, forKey: .cause)
            try box.encodeIfPresent(hint, forKey: .hint)
            try box.encodeIfPresent(model, forKey: .model)
            try box.encodeIfPresent(provider, forKey: .provider)
            if retryable != false { try box.encode(retryable, forKey: .retryable) }
        }
    }

    /// What is in a file, when an app can show it.
    public struct FileContent: Codable, Hashable, Sendable {
        public var bytes: Swift.UInt64
        /// Base64 of a `ContentKind::Picture`.
        public var dataB64: Swift.String?
        public var kind: Servo.ContentKind
        /// How many lines the text has.
        public var lines: Swift.UInt64?
        /// Such as `image/png`, for a `ContentKind::Picture`.
        public var mediaType: Swift.String?
        /// The hash of its bytes in lower-case hex, for a text or a picture.
        public var sha256: Swift.String?
        /// All of it, for a `ContentKind::Text`.
        public var text: Swift.String?

        public init(
            bytes: Swift.UInt64,
            dataB64: Swift.String? = nil,
            kind: Servo.ContentKind,
            lines: Swift.UInt64? = nil,
            mediaType: Swift.String? = nil,
            sha256: Swift.String? = nil,
            text: Swift.String? = nil
        ) {
            self.bytes = bytes
            self.dataB64 = dataB64
            self.kind = kind
            self.lines = lines
            self.mediaType = mediaType
            self.sha256 = sha256
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case bytes
            case dataB64 = "data_b64"
            case kind
            case lines
            case mediaType = "media_type"
            case sha256
            case text
        }
    }

    /// How one file differs.
    public enum FileDiff: Codable, Hashable, Sendable {
        /// By these lines. None when only its name or its permissions changed.
        case hunks(Hunks)
        /// It has no lines to compare.
        case binary
        /// Its [filter](ChangedFile::filtered) is not run.
        case filtered
        /// It is longer than `MOST_BYTES`, or more than `MOST_LINES` of it changed.
        case tooLarge
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        /// By these lines. None when only its name or its permissions changed.
        public struct Hunks: Codable, Hashable, Sendable {
            public var hunks: [Servo.Hunk]

            public init(
                hunks: [Servo.Hunk]
            ) {
                self.hunks = hunks
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case hunks
            }
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case kind
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            switch try box.decode(Swift.String.self, forKey: .kind) {
            case "hunks": self = .hunks(try Hunks(from: decoder))
            case "binary": self = .binary
            case "filtered": self = .filtered
            case "too_large": self = .tooLarge
            default: self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .hunks(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("hunks", forKey: .kind)
                try it.encode(to: encoder)
            case .binary:
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("binary", forKey: .kind)
            case .filtered:
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("filtered", forKey: .kind)
            case .tooLarge:
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("too_large", forKey: .kind)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    public struct FileEntry: Codable, Hashable, Sendable {
        /// How large a file is.
        public var bytes: Swift.UInt64?
        /// Whether it is one of those that Servo keeps from being read.
        public var denied: Swift.Bool
        /// Whether git ignores it.
        public var ignored: Swift.Bool
        public var kind: Servo.EntryKind
        public var name: Swift.String

        public init(
            bytes: Swift.UInt64? = nil,
            denied: Swift.Bool = false,
            ignored: Swift.Bool = false,
            kind: Servo.EntryKind,
            name: Swift.String
        ) {
            self.bytes = bytes
            self.denied = denied
            self.ignored = ignored
            self.kind = kind
            self.name = name
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case bytes
            case denied
            case ignored
            case kind
            case name
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            bytes = try box.decodeIfPresent(Swift.UInt64.self, forKey: .bytes)
            denied = try box.decodeIfPresent(Swift.Bool.self, forKey: .denied) ?? false
            ignored = try box.decodeIfPresent(Swift.Bool.self, forKey: .ignored) ?? false
            kind = try box.decode(Servo.EntryKind.self, forKey: .kind)
            name = try box.decode(Swift.String.self, forKey: .name)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(bytes, forKey: .bytes)
            if denied != false { try box.encode(denied, forKey: .denied) }
            if ignored != false { try box.encode(ignored, forKey: .ignored) }
            try box.encode(kind, forKey: .kind)
            try box.encode(name, forKey: .name)
        }
    }

    /// What is in a folder: folders first, and at most 1,000 in one answer.
    public struct FileList: Codable, Hashable, Sendable {
        public var entries: [Servo.FileEntry]
        /// Whether others come after these.
        public var more: Swift.Bool

        public init(
            entries: [Servo.FileEntry],
            more: Swift.Bool = false
        ) {
            self.entries = entries
            self.more = more
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case entries
            case more
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            entries = try box.decode([Servo.FileEntry].self, forKey: .entries)
            more = try box.decodeIfPresent(Swift.Bool.self, forKey: .more) ?? false
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(entries, forKey: .entries)
            if more != false { try box.encode(more, forKey: .more) }
        }
    }

    /// These of the watched files and folders changed.
    public struct FilesChanged: Codable, Hashable, Sendable {
        public var paths: [Swift.String]
        public var root: Swift.String

        public init(
            paths: [Swift.String],
            root: Swift.String
        ) {
            self.paths = paths
            self.root = root
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case paths
            case root
        }
    }

    /// Show a form that a slash command needs filled in, and answer with what the person made
    /// of it.
    public struct FillIn: Codable, Hashable, Sendable {
        public var form: Servo.InputForm

        public init(
            form: Servo.InputForm
        ) {
            self.form = form
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case form
        }
    }

    /// Put `text` in the field the person types in, as if they had typed it, unless something is
    /// in it. It comes once the command has succeeded.
    public struct FillPrompt: Codable, Hashable, Sendable {
        public var text: Swift.String

        public init(
            text: Swift.String
        ) {
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case text
        }
    }

    /// What the person made of an `InputForm`.
    public struct FilledInputs: Codable, Hashable, Sendable {
        /// Whether they sent it. They backed out otherwise, and `values` is how far they were.
        public var sent: Swift.Bool
        /// The values of each input that has any, by its name.
        public var values: [Swift.String: [Swift.String]]

        public init(
            sent: Swift.Bool,
            values: [Swift.String: [Swift.String]] = [:]
        ) {
            self.sent = sent
            self.values = values
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case sent
            case values
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            sent = try box.decode(Swift.Bool.self, forKey: .sent)
            values = try box.decodeIfPresent([Swift.String: [Swift.String]].self, forKey: .values) ?? [:]
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(sent, forKey: .sent)
            if values != [:] { try box.encode(values, forKey: .values) }
        }
    }

    /// Find files and folders of a project by their names.
    public struct FindFiles: Codable, Hashable, Sendable {
        /// As `ListFiles::root`.
        public var root: Swift.String
        public var text: Swift.String

        public init(
            root: Swift.String,
            text: Swift.String
        ) {
            self.root = root
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case root
            case text
        }
    }

    /// Look for text in everything behind the rows of a browser.
    public struct FindInPage: Codable, Hashable, Sendable {
        public var pageId: Swift.UInt64
        public var text: Swift.String

        public init(
            pageId: Swift.UInt64,
            text: Swift.String
        ) {
            self.pageId = pageId
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case pageId = "page_id"
            case text
        }
    }

    /// Look for text in everything behind the rows, whatever its case.
    public struct FindRecords: Codable, Hashable, Sendable {
        public var inspect: Swift.String
        public var text: Swift.String

        public init(
            inspect: Swift.String,
            text: Swift.String
        ) {
            self.inspect = inspect
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case inspect
            case text
        }
    }

    /// Why the model stopped. Providers report reasons servo does not enumerate, so
    /// this is an open string rather than an enum that would reject them.
    public struct FinishReason: RawRepresentable, Codable, Hashable, Sendable {
        public var rawValue: Swift.String

        public init(rawValue: Swift.String) {
            self.rawValue = rawValue
        }
    }

    /// Folders, without hidden ones and without any file.
    public struct FolderList: Codable, Hashable, Sendable {
        public var folders: [Servo.ListedFolder]
        /// Whether there are more than the 1,000 that are listed.
        public var more: Swift.Bool

        public init(
            folders: [Servo.ListedFolder],
            more: Swift.Bool = false
        ) {
            self.folders = folders
            self.more = more
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case folders
            case more
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            folders = try box.decode([Servo.ListedFolder].self, forKey: .folders)
            more = try box.decodeIfPresent(Swift.Bool.self, forKey: .more) ?? false
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(folders, forKey: .folders)
            if more != false { try box.encode(more, forKey: .more) }
        }
    }

    /// A folder that the calls about files take from here on.
    public struct FolderRoot: Codable, Hashable, Sendable {
        /// The folder as it really is, with every link followed.
        public var root: Swift.String

        public init(
            root: Swift.String
        ) {
            self.root = root
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case root
        }
    }

    /// What came of `TrustFolder`.
    public struct FolderTrust: Codable, Hashable, Sendable {
        /// What the owner has to be asked. Without it a session can be opened there.
        public var needs: Servo.TrustNeed?

        public init(
            needs: Servo.TrustNeed? = nil
        ) {
            self.needs = needs
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case needs
        }
    }

    /// What came of asking for a fork.
    public enum ForkAnswer: Codable, Hashable, Sendable {
        case made(Servo.NewFork)
        /// Nothing was made. The files are not those of that turn, so the person chooses, and the
        /// app asks again with `files`.
        case choose(Servo.ForkStart)
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        private enum CodingKeys: Swift.String, CodingKey {
            case kind
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            switch try box.decode(Swift.String.self, forKey: .kind) {
            case "made": self = .made(try Servo.NewFork(from: decoder))
            case "choose": self = .choose(try Servo.ForkStart(from: decoder))
            default: self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .made(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("made", forKey: .kind)
                try it.encode(to: encoder)
            case .choose(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("choose", forKey: .kind)
                try it.encode(to: encoder)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// What is new in a fork that has a worktree of its own, for a person to look at before it
    /// is taken.
    public struct ForkChanges: Codable, Hashable, Sendable {
        /// The branch it works on.
        public var branch: Swift.String
        /// What still runs in either session and may be writing files, as a sentence.
        public var busy: Swift.String?
        /// What differs from what the fork started with, or from what was taken last. Empty when
        /// nothing is new.
        public var files: [Servo.ChangedFile]
        /// What changed and is never taken: submodules, and files that configure Servo.
        public var leftOut: [Swift.String]
        /// The files that do not fit what is in `to` now. With any, nothing can be taken.
        public var misfits: [Swift.String]
        /// What a take is told that the person saw. Only whoever made it knows what it means.
        public var seen: Swift.String
        /// The fork.
        public var session: Servo.SessionId
        /// The checkout it was forked from, which the changes go into.
        public var to: Swift.String

        public init(
            branch: Swift.String,
            busy: Swift.String? = nil,
            files: [Servo.ChangedFile],
            leftOut: [Swift.String],
            misfits: [Swift.String],
            seen: Swift.String,
            session: Servo.SessionId,
            to: Swift.String
        ) {
            self.branch = branch
            self.busy = busy
            self.files = files
            self.leftOut = leftOut
            self.misfits = misfits
            self.seen = seen
            self.session = session
            self.to = to
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case branch
            case busy
            case files
            case leftOut = "left_out"
            case misfits
            case seen
            case session
            case to
        }
    }

    /// Which files a fork starts with.
    public enum ForkFiles: RawRepresentable, Codable, Hashable, Sendable {
        /// As they were at the end of the turn it is forked at.
        case turn
        /// As they are now.
        case now
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "turn": self = .turn
            case "now": self = .now
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .turn: "turn"
            case .now: "now"
            case .newer(let word): word
            }
        }
    }

    /// Copy a session up to a turn that finished into a new one, with a worktree of its own where
    /// there can be one.
    public struct ForkSession: Codable, Hashable, Sendable {
        /// Which files it starts with, once the person has chosen.
        public var files: Servo.ForkFiles?
        /// Work in the same folder, and make no worktree.
        public var here: Swift.Bool
        public var id: Servo.SessionId
        /// The turn it ends on, counted from 1. Left out, it is the latest that finished.
        public var turn: Swift.Int?

        public init(
            files: Servo.ForkFiles? = nil,
            here: Swift.Bool = false,
            id: Servo.SessionId,
            turn: Swift.Int? = nil
        ) {
            self.files = files
            self.here = here
            self.id = id
            self.turn = turn
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case files
            case here
            case id
            case turn
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            files = try box.decodeIfPresent(Servo.ForkFiles.self, forKey: .files)
            here = try box.decodeIfPresent(Swift.Bool.self, forKey: .here) ?? false
            id = try box.decode(Servo.SessionId.self, forKey: .id)
            turn = try box.decodeIfPresent(Swift.Int.self, forKey: .turn)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(files, forKey: .files)
            if here != false { try box.encode(here, forKey: .here) }
            try box.encode(id, forKey: .id)
            try box.encodeIfPresent(turn, forKey: .turn)
        }
    }

    /// What a person chooses between when a session went on after the turn it is forked at.
    public struct ForkStart: Codable, Hashable, Sendable {
        /// The files that are not as that turn left them. With none, and `unknown` absent, there
        /// is nothing to choose.
        public var changed: [Servo.ChangedFile]
        /// The turn the fork ends on, counted from 1.
        public var turn: Swift.Int
        /// Why the files as that turn left them are not known, as the end of a sentence. The
        /// fork can then only start with the files as they are now.
        public var unknown: Swift.String?

        public init(
            changed: [Servo.ChangedFile],
            turn: Swift.Int,
            unknown: Swift.String? = nil
        ) {
            self.changed = changed
            self.turn = turn
            self.unknown = unknown
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case changed
            case turn
            case unknown
        }
    }

    /// What became of the changes of a fork, for the log of that fork.
    public enum ForkTake: Codable, Hashable, Sendable {
        /// They were brought into the files the fork was made from, as `fork.taken` says.
        case taken(Taken)
        /// The take of `snapshot` was reversed, as `fork.untaken` says.
        case untaken(Untaken)
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        /// They were brought into the files the fork was made from, as `fork.taken` says.
        public struct Taken: Codable, Hashable, Sendable {
            public var files: [Swift.String]
            public var snapshot: Swift.String
            public var to: Swift.String

            public init(
                files: [Swift.String],
                snapshot: Swift.String,
                to: Swift.String
            ) {
                self.files = files
                self.snapshot = snapshot
                self.to = to
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case files
                case snapshot
                case to
            }
        }

        /// The take of `snapshot` was reversed, as `fork.untaken` says.
        public struct Untaken: Codable, Hashable, Sendable {
            public var snapshot: Swift.String

            public init(
                snapshot: Swift.String
            ) {
                self.snapshot = snapshot
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case snapshot
            }
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case kind
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            switch try box.decode(Swift.String.self, forKey: .kind) {
            case "taken": self = .taken(try Taken(from: decoder))
            case "untaken": self = .untaken(try Untaken(from: decoder))
            default: self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .taken(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("taken", forKey: .kind)
                try it.encode(to: encoder)
            case .untaken(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("untaken", forKey: .kind)
                try it.encode(to: encoder)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// The files that were taken from a fork, or put back.
    public struct ForkTaken: Codable, Hashable, Sendable {
        /// The branch of the fork.
        public var branch: Swift.String
        public var files: [Swift.String]
        /// What else the person should know, such as what was left out.
        public var notes: [Swift.String]
        /// The checkout they are in, or were.
        public var to: Swift.String

        public init(
            branch: Swift.String,
            files: [Swift.String],
            notes: [Swift.String] = [],
            to: Swift.String
        ) {
            self.branch = branch
            self.files = files
            self.notes = notes
            self.to = to
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case branch
            case files
            case notes
            case to
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            branch = try box.decode(Swift.String.self, forKey: .branch)
            files = try box.decode([Swift.String].self, forKey: .files)
            notes = try box.decodeIfPresent([Swift.String].self, forKey: .notes) ?? []
            to = try box.decode(Swift.String.self, forKey: .to)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(branch, forKey: .branch)
            try box.encode(files, forKey: .files)
            if notes != [] { try box.encode(notes, forKey: .notes) }
            try box.encode(to, forKey: .to)
        }
    }

    /// Where a fork works, and what its files started as.
    public struct ForkWorkspace: Codable, Hashable, Sendable {
        /// The source's `HEAD`, when `start` is a commit Servo made of the changes that were not
        /// committed there. Absent when the branch started at `HEAD`.
        public var base: Swift.String?
        /// The branch of that worktree.
        public var branch: Swift.String?
        /// Which files it started with.
        public var files: Servo.ForkedFiles
        /// The folder its source worked in, absolute.
        public var source: Swift.String
        /// The commit that branch started at.
        public var start: Swift.String?
        /// The root of the git worktree that was made for it, absolute. The session itself
        /// can work in a folder below it.
        public var worktree: Swift.String?

        public init(
            base: Swift.String? = nil,
            branch: Swift.String? = nil,
            files: Servo.ForkedFiles,
            source: Swift.String,
            start: Swift.String? = nil,
            worktree: Swift.String? = nil
        ) {
            self.base = base
            self.branch = branch
            self.files = files
            self.source = source
            self.start = start
            self.worktree = worktree
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case base
            case branch
            case files
            case source
            case start
            case worktree
        }
    }

    /// Which files a fork started with.
    public enum ForkedFiles: RawRepresentable, Codable, Hashable, Sendable {
        /// A copy of its source's as the turn it was forked at left them.
        case turn
        /// A copy of its source's as they were when the fork was made.
        case now
        /// None of its own: it works in its source's folder.
        case here
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "turn": self = .turn
            case "now": self = .now
            case "here": self = .here
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .turn: "turn"
            case .now: "now"
            case .here: "here"
            case .newer(let word): word
            }
        }
    }

    /// Where a fork was cut from: the session it copied and the turn it ends on.
    ///
    /// The fork holds its own copy of everything before the cut, so this is lineage
    /// to show a person, not a reference a resume follows: a fork whose source is
    /// gone still resumes.
    public struct ForkedFrom: Codable, Hashable, Sendable {
        /// The `seq` of the last record copied from the source.
        public var seq: Swift.UInt64
        /// The session the fork was copied from.
        public var sessionId: Servo.SessionId
        /// The turn the fork ends on, counted from 1 in the source's log.
        public var turn: Swift.Int
        /// Where the fork works and what its files started as. Absent for a fork made
        /// before Servo recorded it, and for an agent that began as a copy of its parent.
        public var workspace: Servo.ForkWorkspace?

        public init(
            seq: Swift.UInt64,
            sessionId: Servo.SessionId,
            turn: Swift.Int,
            workspace: Servo.ForkWorkspace? = nil
        ) {
            self.seq = seq
            self.sessionId = sessionId
            self.turn = turn
            self.workspace = workspace
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case seq
            case sessionId = "session_id"
            case turn
            case workspace
        }
    }

    /// What one form of a slash command does. See `CommandActivity`.
    public struct FormActivity: Codable, Hashable, Sendable {
        /// The first word of its arguments: `kill`.
        public var form: Swift.String
        /// What it does. `{}` stands for the words after the form.
        public var text: Swift.String

        public init(
            form: Swift.String,
            text: Swift.String
        ) {
            self.form = form
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case form
            case text
        }
    }

    /// One of several lines to type in.
    public struct FormField: Codable, Hashable, Sendable {
        /// What could be typed, shown while it is empty.
        public var example: Swift.String
        /// What there is to know of it, while the person is on it.
        public var hint: Swift.String
        public var name: Swift.String
        /// Whether something has to be typed, which it says while it is empty.
        public var needed: Swift.Bool
        /// What it holds to begin with.
        public var text: Swift.String

        public init(
            example: Swift.String = "",
            hint: Swift.String = "",
            name: Swift.String,
            needed: Swift.Bool = false,
            text: Swift.String = ""
        ) {
            self.example = example
            self.hint = hint
            self.name = name
            self.needed = needed
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case example
            case hint
            case name
            case needed
            case text
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            example = try box.decodeIfPresent(Swift.String.self, forKey: .example) ?? ""
            hint = try box.decodeIfPresent(Swift.String.self, forKey: .hint) ?? ""
            name = try box.decode(Swift.String.self, forKey: .name)
            needed = try box.decodeIfPresent(Swift.Bool.self, forKey: .needed) ?? false
            text = try box.decodeIfPresent(Swift.String.self, forKey: .text) ?? ""
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if example != "" { try box.encode(example, forKey: .example) }
            if hint != "" { try box.encode(hint, forKey: .hint) }
            try box.encode(name, forKey: .name)
            if needed != false { try box.encode(needed, forKey: .needed) }
            if text != "" { try box.encode(text, forKey: .text) }
        }
    }

    /// One input of an `InputForm`.
    ///
    /// Every text of it may come from a file, so a frontend makes it safe to show.
    public struct FormInput: Codable, Hashable, Sendable {
        /// One line on what it is.
        public var about: Swift.String
        /// What it is when it is left empty, for the person to see.
        public var `default`: Swift.String?
        public var name: Swift.String
        /// Whether it can be left empty.
        public var optional: Swift.Bool
        /// What it has already. Only one of [several](InputTakes::Several) has more than one.
        public var values: [Swift.String]
        /// What is wrong with `values`.
        public var wrong: Swift.String?
        /// What it is, with what only that has.
        public var content: Content

        public enum Content: Codable, Hashable, Sendable {
            case text
            case number
            /// The path of a file, which may have an `@` before it.
            case file
            /// One of these words.
            case choice(Choice)
            /// Any number of texts.
            case several
            /// A form that is newer than this app, as it was sent.
            case newer(JSONValue)

            /// One of these words.
            public struct Choice: Codable, Hashable, Sendable {
                public var choices: [Swift.String]

                public init(
                    choices: [Swift.String]
                ) {
                    self.choices = choices
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case choices
                }
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case takes
            }

            public init(from decoder: any Decoder) throws {
                let box = try decoder.container(keyedBy: CodingKeys.self)
                switch try box.decode(Swift.String.self, forKey: .takes) {
                case "text": self = .text
                case "number": self = .number
                case "file": self = .file
                case "choice": self = .choice(try Choice(from: decoder))
                case "several": self = .several
                default: self = .newer(try JSONValue(from: decoder))
                }
            }

            public func encode(to encoder: any Encoder) throws {
                switch self {
                case .text:
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("text", forKey: .takes)
                case .number:
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("number", forKey: .takes)
                case .file:
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("file", forKey: .takes)
                case .choice(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("choice", forKey: .takes)
                    try it.encode(to: encoder)
                case .several:
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("several", forKey: .takes)
                case .newer(let it):
                    try it.encode(to: encoder)
                }
            }
        }

        public init(
            about: Swift.String = "",
            `default`: Swift.String? = nil,
            name: Swift.String,
            optional: Swift.Bool = false,
            values: [Swift.String] = [],
            wrong: Swift.String? = nil,
            content: Content
        ) {
            self.about = about
            self.default = `default`
            self.name = name
            self.optional = optional
            self.values = values
            self.wrong = wrong
            self.content = content
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case about
            case `default`
            case name
            case optional
            case values
            case wrong
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            about = try box.decodeIfPresent(Swift.String.self, forKey: .about) ?? ""
            `default` = try box.decodeIfPresent(Swift.String.self, forKey: .`default`)
            name = try box.decode(Swift.String.self, forKey: .name)
            optional = try box.decodeIfPresent(Swift.Bool.self, forKey: .optional) ?? false
            values = try box.decodeIfPresent([Swift.String].self, forKey: .values) ?? []
            wrong = try box.decodeIfPresent(Swift.String.self, forKey: .wrong)
            content = try Content(from: decoder)
        }

        public func encode(to encoder: any Encoder) throws {
            try content.encode(to: encoder)
            var box = encoder.container(keyedBy: CodingKeys.self)
            if about != "" { try box.encode(about, forKey: .about) }
            try box.encodeIfPresent(`default`, forKey: .`default`)
            try box.encode(name, forKey: .name)
            if optional != false { try box.encode(optional, forKey: .optional) }
            if values != [] { try box.encode(values, forKey: .values) }
            try box.encodeIfPresent(wrong, forKey: .wrong)
        }
    }

    /// One thing to pick.
    public struct FormItem: Codable, Hashable, Sendable {
        /// What it is called for short, such as `#312`.
        public var name: Servo.BrowserCell
        /// What else there is to know, at the end of its line where there is room.
        public var note: Swift.String
        public var picked: Swift.Bool
        public var text: Swift.String

        public init(
            name: Servo.BrowserCell,
            note: Swift.String = "",
            picked: Swift.Bool = false,
            text: Swift.String
        ) {
            self.name = name
            self.note = note
            self.picked = picked
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case name
            case note
            case picked
            case text
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            name = try box.decode(Servo.BrowserCell.self, forKey: .name)
            note = try box.decodeIfPresent(Swift.String.self, forKey: .note) ?? ""
            picked = try box.decodeIfPresent(Swift.Bool.self, forKey: .picked) ?? false
            text = try box.decode(Swift.String.self, forKey: .text)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(name, forKey: .name)
            if note != "" { try box.encode(note, forKey: .note) }
            if picked != false { try box.encode(picked, forKey: .picked) }
            try box.encode(text, forKey: .text)
        }
    }

    /// One value of a setting that has several.
    public struct FormLevel: Codable, Hashable, Sendable {
        /// What is said after that while the switches at `while_on` are on.
        public var also: Swift.String
        public var label: Swift.String
        /// What it means.
        public var note: Swift.String
        public var tone: Servo.Role
        public var whileOn: [Swift.Int]

        public init(
            also: Swift.String = "",
            label: Swift.String,
            note: Swift.String,
            tone: Servo.Role,
            whileOn: [Swift.Int] = []
        ) {
            self.also = also
            self.label = label
            self.note = note
            self.tone = tone
            self.whileOn = whileOn
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case also
            case label
            case note
            case tone
            case whileOn = "while_on"
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            also = try box.decodeIfPresent(Swift.String.self, forKey: .also) ?? ""
            label = try box.decode(Swift.String.self, forKey: .label)
            note = try box.decode(Swift.String.self, forKey: .note)
            tone = try box.decode(Servo.Role.self, forKey: .tone)
            whileOn = try box.decodeIfPresent([Swift.Int].self, forKey: .whileOn) ?? []
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if also != "" { try box.encode(also, forKey: .also) }
            try box.encode(label, forKey: .label)
            try box.encode(note, forKey: .note)
            try box.encode(tone, forKey: .tone)
            if whileOn != [] { try box.encode(whileOn, forKey: .whileOn) }
        }
    }

    /// A setting that is on or off.
    public struct FormSwitch: Codable, Hashable, Sendable {
        public var label: Swift.String
        public var on: Swift.Bool
        /// The switch before it that it is part of, by its place. It does nothing while that
        /// one is off.
        public var under: Swift.Int?

        public init(
            label: Swift.String,
            on: Swift.Bool = false,
            under: Swift.Int? = nil
        ) {
            self.label = label
            self.on = on
            self.under = under
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case label
            case on
            case under
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            label = try box.decode(Swift.String.self, forKey: .label)
            on = try box.decodeIfPresent(Swift.Bool.self, forKey: .on) ?? false
            under = try box.decodeIfPresent(Swift.Int.self, forKey: .under)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(label, forKey: .label)
            if on != false { try box.encode(on, forKey: .on) }
            try box.encodeIfPresent(under, forKey: .under)
        }
    }

    /// Paths, from the root of the project on, the best match first.
    public struct FoundFiles: Codable, Hashable, Sendable {
        /// At most 100, each folder with a `/` at its end. What is hidden or ignored is not
        /// among them, and in a very large project not every file is looked at.
        public var paths: [Swift.String]

        public init(
            paths: [Swift.String]
        ) {
            self.paths = paths
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case paths
        }
    }

    /// What a line that was found is.
    public enum FoundKind: RawRepresentable, Codable, Hashable, Sendable {
        /// The title of the session.
        case title
        /// What the owner typed, or the task an agent was given.
        case prompt
        /// What the model said.
        case reply
        /// A command, or its description.
        case command
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "title": self = .title
            case "prompt": self = .prompt
            case "reply": self = .reply
            case "command": self = .command
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .title: "title"
            case .prompt: "prompt"
            case .reply: "reply"
            case .command: "command"
            case .newer(let word): word
            }
        }
    }

    /// A line of a session that matches.
    public struct FoundLine: Codable, Hashable, Sendable {
        /// When it was said, as RFC 3339 UTC.
        public var at: Swift.String
        public var kind: Servo.FoundKind
        /// The number of its event in the log of `session`. It is 0 for a title.
        public var seq: Swift.UInt64
        /// The session that it was said in, which is an agent's when an agent said it.
        public var session: Servo.SessionId
        /// The words around the match, on one line. They hold no secret that is known, and
        /// nothing a terminal would act on.
        public var text: Swift.String

        public init(
            at: Swift.String,
            kind: Servo.FoundKind,
            seq: Swift.UInt64,
            session: Servo.SessionId,
            text: Swift.String
        ) {
            self.at = at
            self.kind = kind
            self.seq = seq
            self.session = session
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case at
            case kind
            case seq
            case session
            case text
        }
    }

    /// A session in which something matches.
    public struct FoundRow: Codable, Hashable, Sendable {
        /// The title when that matches, then the newest lines first, at most three.
        public var matches: [Servo.FoundLine]
        /// How many more lines match.
        public var more: Swift.Int
        public var session: Servo.SessionRow

        public init(
            matches: [Servo.FoundLine],
            more: Swift.Int,
            session: Servo.SessionRow
        ) {
            self.matches = matches
            self.more = more
            self.session = session
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case matches
            case more
            case session
        }
    }

    /// The rows that say it, in ascending order.
    public struct FoundRows: Codable, Hashable, Sendable {
        public var rows: [Swift.Int]

        public init(
            rows: [Swift.Int]
        ) {
            self.rows = rows
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case rows
        }
    }

    public struct FoundSessions: Codable, Hashable, Sendable {
        /// Whether another search ended it, so that there can be more.
        public var cut: Swift.Bool
        /// The last used first.
        public var sessions: [Servo.FoundRow]
        /// The sessions that could not be read.
        public var skipped: [Servo.Skipped]

        public init(
            cut: Swift.Bool = false,
            sessions: [Servo.FoundRow],
            skipped: [Servo.Skipped] = []
        ) {
            self.cut = cut
            self.sessions = sessions
            self.skipped = skipped
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case cut
            case sessions
            case skipped
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            cut = try box.decodeIfPresent(Swift.Bool.self, forKey: .cut) ?? false
            sessions = try box.decode([Servo.FoundRow].self, forKey: .sessions)
            skipped = try box.decodeIfPresent([Servo.Skipped].self, forKey: .skipped) ?? []
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if cut != false { try box.encode(cut, forKey: .cut) }
            try box.encode(sessions, forKey: .sessions)
            if skipped != [] { try box.encode(skipped, forKey: .skipped) }
        }
    }

    public struct FunctionDefinition: Codable, Hashable, Sendable {
        public var description: Swift.String
        public var name: Swift.String
        /// A JSON Schema object.
        public var parameters: JSONValue

        public init(
            description: Swift.String,
            name: Swift.String,
            parameters: JSONValue
        ) {
            self.description = description
            self.name = name
            self.parameters = parameters
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case description
            case name
            case parameters
        }
    }

    /// What the owner enters on GitHub, and where.
    public struct GitHubCode: Codable, Hashable, Sendable {
        public var code: Swift.String
        /// For how many seconds it is good.
        public var expiresIn: Swift.UInt64
        /// The page of GitHub that takes it, for the app to open.
        public var url: Swift.String

        public init(
            code: Swift.String,
            expiresIn: Swift.UInt64,
            url: Swift.String
        ) {
            self.code = code
            self.expiresIn = expiresIn
            self.url = url
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case code
            case expiresIn = "expires_in"
            case url
        }
    }

    /// Why nobody is signed in after a `SignInToGitHub`.
    public enum GitHubSignInProblem: RawRepresentable, Codable, Hashable, Sendable {
        case unreachable
        /// The code was not entered in time.
        case expired
        /// The owner said no on GitHub.
        case denied
        /// The sign-in could not be put in the keychain. The `reason` has more.
        case notKept
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "unreachable": self = .unreachable
            case "expired": self = .expired
            case "denied": self = .denied
            case "not_kept": self = .notKept
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .unreachable: "unreachable"
            case .expired: "expired"
            case .denied: "denied"
            case .notKept: "not_kept"
            case .newer(let word): word
            }
        }
    }

    /// A sign-in is over: `login` is signed in, or it `failed`.
    public struct GitHubSignedIn: Codable, Hashable, Sendable {
        public var failed: Servo.GitHubSignInProblem?
        public var login: Swift.String?
        /// What went wrong, in words.
        public var reason: Swift.String?

        public init(
            failed: Servo.GitHubSignInProblem? = nil,
            login: Swift.String? = nil,
            reason: Swift.String? = nil
        ) {
            self.failed = failed
            self.login = login
            self.reason = reason
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case failed
            case login
            case reason
        }
    }

    /// How Servo stands with GitHub.
    public struct GitHubStanding: Codable, Hashable, Sendable {
        /// Where the owner picks the private repositories that Servo's sign-in may reach.
        public var chooseUrl: Swift.String
        /// The name of the account, when it is known.
        public var login: Swift.String?
        public var via: Servo.GitHubVia

        public init(
            chooseUrl: Swift.String,
            login: Swift.String? = nil,
            via: Servo.GitHubVia
        ) {
            self.chooseUrl = chooseUrl
            self.login = login
            self.via = via
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case chooseUrl = "choose_url"
            case login
            case via
        }
    }

    /// Whose login is used for `github.com`.
    public enum GitHubVia: RawRepresentable, Codable, Hashable, Sendable {
        case none
        /// The sign-in that Servo keeps.
        case servo
        /// The one of the `gh` program.
        case gh
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "none": self = .none
            case "servo": self = .servo
            case "gh": self = .gh
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .none: "none"
            case .servo: "servo"
            case .gh: "gh"
            case .newer(let word): word
            }
        }
    }

    /// How an issue or a pull request stands on GitHub.
    public enum GithubState: RawRepresentable, Codable, Hashable, Sendable {
        case open
        case merged
        /// A pull request that is not ready for review.
        case draft
        /// A pull request that was closed and not merged.
        case closed
        /// An issue that was closed because it is done.
        case completed
        /// An issue that was closed for another reason.
        case notPlanned
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "open": self = .open
            case "merged": self = .merged
            case "draft": self = .draft
            case "closed": self = .closed
            case "completed": self = .completed
            case "not_planned": self = .notPlanned
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .open: "open"
            case .merged: "merged"
            case .draft: "draft"
            case .closed: "closed"
            case .completed: "completed"
            case .notPlanned: "not_planned"
            case .newer(let word): word
            }
        }
    }

    /// Give the session `servers` in place of those that a client gave it before. They are in use
    /// once no turn runs, and stay when the client leaves, except for those on this machine's
    /// loopback.
    public struct GiveServers: Codable, Hashable, Sendable {
        public var servers: [Servo.GivenServer]

        public init(
            servers: [Servo.GivenServer]
        ) {
            self.servers = servers
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case servers
        }
    }

    /// An MCP server that a client knows and the session has for as long as its host runs. It is
    /// the owner's, and in no config.
    public struct GivenServer: Codable, Hashable, Sendable {
        /// What the client calls it. The session makes a name for its command from that.
        public var name: Swift.String
        /// What it is, with what only that has.
        public var content: Content

        public enum Content: Codable, Hashable, Sendable {
            /// A program that speaks on its standard input and output.
            case stdio(Stdio)
            case http(Http)
            case sse(Sse)
            /// A form that is newer than this app, as it was sent.
            case newer(JSONValue)

            /// A program that speaks on its standard input and output.
            public struct Stdio: Codable, Hashable, Sendable {
                public var args: [Swift.String]
                public var command: Swift.String
                public var env: [Swift.String: Swift.String]

                public init(
                    args: [Swift.String] = [],
                    command: Swift.String,
                    env: [Swift.String: Swift.String] = [:]
                ) {
                    self.args = args
                    self.command = command
                    self.env = env
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case args
                    case command
                    case env
                }

                public init(from decoder: any Decoder) throws {
                    let box = try decoder.container(keyedBy: CodingKeys.self)
                    args = try box.decodeIfPresent([Swift.String].self, forKey: .args) ?? []
                    command = try box.decode(Swift.String.self, forKey: .command)
                    env = try box.decodeIfPresent([Swift.String: Swift.String].self, forKey: .env) ?? [:]
                }

                public func encode(to encoder: any Encoder) throws {
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    if args != [] { try box.encode(args, forKey: .args) }
                    try box.encode(command, forKey: .command)
                    if env != [:] { try box.encode(env, forKey: .env) }
                }
            }

            public struct Http: Codable, Hashable, Sendable {
                public var headers: [Swift.String: Swift.String]
                public var url: Swift.String

                public init(
                    headers: [Swift.String: Swift.String] = [:],
                    url: Swift.String
                ) {
                    self.headers = headers
                    self.url = url
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case headers
                    case url
                }

                public init(from decoder: any Decoder) throws {
                    let box = try decoder.container(keyedBy: CodingKeys.self)
                    headers = try box.decodeIfPresent([Swift.String: Swift.String].self, forKey: .headers) ?? [:]
                    url = try box.decode(Swift.String.self, forKey: .url)
                }

                public func encode(to encoder: any Encoder) throws {
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    if headers != [:] { try box.encode(headers, forKey: .headers) }
                    try box.encode(url, forKey: .url)
                }
            }

            public struct Sse: Codable, Hashable, Sendable {
                public var headers: [Swift.String: Swift.String]
                public var url: Swift.String

                public init(
                    headers: [Swift.String: Swift.String] = [:],
                    url: Swift.String
                ) {
                    self.headers = headers
                    self.url = url
                }

                private enum CodingKeys: Swift.String, CodingKey {
                    case headers
                    case url
                }

                public init(from decoder: any Decoder) throws {
                    let box = try decoder.container(keyedBy: CodingKeys.self)
                    headers = try box.decodeIfPresent([Swift.String: Swift.String].self, forKey: .headers) ?? [:]
                    url = try box.decode(Swift.String.self, forKey: .url)
                }

                public func encode(to encoder: any Encoder) throws {
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    if headers != [:] { try box.encode(headers, forKey: .headers) }
                    try box.encode(url, forKey: .url)
                }
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case transport
            }

            public init(from decoder: any Decoder) throws {
                let box = try decoder.container(keyedBy: CodingKeys.self)
                switch try box.decode(Swift.String.self, forKey: .transport) {
                case "stdio": self = .stdio(try Stdio(from: decoder))
                case "http": self = .http(try Http(from: decoder))
                case "sse": self = .sse(try Sse(from: decoder))
                default: self = .newer(try JSONValue(from: decoder))
                }
            }

            public func encode(to encoder: any Encoder) throws {
                switch self {
                case .stdio(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("stdio", forKey: .transport)
                    try it.encode(to: encoder)
                case .http(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("http", forKey: .transport)
                    try it.encode(to: encoder)
                case .sse(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode("sse", forKey: .transport)
                    try it.encode(to: encoder)
                case .newer(let it):
                    try it.encode(to: encoder)
                }
            }
        }

        public init(
            name: Swift.String,
            content: Content
        ) {
            self.name = name
            self.content = content
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case name
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            name = try box.decode(Swift.String.self, forKey: .name)
            content = try Content(from: decoder)
        }

        public func encode(to encoder: any Encoder) throws {
            try content.encode(to: encoder)
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(name, forKey: .name)
        }
    }

    /// How a glob stands to one item of a permission question.
    public struct GlobCheck: Codable, Hashable, Sendable {
        /// Whether the item would run without a question once the glob is allowed. A glob that
        /// does not cover it can still be remembered, for other commands.
        public var covers: Swift.Bool
        /// Why it is not a glob that an answer takes.
        public var problem: Swift.String?

        public init(
            covers: Swift.Bool,
            problem: Swift.String? = nil
        ) {
            self.covers = covers
            self.problem = problem
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case covers
            case problem
        }
    }

    /// What a `BlockKind::Grant` asks for.
    public struct GrantBlock: Codable, Hashable, Sendable {
        public var agent: Servo.AskingAgent?
        /// Absent while it waits, and when it was dropped with its turn.
        public var answer: Servo.GrantDecision?
        public var by: Servo.ApprovalBy?
        public var callId: Servo.CallId?
        public var grantId: Servo.GrantId
        public var request: Servo.GrantRequest

        public init(
            agent: Servo.AskingAgent? = nil,
            answer: Servo.GrantDecision? = nil,
            by: Servo.ApprovalBy? = nil,
            callId: Servo.CallId? = nil,
            grantId: Servo.GrantId,
            request: Servo.GrantRequest
        ) {
            self.agent = agent
            self.answer = answer
            self.by = by
            self.callId = callId
            self.grantId = grantId
            self.request = request
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case agent
            case answer
            case by
            case callId = "call_id"
            case grantId = "grant_id"
            case request
        }
    }

    /// What the owner answered about a grant request.
    public enum GrantDecision: RawRepresentable, Codable, Hashable, Sendable {
        /// No.
        case deny
        /// Yes, for this one use.
        case once
        /// Yes, for this session.
        case session
        /// Yes, and kept for this project.
        case project
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "deny": self = .deny
            case "once": self = .once
            case "session": self = .session
            case "project": self = .project
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .deny: "deny"
            case .once: "once"
            case .session: "session"
            case .project: "project"
            case .newer(let word): word
            }
        }
    }

    /// Identifies one grant request, so an answer applies to that request and no
    /// other.
    public struct GrantId: RawRepresentable, Codable, Hashable, Sendable {
        public var rawValue: Swift.String

        public init(rawValue: Swift.String) {
            self.rawValue = rawValue
        }
    }

    /// What the owner is asked to grant.
    public enum GrantRequest: Codable, Hashable, Sendable {
        /// This job may listen on these ports of this computer.
        case listen(Listen)
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        /// This job may listen on these ports of this computer.
        public struct Listen: Codable, Hashable, Sendable {
            /// The job's command, as it is shown to the owner, already redacted.
            public var command: Swift.String
            /// The ports the job named, in order.
            public var ports: [Swift.Int]

            public init(
                command: Swift.String,
                ports: [Swift.Int]
            ) {
                self.command = command
                self.ports = ports
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case command
                case ports
            }
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case type
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            switch try box.decode(Swift.String.self, forKey: .type) {
            case "listen": self = .listen(try Listen(from: decoder))
            default: self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .listen(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("listen", forKey: .type)
                try it.encode(to: encoder)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// What confines the session's commands, and who approves an exception.
    public struct GuardState: Codable, Hashable, Sendable {
        public var approvals: Servo.ApprovalReport?
        public var sandbox: Servo.SandboxPosture?

        public init(
            approvals: Servo.ApprovalReport? = nil,
            sandbox: Servo.SandboxPosture? = nil
        ) {
            self.approvals = approvals
            self.sandbox = sandbox
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case approvals
            case sandbox
        }
    }

    /// The first call of an app. Nothing else is answered before it.
    public struct Hello: Codable, Hashable, Sendable {
        public var client: Servo.App
        /// Whether the person who uses it is at this machine, so that its microphone is theirs.
        public var localVoice: Swift.Bool
        /// The `PROTOCOL` the app speaks.
        public var `protocol`: Swift.Int

        public init(
            client: Servo.App,
            localVoice: Swift.Bool = false,
            `protocol`: Swift.Int
        ) {
            self.client = client
            self.localVoice = localVoice
            self.protocol = `protocol`
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case client
            case localVoice = "local_voice"
            case `protocol`
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            client = try box.decode(Servo.App.self, forKey: .client)
            localVoice = try box.decodeIfPresent(Swift.Bool.self, forKey: .localVoice) ?? false
            `protocol` = try box.decode(Swift.Int.self, forKey: .`protocol`)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(client, forKey: .client)
            if localVoice != false { try box.encode(localVoice, forKey: .localVoice) }
            try box.encode(`protocol`, forKey: .`protocol`)
        }
    }

    /// One thing in a `HelpSection`.
    public struct HelpEntry: Codable, Hashable, Sendable {
        /// What is known of it, each as a label and what it says: `Model`, `openai/gpt-5`.
        public var facts: [[Swift.String]]
        /// What choosing it writes in the prompt, for the person to finish and send.
        public var insert: Swift.String
        public var name: Swift.String
        /// One line on what it is for.
        public var summary: Swift.String
        /// The Markdown it consists of, such as the instructions of an agent.
        public var text: Swift.String

        public init(
            facts: [[Swift.String]] = [],
            insert: Swift.String = "",
            name: Swift.String,
            summary: Swift.String,
            text: Swift.String = ""
        ) {
            self.facts = facts
            self.insert = insert
            self.name = name
            self.summary = summary
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case facts
            case insert
            case name
            case summary
            case text
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            facts = try box.decodeIfPresent([[Swift.String]].self, forKey: .facts) ?? []
            insert = try box.decodeIfPresent(Swift.String.self, forKey: .insert) ?? ""
            name = try box.decode(Swift.String.self, forKey: .name)
            summary = try box.decode(Swift.String.self, forKey: .summary)
            text = try box.decodeIfPresent(Swift.String.self, forKey: .text) ?? ""
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if facts != [] { try box.encode(facts, forKey: .facts) }
            if insert != "" { try box.encode(insert, forKey: .insert) }
            try box.encode(name, forKey: .name)
            try box.encode(summary, forKey: .summary)
            if text != "" { try box.encode(text, forKey: .text) }
        }
    }

    /// A named list that a command adds to `/help`. See `SlashCommand::help_section`.
    ///
    /// Every text of it may come from a file, so a frontend makes it safe to show.
    public struct HelpSection: Codable, Hashable, Sendable {
        /// A sentence or two on what they are and how to use one.
        public var about: Swift.String
        /// Markdown shown when there are no entries: how to set the first one up.
        public var empty: Swift.String
        public var entries: [Servo.HelpEntry]
        /// What the entries are, capitalised and plural: `Agents`.
        public var name: Swift.String

        public init(
            about: Swift.String,
            empty: Swift.String = "",
            entries: [Servo.HelpEntry] = [],
            name: Swift.String
        ) {
            self.about = about
            self.empty = empty
            self.entries = entries
            self.name = name
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case about
            case empty
            case entries
            case name
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            about = try box.decode(Swift.String.self, forKey: .about)
            empty = try box.decodeIfPresent(Swift.String.self, forKey: .empty) ?? ""
            entries = try box.decodeIfPresent([Servo.HelpEntry].self, forKey: .entries) ?? []
            name = try box.decode(Swift.String.self, forKey: .name)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(about, forKey: .about)
            if empty != "" { try box.encode(empty, forKey: .empty) }
            if entries != [] { try box.encode(entries, forKey: .entries) }
            try box.encode(name, forKey: .name)
        }
    }

    /// What a command is for, which is what `/help` groups it by.
    public enum HelpTopic: RawRepresentable, Codable, Hashable, Sendable {
        /// Starting, finding, naming, and leaving sessions.
        case sessions
        /// The conversation the person is in.
        case conversation
        /// The model, its provider, and its settings.
        case model
        /// The files of the checkout, and git.
        case files
        /// Agents, jobs, and whatever else goes on while the person does something else.
        case background
        /// What may run, and what it can reach.
        case permissions
        /// Settings, colours, keys, plugins, and Servo itself.
        case setup
        /// None of these, including a topic from a newer peer.
        case other
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "sessions": self = .sessions
            case "conversation": self = .conversation
            case "model": self = .model
            case "files": self = .files
            case "background": self = .background
            case "permissions": self = .permissions
            case "setup": self = .setup
            case "other": self = .other
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .sessions: "sessions"
            case .conversation: "conversation"
            case .model: "model"
            case .files: "files"
            case .background: "background"
            case .permissions: "permissions"
            case .setup: "setup"
            case .other: "other"
            case .newer(let word): word
            }
        }
    }

    /// Read the page before one the client has.
    public struct History: Codable, Hashable, Sendable {
        /// The `seq` the page ends just before.
        public var before: Swift.UInt64
        public var limit: Swift.Int?

        public init(
            before: Swift.UInt64,
            limit: Swift.Int? = nil
        ) {
            self.before = before
            self.limit = limit
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case before
            case limit
        }
    }

    /// Some consecutive committed events, cut where no call is still open.
    public struct HistoryPage: Codable, Hashable, Sendable {
        /// The events, oldest first.
        public var events: [Servo.Event]
        /// Whether the log holds events before these.
        public var more: Swift.Bool

        public init(
            events: [Servo.Event],
            more: Swift.Bool
        ) {
            self.events = events
            self.more = more
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case events
            case more
        }
    }

    /// The process that has a session.
    public struct Holder: Codable, Hashable, Sendable {
        /// Nothing when it has not said which it is.
        public var pid: Swift.Int?

        public init(
            pid: Swift.Int? = nil
        ) {
            self.pid = pid
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case pid
        }
    }

    /// The text of a `BlockKind::Hook`.
    public struct HookBlock: Codable, Hashable, Sendable {
        public var message: Swift.String
        /// What a person knows it by, such as the name of its script.
        public var name: Swift.String
        /// The point it ran at. At `pre_turn_end`, it kept the turn going.
        public var point: Servo.HookPoint

        public init(
            message: Swift.String,
            name: Swift.String,
            point: Servo.HookPoint
        ) {
            self.message = message
            self.name = name
            self.point = point
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case message
            case name
            case point
        }
    }

    /// The points a session offers a plugin a hook at.
    ///
    /// The order is the order a session reaches them in: session boundaries first
    /// and last, turn and tool points inside a turn, and the operation points where
    /// the operation happens. `SessionStart` and `SessionEnd` happen once per
    /// session; every other point happens when its operation does, which can be once
    /// per session, once per turn, or once per call.
    public enum HookPoint: RawRepresentable, Codable, Hashable, Sendable {
        /// Before the session's first turn.
        case sessionStart
        /// After the last one, however the session ended.
        case sessionEnd
        /// The turn's record is open and its user message is about to be committed.
        case turnStart
        /// The input about to be committed as the turn's `user.message` or `outside.message`.
        case userMessage
        /// The request about to be encoded and sent.
        case modelRequest
        /// The reply that came back, before its tool calls run.
        case modelResponse
        /// A `bash` call that is about to run.
        case toolBefore
        /// The output of a `bash` call that ran.
        case toolAfter
        /// A headless session is starting without a person to ask.
        case headless
        /// Instructions were loaded for the model.
        case instructionsLoaded
        /// The model has finished its answer and nothing waits to be read, so the turn is
        /// about to end.
        case preTurnEnd
        /// A turn ended, however it ended.
        case turnEnd
        /// A running turn was interrupted.
        case interrupt
        /// A compaction is about to summarize the transcript.
        case preCompaction
        /// A compaction committed.
        case postCompaction
        /// An approval request is about to be offered.
        case permissionRequest
        /// A worktree is about to be created.
        case worktreeCreate
        /// A worktree is about to be removed.
        case worktreeRemove
        /// A model switch is about to commit.
        case preModelSwitch
        /// A model switch committed.
        case postModelSwitch
        /// An MCP server asked for elicitation.
        case mcpElicitation
        /// An MCP elicitation was resolved.
        case mcpElicitationResult
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "session_start": self = .sessionStart
            case "session_end": self = .sessionEnd
            case "turn_start": self = .turnStart
            case "user_message": self = .userMessage
            case "model_request": self = .modelRequest
            case "model_response": self = .modelResponse
            case "tool_before": self = .toolBefore
            case "tool_after": self = .toolAfter
            case "headless": self = .headless
            case "instructions_loaded": self = .instructionsLoaded
            case "pre_turn_end": self = .preTurnEnd
            case "turn_end": self = .turnEnd
            case "interrupt": self = .interrupt
            case "pre_compaction": self = .preCompaction
            case "post_compaction": self = .postCompaction
            case "permission_request": self = .permissionRequest
            case "worktree_create": self = .worktreeCreate
            case "worktree_remove": self = .worktreeRemove
            case "pre_model_switch": self = .preModelSwitch
            case "post_model_switch": self = .postModelSwitch
            case "mcp_elicitation": self = .mcpElicitation
            case "mcp_elicitation_result": self = .mcpElicitationResult
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .sessionStart: "session_start"
            case .sessionEnd: "session_end"
            case .turnStart: "turn_start"
            case .userMessage: "user_message"
            case .modelRequest: "model_request"
            case .modelResponse: "model_response"
            case .toolBefore: "tool_before"
            case .toolAfter: "tool_after"
            case .headless: "headless"
            case .instructionsLoaded: "instructions_loaded"
            case .preTurnEnd: "pre_turn_end"
            case .turnEnd: "turn_end"
            case .interrupt: "interrupt"
            case .preCompaction: "pre_compaction"
            case .postCompaction: "post_compaction"
            case .permissionRequest: "permission_request"
            case .worktreeCreate: "worktree_create"
            case .worktreeRemove: "worktree_remove"
            case .preModelSwitch: "pre_model_switch"
            case .postModelSwitch: "post_model_switch"
            case .mcpElicitation: "mcp_elicitation"
            case .mcpElicitationResult: "mcp_elicitation_result"
            case .newer(let word): word
            }
        }
    }

    /// One host and port a network allow or deny rule names.
    public struct HostPort: Codable, Hashable, Sendable {
        /// Lower-case hostname or IP literal. A leading `*.` matches subdomains.
        public var host: Swift.String
        /// Destination port; absent means every port.
        public var port: Swift.Int?

        public init(
            host: Swift.String,
            port: Swift.Int? = nil
        ) {
            self.host = host
            self.port = port
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case host
            case port
        }
    }

    /// Lines that changed close to each other, with a few that did not around them.
    public struct Hunk: Codable, Hashable, Sendable {
        /// The number of its first line in the newer file.
        public var after: Swift.UInt64
        /// The number of its first line in the older file, counted from one.
        public var before: Swift.UInt64
        public var lines: [Servo.DiffLine]
        /// The line the change is under, such as the head of a function. Empty when there is
        /// none.
        public var under: Swift.String

        public init(
            after: Swift.UInt64,
            before: Swift.UInt64,
            lines: [Servo.DiffLine],
            under: Swift.String = ""
        ) {
            self.after = after
            self.before = before
            self.lines = lines
            self.under = under
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case after
            case before
            case lines
            case under
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            after = try box.decode(Swift.UInt64.self, forKey: .after)
            before = try box.decode(Swift.UInt64.self, forKey: .before)
            lines = try box.decode([Servo.DiffLine].self, forKey: .lines)
            under = try box.decodeIfPresent(Swift.String.self, forKey: .under) ?? ""
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(after, forKey: .after)
            try box.encode(before, forKey: .before)
            try box.encode(lines, forKey: .lines)
            if under != "" { try box.encode(under, forKey: .under) }
        }
    }

    /// What the person is asked to fill in, all of it at once.
    public struct InputForm: Codable, Hashable, Sendable {
        public var inputs: [Servo.FormInput]
        /// What kind of thing takes the inputs, capitalised and plural: `Workflows`.
        public var kind: Swift.String
        /// Which of them it is, as a person reads it.
        public var title: Swift.String

        public init(
            inputs: [Servo.FormInput],
            kind: Swift.String,
            title: Swift.String
        ) {
            self.inputs = inputs
            self.kind = kind
            self.title = title
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case inputs
            case kind
            case title
        }
    }

    /// Download what voice input needs. The answer comes once it is there, and `VoiceProgress`
    /// on the way.
    public struct InstallVoice: Codable, Hashable, Sendable {

        public init() {}
    }

    /// Stop the turn or command that is running. An idle session is unchanged.
    public struct Interrupt: Codable, Hashable, Sendable {
        /// Whether every background job is stopped too.
        public var jobs: Swift.Bool

        public init(
            jobs: Swift.Bool = false
        ) {
            self.jobs = jobs
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case jobs
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            jobs = try box.decodeIfPresent(Swift.Bool.self, forKey: .jobs) ?? false
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if jobs != false { try box.encode(jobs, forKey: .jobs) }
        }
    }

    /// Identifies one plugin command invocation. It is minted per invocation, so
    /// two calls of the same command stay apart in the log.
    public struct InvocationId: RawRepresentable, Codable, Hashable, Sendable {
        public var rawValue: Swift.String

        public init(rawValue: Swift.String) {
            self.rawValue = rawValue
        }
    }

    /// Keep the files of a session and its agents from every cleanup, or stop that.
    public struct KeepSession: Codable, Hashable, Sendable {
        public var id: Servo.SessionId
        public var kept: Swift.Bool

        public init(
            id: Servo.SessionId,
            kept: Swift.Bool
        ) {
            self.id = id
            self.kept = kept
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case id
            case kept
        }
    }

    /// A worktree of a deleted session that a `worktree_remove` hook kept.
    public struct Kept: Codable, Hashable, Sendable {
        /// Where the worktree is.
        public var place: Swift.String
        /// Why the hook blocked its removal.
        public var reason: Swift.String

        public init(
            place: Swift.String,
            reason: Swift.String
        ) {
            self.place = place
            self.reason = reason
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case place
            case reason
        }
    }

    /// How the terminal names the keys it teaches.
    public enum KeyNames: RawRepresentable, Codable, Hashable, Sendable {
        /// The way the keyboards of the platform have it: symbols on a Mac, else words.
        case auto
        /// Modifiers as Apple's symbols, such as `⌃O`. A key held with Shift stays in words.
        case symbols
        /// Modifiers in words, such as `Ctrl+Shift+Up`.
        case words
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "auto": self = .auto
            case "symbols": self = .symbols
            case "words": self = .words
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .auto: "auto"
            case .symbols: "symbols"
            case .words: "words"
            case .newer(let word): word
            }
        }
    }

    /// Something that the owner of a session should hear of.
    public struct LastEvent: Codable, Hashable, Sendable {
        /// When it happened, as RFC 3339 UTC.
        public var at: Swift.String
        public var kind: Servo.LastEventKind
        public var line: Swift.String

        public init(
            at: Swift.String,
            kind: Servo.LastEventKind,
            line: Swift.String
        ) {
            self.at = at
            self.kind = kind
            self.line = line
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case at
            case kind
            case line
        }
    }

    /// What kind of thing happened.
    public enum LastEventKind: RawRepresentable, Codable, Hashable, Sendable {
        /// What kind of thing happened.
        case needsYou
        /// What kind of thing happened.
        case error
        /// What kind of thing happened.
        case finished
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "needs_you": self = .needsYou
            case "error": self = .error
            case "finished": self = .finished
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .needsYou: "needs_you"
            case .error: "error"
            case .finished: "finished"
            case .newer(let word): word
            }
        }
    }

    /// How many lines a file gained and lost.
    public struct LineCounts: Codable, Hashable, Sendable {
        public var added: Swift.UInt64
        public var removed: Swift.UInt64

        public init(
            added: Swift.UInt64,
            removed: Swift.UInt64
        ) {
            self.added = added
            self.removed = removed
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case added
            case removed
        }
    }

    /// Which lines of a file a message carried, when a person selected them.
    public struct LineRange: Codable, Hashable, Sendable {
        /// Whether the file no longer had them there when the message was sent.
        public var changed: Swift.Bool
        /// The number of the first line, from 1.
        public var first: Swift.UInt64
        public var last: Swift.UInt64
        /// Whether a change removed them.
        public var old: Swift.Bool

        public init(
            changed: Swift.Bool = false,
            first: Swift.UInt64,
            last: Swift.UInt64,
            old: Swift.Bool = false
        ) {
            self.changed = changed
            self.first = first
            self.last = last
            self.old = old
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case changed
            case first
            case last
            case old
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            changed = try box.decodeIfPresent(Swift.Bool.self, forKey: .changed) ?? false
            first = try box.decode(Swift.UInt64.self, forKey: .first)
            last = try box.decode(Swift.UInt64.self, forKey: .last)
            old = try box.decodeIfPresent(Swift.Bool.self, forKey: .old) ?? false
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if changed != false { try box.encode(changed, forKey: .changed) }
            try box.encode(first, forKey: .first)
            try box.encode(last, forKey: .last)
            if old != false { try box.encode(old, forKey: .old) }
        }
    }

    /// Which side of a comparison a line is on.
    public enum LineSide: RawRepresentable, Codable, Hashable, Sendable {
        /// Both, as context.
        case both
        /// Only the older one: the line is gone.
        case before
        /// Only the newer one: the line is new.
        case after
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "both": self = .both
            case "before": self = .before
            case "after": self = .after
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .both: "both"
            case .before: "before"
            case .after: "after"
            case .newer(let word): word
            }
        }
    }

    /// List the definitions that a session would find.
    public struct ListAgents: Codable, Hashable, Sendable {
        /// The folder that the session would be in. Left out, only the owner's are listed.
        public var cwd: Swift.String?

        public init(
            cwd: Swift.String? = nil
        ) {
            self.cwd = cwd
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case cwd
        }
    }

    /// What can be set up: the built-in providers first, then those of the public catalog. It
    /// looks for the servers that run on this machine.
    public struct ListChoices: Codable, Hashable, Sendable {

        public init() {}
    }

    /// List one folder of a project.
    public struct ListFiles: Codable, Hashable, Sendable {
        /// The name that the page before this one ended with.
        public var after: Swift.String?
        /// The folder, from `root` on and with `/` between its names. Empty for `root` itself.
        public var path: Swift.String
        /// A `Workspace::root`, one of its worktrees, or a `FolderRoot::root`.
        public var root: Swift.String

        public init(
            after: Swift.String? = nil,
            path: Swift.String = "",
            root: Swift.String
        ) {
            self.after = after
            self.path = path
            self.root = root
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case after
            case path
            case root
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            after = try box.decodeIfPresent(Swift.String.self, forKey: .after)
            path = try box.decodeIfPresent(Swift.String.self, forKey: .path) ?? ""
            root = try box.decode(Swift.String.self, forKey: .root)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(after, forKey: .after)
            if path != "" { try box.encode(path, forKey: .path) }
            try box.encode(root, forKey: .root)
        }
    }

    /// List the folders in one, for an owner who looks for a project and an app that cannot show
    /// the dialog of the system.
    public struct ListFolders: Codable, Hashable, Sendable {
        /// Left out, the projects and the home folder are listed.
        public var path: Swift.String?

        public init(
            path: Swift.String? = nil
        ) {
            self.path = path
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case path
        }
    }

    /// The models that a new session could ask. For a session that is open, its own
    /// `session.models` also says what a change would cost.
    public struct ListModels: Codable, Hashable, Sendable {
        /// The folder whose project has a say too. Without it only the owner's own config counts.
        public var cwd: Swift.String?
        /// Whether to ask every provider again. Otherwise a list that is kept is enough.
        public var refresh: Swift.Bool

        public init(
            cwd: Swift.String? = nil,
            refresh: Swift.Bool = false
        ) {
            self.cwd = cwd
            self.refresh = refresh
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case cwd
            case refresh
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            cwd = try box.decodeIfPresent(Swift.String.self, forKey: .cwd)
            refresh = try box.decodeIfPresent(Swift.Bool.self, forKey: .refresh) ?? false
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(cwd, forKey: .cwd)
            if refresh != false { try box.encode(refresh, forKey: .refresh) }
        }
    }

    /// The prompts that the owner sent before, from any surface.
    public struct ListPrompts: Codable, Hashable, Sendable {

        public init() {}
    }

    /// Which providers the config names. No key is read, and no provider is asked.
    public struct ListProviders: Codable, Hashable, Sendable {
        /// The folder whose project has a say too. Without it only the owner's own config counts.
        public var cwd: Swift.String?

        public init(
            cwd: Swift.String? = nil
        ) {
            self.cwd = cwd
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case cwd
        }
    }

    /// Find the pull request of each branch of a project.
    public struct ListPulls: Codable, Hashable, Sendable {
        /// As `Workspace::root` has it, or a worktree of one.
        public var root: Swift.String

        public init(
            root: Swift.String
        ) {
            self.root = root
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case root
        }
    }

    /// List the models that could review commands in the permission mode `auto`. It writes
    /// nothing.
    public struct ListReviewers: Codable, Hashable, Sendable {
        /// The first provider, which is not added yet, with the model that new sessions will
        /// start on. The answer then has no choices when there is nothing to choose: the config
        /// says already how commands are allowed, or nothing can review them.
        public var setup: Servo.ProviderSetup?

        public init(
            setup: Servo.ProviderSetup? = nil
        ) {
            self.setup = setup
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case setup
        }
    }

    /// The stored sessions, newest first. An agent's is found through the session that started it.
    public struct ListSessions: Codable, Hashable, Sendable {
        /// Those that come after this one, which is the last of the page before.
        public var after: Servo.SessionId?
        /// The archived ones, in place of the others.
        public var archived: Swift.Bool
        /// Only those of the checkout that this folder is in.
        public var cwd: Swift.String?
        /// How many at most, `LIST_LIMIT` when it is left out.
        public var limit: Swift.Int?

        public init(
            after: Servo.SessionId? = nil,
            archived: Swift.Bool = false,
            cwd: Swift.String? = nil,
            limit: Swift.Int? = nil
        ) {
            self.after = after
            self.archived = archived
            self.cwd = cwd
            self.limit = limit
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case after
            case archived
            case cwd
            case limit
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            after = try box.decodeIfPresent(Servo.SessionId.self, forKey: .after)
            archived = try box.decodeIfPresent(Swift.Bool.self, forKey: .archived) ?? false
            cwd = try box.decodeIfPresent(Swift.String.self, forKey: .cwd)
            limit = try box.decodeIfPresent(Swift.Int.self, forKey: .limit)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(after, forKey: .after)
            if archived != false { try box.encode(archived, forKey: .archived) }
            try box.encodeIfPresent(cwd, forKey: .cwd)
            try box.encodeIfPresent(limit, forKey: .limit)
        }
    }

    /// List every setting, with what it does and what it is set to.
    public struct ListSettings: Codable, Hashable, Sendable {
        /// The folder that they are for. Left out, only the owner's config is read.
        public var cwd: Swift.String?

        public init(
            cwd: Swift.String? = nil
        ) {
            self.cwd = cwd
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case cwd
        }
    }

    /// List the projects that the owner has worked in.
    ///
    /// After this the app hears of each `WorkspacesChanged`.
    public struct ListWorkspaces: Codable, Hashable, Sendable {

        public init() {}
    }

    public struct ListedFolder: Codable, Hashable, Sendable {
        public var path: Swift.String
        /// Whether a git repository starts there.
        public var repository: Swift.Bool

        public init(
            path: Swift.String,
            repository: Swift.Bool = false
        ) {
            self.path = path
            self.repository = repository
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case path
            case repository
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            path = try box.decode(Swift.String.self, forKey: .path)
            repository = try box.decodeIfPresent(Swift.Bool.self, forKey: .repository) ?? false
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(path, forKey: .path)
            if repository != false { try box.encode(repository, forKey: .repository) }
        }
    }

    /// Local ports the owner allowed jobs to listen on.
    public struct LocalPortGrants: Codable, Hashable, Sendable {
        /// Ports allowed for this project, from `grants.json`.
        public var project: [Swift.Int]
        /// Ports allowed for this session, in the order they were given.
        public var session: [Swift.Int]

        public init(
            project: [Swift.Int] = [],
            session: [Swift.Int] = []
        ) {
            self.project = project
            self.session = session
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case project
            case session
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            project = try box.decodeIfPresent([Swift.Int].self, forKey: .project) ?? []
            session = try box.decodeIfPresent([Swift.Int].self, forKey: .session) ?? []
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if project != [] { try box.encode(project, forKey: .project) }
            if session != [] { try box.encode(session, forKey: .session) }
        }
    }

    /// What an empty conversation has behind it.
    public enum Logo: RawRepresentable, Codable, Hashable, Sendable {
        /// The mark, swaying and turning.
        case moving
        /// The mark in one pose.
        case still
        /// Nothing.
        case off
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "moving": self = .moving
            case "still": self = .still
            case "off": self = .off
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .moving: "moving"
            case .still: "still"
            case .off: "off"
            case .newer(let word): word
            }
        }
    }

    /// Make a chat a project: a new folder with a copy of its files, where the session goes on.
    ///
    /// A failure leaves the chat as it was. The owner is asked about trust at the next start only
    /// when the chat has files that trust is about.
    public struct MakeProject: Codable, Hashable, Sendable {
        /// Whether to make it a git repository, which has no commit yet.
        public var git: Swift.Bool
        public var id: Servo.SessionId
        /// What the owner calls the project, when that is not the name of the folder.
        public var name: Swift.String?
        /// The folder to make, which is not there yet.
        public var path: Swift.String

        public init(
            git: Swift.Bool = false,
            id: Servo.SessionId,
            name: Swift.String? = nil,
            path: Swift.String
        ) {
            self.git = git
            self.id = id
            self.name = name
            self.path = path
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case git
            case id
            case name
            case path
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            git = try box.decodeIfPresent(Swift.Bool.self, forKey: .git) ?? false
            id = try box.decode(Servo.SessionId.self, forKey: .id)
            name = try box.decodeIfPresent(Swift.String.self, forKey: .name)
            path = try box.decode(Swift.String.self, forKey: .path)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if git != false { try box.encode(git, forKey: .git) }
            try box.encode(id, forKey: .id)
            try box.encodeIfPresent(name, forKey: .name)
            try box.encode(path, forKey: .path)
        }
    }

    /// How many memories were loaded, saved, changed, and removed. What is left out is 0.
    public struct MemoryCounts: Codable, Hashable, Sendable {
        public var askedToChange: Swift.UInt64
        public var askedToRemove: Swift.UInt64
        /// Those that wait for the owner to approve that they are saved.
        public var askedToSave: Swift.UInt64
        public var changed: Swift.UInt64
        public var loaded: Swift.UInt64
        public var removed: Swift.UInt64
        public var saved: Swift.UInt64

        public init(
            askedToChange: Swift.UInt64 = 0,
            askedToRemove: Swift.UInt64 = 0,
            askedToSave: Swift.UInt64 = 0,
            changed: Swift.UInt64 = 0,
            loaded: Swift.UInt64 = 0,
            removed: Swift.UInt64 = 0,
            saved: Swift.UInt64 = 0
        ) {
            self.askedToChange = askedToChange
            self.askedToRemove = askedToRemove
            self.askedToSave = askedToSave
            self.changed = changed
            self.loaded = loaded
            self.removed = removed
            self.saved = saved
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case askedToChange = "asked_to_change"
            case askedToRemove = "asked_to_remove"
            case askedToSave = "asked_to_save"
            case changed
            case loaded
            case removed
            case saved
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            askedToChange = try box.decodeIfPresent(Swift.UInt64.self, forKey: .askedToChange) ?? 0
            askedToRemove = try box.decodeIfPresent(Swift.UInt64.self, forKey: .askedToRemove) ?? 0
            askedToSave = try box.decodeIfPresent(Swift.UInt64.self, forKey: .askedToSave) ?? 0
            changed = try box.decodeIfPresent(Swift.UInt64.self, forKey: .changed) ?? 0
            loaded = try box.decodeIfPresent(Swift.UInt64.self, forKey: .loaded) ?? 0
            removed = try box.decodeIfPresent(Swift.UInt64.self, forKey: .removed) ?? 0
            saved = try box.decodeIfPresent(Swift.UInt64.self, forKey: .saved) ?? 0
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if askedToChange != 0 { try box.encode(askedToChange, forKey: .askedToChange) }
            if askedToRemove != 0 { try box.encode(askedToRemove, forKey: .askedToRemove) }
            if askedToSave != 0 { try box.encode(askedToSave, forKey: .askedToSave) }
            if changed != 0 { try box.encode(changed, forKey: .changed) }
            if loaded != 0 { try box.encode(loaded, forKey: .loaded) }
            if removed != 0 { try box.encode(removed, forKey: .removed) }
            if saved != 0 { try box.encode(saved, forKey: .saved) }
        }
    }

    /// What became of a memory.
    public enum MemoryDid: RawRepresentable, Codable, Hashable, Sendable {
        case saved
        case changed
        case removed
        /// The model read it.
        case loaded
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "saved": self = .saved
            case "changed": self = .changed
            case "removed": self = .removed
            case "loaded": self = .loaded
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .saved: "saved"
            case .changed: "changed"
            case .removed: "removed"
            case .loaded: "loaded"
            case .newer(let word): word
            }
        }
    }

    /// One thing that a command did to a memory.
    public struct MemoryTouch: Codable, Hashable, Sendable {
        /// The one line that says the fact.
        public var about: Swift.String
        public var did: Servo.MemoryDid
        /// Whether the memory is for every project.
        public var everywhere: Swift.Bool
        public var name: Swift.String
        /// Whether it only waits for the owner's approval.
        public var waits: Swift.Bool

        public init(
            about: Swift.String,
            did: Servo.MemoryDid,
            everywhere: Swift.Bool = false,
            name: Swift.String,
            waits: Swift.Bool = false
        ) {
            self.about = about
            self.did = did
            self.everywhere = everywhere
            self.name = name
            self.waits = waits
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case about
            case did
            case everywhere
            case name
            case waits
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            about = try box.decode(Swift.String.self, forKey: .about)
            did = try box.decode(Servo.MemoryDid.self, forKey: .did)
            everywhere = try box.decodeIfPresent(Swift.Bool.self, forKey: .everywhere) ?? false
            name = try box.decode(Swift.String.self, forKey: .name)
            waits = try box.decodeIfPresent(Swift.Bool.self, forKey: .waits) ?? false
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(about, forKey: .about)
            try box.encode(did, forKey: .did)
            if everywhere != false { try box.encode(everywhere, forKey: .everywhere) }
            try box.encode(name, forKey: .name)
            if waits != false { try box.encode(waits, forKey: .waits) }
        }
    }

    /// What a `NamedFile` is.
    public enum MentionKind: RawRepresentable, Codable, Hashable, Sendable {
        /// What a `NamedFile` is.
        case file
        /// What a `NamedFile` is.
        case resource
        /// What a `NamedFile` is.
        case issue
        /// What a `NamedFile` is.
        case pullRequest
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "file": self = .file
            case "resource": self = .resource
            case "issue": self = .issue
            case "pull_request": self = .pullRequest
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .file: "file"
            case .resource: "resource"
            case .issue: "issue"
            case .pullRequest: "pull_request"
            case .newer(let word): word
            }
        }
    }

    /// Why a session asks another model than before.
    public enum ModelChangeReason: RawRepresentable, Codable, Hashable, Sendable {
        /// The owner chose it. The last such model is the session's main one, which a
        /// resume starts on.
        case owner
        /// The model in use could not be reached.
        case backup
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "owner": self = .owner
            case "backup": self = .backup
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .owner: "owner"
            case .backup: "backup"
            case .newer(let word): word
            }
        }
    }

    /// The models of every provider the config names, as one session sees them.
    public struct ModelOffers: Codable, Hashable, Sendable {
        /// About how many tokens the conversation holds, which another model reads again.
        public var conversationTokens: Swift.UInt64
        /// The model the session asks now, as `provider/model`.
        public var current: Swift.String
        /// The model new sessions start on, when one is set.
        public var `default`: Swift.String?
        public var providers: [Servo.ProviderOffers]
        /// What the model is chosen for, such as `Reviewer`, when it is not to hold the
        /// conversation. It is then only chosen: no effort, and no default to save.
        public var role: Swift.String?

        public init(
            conversationTokens: Swift.UInt64,
            current: Swift.String,
            `default`: Swift.String? = nil,
            providers: [Servo.ProviderOffers],
            role: Swift.String? = nil
        ) {
            self.conversationTokens = conversationTokens
            self.current = current
            self.default = `default`
            self.providers = providers
            self.role = role
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case conversationTokens = "conversation_tokens"
            case current
            case `default`
            case providers
            case role
        }
    }

    /// The model a person chose.
    public struct ModelPick: Codable, Hashable, Sendable {
        /// The effort level, or `None` for the model's own choice.
        public var effort: Swift.String?
        /// As `provider/model`.
        public var model: Swift.String
        /// Whether new sessions start on it too.
        public var saveDefault: Swift.Bool

        public init(
            effort: Swift.String? = nil,
            model: Swift.String,
            saveDefault: Swift.Bool = false
        ) {
            self.effort = effort
            self.model = model
            self.saveDefault = saveDefault
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case effort
            case model
            case saveDefault = "save_default"
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            effort = try box.decodeIfPresent(Swift.String.self, forKey: .effort)
            model = try box.decode(Swift.String.self, forKey: .model)
            saveDefault = try box.decodeIfPresent(Swift.Bool.self, forKey: .saveDefault) ?? false
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(effort, forKey: .effort)
            try box.encode(model, forKey: .model)
            if saveDefault != false { try box.encode(saveDefault, forKey: .saveDefault) }
        }
    }

    /// The model the person chose, or none when they backed out.
    public struct ModelPicked: Codable, Hashable, Sendable {
        public var pick: Servo.ModelPick?

        public init(
            pick: Servo.ModelPick? = nil
        ) {
            self.pick = pick
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case pick
        }
    }

    /// The provider and model a session is asking, as the config names them.
    ///
    /// The pair is what a price table is keyed by, so a plugin that prices a request
    /// looks the table up with exactly these two strings.
    public struct ModelRef: Codable, Hashable, Sendable {
        /// The model id the provider is asked for.
        public var model: Swift.String
        /// The provider id, as `providers.<id>` in the config.
        public var provider: Swift.String

        public init(
            model: Swift.String,
            provider: Swift.String
        ) {
            self.model = model
            self.provider = provider
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case model
            case provider
        }
    }

    /// Which of the configured model roles a child asks, when its spec names no model.
    ///
    /// A role is the config's own: `model.summarizer` is the model for summarizing,
    /// and falls back to the default role when the config does not set one.
    public enum ModelRole: RawRepresentable, Codable, Hashable, Sendable {
        /// The model the spawning session asks.
        case `default`
        /// The `model.summarizer` role.
        case summarizer
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "default": self = .`default`
            case "summarizer": self = .summarizer
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .`default`: "default"
            case .summarizer: "summarizer"
            case .newer(let word): word
            }
        }
    }

    /// What the next turn asks.
    public struct ModelState: Codable, Hashable, Sendable {
        /// The model, as `provider/model`.
        public var name: Swift.String
        public var reasoning: Servo.ReasoningInfo

        public init(
            name: Swift.String,
            reasoning: Servo.ReasoningInfo
        ) {
            self.name = name
            self.reasoning = reasoning
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case name
            case reasoning
        }
    }

    /// A session at one moment, for a surface that joins it.
    ///
    /// Apply `page`, then `waiting` where the page does not already hold them, then
    /// `live`: they are ordinary events, so a surface folds them as it folds the stream.
    public struct Moment: Codable, Hashable, Sendable {
        /// The reply and command output so far that no committed event holds yet, as
        /// broadcast events with their pieces joined. Output keeps only its end.
        public var live: [Servo.Event]
        /// The newest committed events, or those after the asked `seq`.
        public var page: Servo.HistoryPage
        /// The `seq` of the last committed event, which is where to ask from again.
        public var position: Swift.UInt64
        /// Messages sent and not yet read by the model, in the order they will be.
        public var queue: [Servo.QueuedInput]
        /// Messages left unsent when the session was last open, in the order they had.
        public var unsent: [Servo.UnsentInput]
        /// The `approval.requested` and `question.requested` events with no answer yet.
        public var waiting: [Servo.Event]
        /// What there was to say of how the session started, for a client that did not see it start.
        public var warnings: [Servo.Warning]

        public init(
            live: [Servo.Event],
            page: Servo.HistoryPage,
            position: Swift.UInt64,
            queue: [Servo.QueuedInput],
            unsent: [Servo.UnsentInput] = [],
            waiting: [Servo.Event],
            warnings: [Servo.Warning] = []
        ) {
            self.live = live
            self.page = page
            self.position = position
            self.queue = queue
            self.unsent = unsent
            self.waiting = waiting
            self.warnings = warnings
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case live
            case page
            case position
            case queue
            case unsent
            case waiting
            case warnings
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            live = try box.decode([Servo.Event].self, forKey: .live)
            page = try box.decode(Servo.HistoryPage.self, forKey: .page)
            position = try box.decode(Swift.UInt64.self, forKey: .position)
            queue = try box.decode([Servo.QueuedInput].self, forKey: .queue)
            unsent = try box.decodeIfPresent([Servo.UnsentInput].self, forKey: .unsent) ?? []
            waiting = try box.decode([Servo.Event].self, forKey: .waiting)
            warnings = try box.decodeIfPresent([Servo.Warning].self, forKey: .warnings) ?? []
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(live, forKey: .live)
            try box.encode(page, forKey: .page)
            try box.encode(position, forKey: .position)
            try box.encode(queue, forKey: .queue)
            if unsent != [] { try box.encode(unsent, forKey: .unsent) }
            try box.encode(waiting, forKey: .waiting)
            if warnings != [] { try box.encode(warnings, forKey: .warnings) }
        }
    }

    /// The session that took the place of another. Its host is running, and is found as the one
    /// of any session is.
    public struct Moved: Codable, Hashable, Sendable {
        /// The folder it works in. Nothing for one that is not UTF-8.
        public var cwd: Swift.String?
        public var sessionId: Servo.SessionId
        /// What there is to say of how it was opened.
        public var warnings: [Servo.Warning]

        public init(
            cwd: Swift.String? = nil,
            sessionId: Servo.SessionId,
            warnings: [Servo.Warning] = []
        ) {
            self.cwd = cwd
            self.sessionId = sessionId
            self.warnings = warnings
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case cwd
            case sessionId = "session_id"
            case warnings
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            cwd = try box.decodeIfPresent(Swift.String.self, forKey: .cwd)
            sessionId = try box.decode(Servo.SessionId.self, forKey: .sessionId)
            warnings = try box.decodeIfPresent([Servo.Warning].self, forKey: .warnings) ?? []
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(cwd, forKey: .cwd)
            try box.encode(sessionId, forKey: .sessionId)
            if warnings != [] { try box.encode(warnings, forKey: .warnings) }
        }
    }

    /// Identifies a message in the transcript.
    public struct MsgId: RawRepresentable, Codable, Hashable, Sendable {
        public var rawValue: Swift.String

        public init(rawValue: Swift.String) {
            self.rawValue = rawValue
        }
    }

    /// Something that a message names and that was sent with it.
    public struct NamedFile: Codable, Hashable, Sendable {
        public var kind: Servo.MentionKind?
        /// How many lines of it were sent. 0 when only its name was.
        public var lines: Swift.Int
        /// Where it is, or the server and address of a resource, or the `#` and number of an
        /// issue or a pull request.
        public var path: Swift.String
        /// Which lines of a file they are, when a person selected them.
        public var range: Servo.LineRange?
        /// How an issue or a pull request stood when the message was sent.
        public var state: Servo.GithubState?
        public var title: Swift.String?

        public init(
            kind: Servo.MentionKind? = nil,
            lines: Swift.Int = 0,
            path: Swift.String,
            range: Servo.LineRange? = nil,
            state: Servo.GithubState? = nil,
            title: Swift.String? = nil
        ) {
            self.kind = kind
            self.lines = lines
            self.path = path
            self.range = range
            self.state = state
            self.title = title
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case kind
            case lines
            case path
            case range
            case state
            case title
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            kind = try box.decodeIfPresent(Servo.MentionKind.self, forKey: .kind)
            lines = try box.decodeIfPresent(Swift.Int.self, forKey: .lines) ?? 0
            path = try box.decode(Swift.String.self, forKey: .path)
            range = try box.decodeIfPresent(Servo.LineRange.self, forKey: .range)
            state = try box.decodeIfPresent(Servo.GithubState.self, forKey: .state)
            title = try box.decodeIfPresent(Swift.String.self, forKey: .title)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(kind, forKey: .kind)
            if lines != 0 { try box.encode(lines, forKey: .lines) }
            try box.encode(path, forKey: .path)
            try box.encodeIfPresent(range, forKey: .range)
            try box.encodeIfPresent(state, forKey: .state)
            try box.encodeIfPresent(title, forKey: .title)
        }
    }

    /// What has to be settled before a session can be opened.
    public enum Need: Codable, Hashable, Sendable {
        /// Its project is not trusted.
        case trust(Servo.TrustNeed)
        /// No model is configured.
        case provider
        /// Its host is of a Servo that this one cannot talk to.
        case stopOld(Servo.OldHost)
        /// A process that is no host has it, such as `servo run`.
        case locked(Servo.Holder)
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        private enum CodingKeys: Swift.String, CodingKey {
            case kind
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            switch try box.decode(Swift.String.self, forKey: .kind) {
            case "trust": self = .trust(try Servo.TrustNeed(from: decoder))
            case "provider": self = .provider
            case "stop_old": self = .stopOld(try Servo.OldHost(from: decoder))
            case "locked": self = .locked(try Servo.Holder(from: decoder))
            default: self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .trust(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("trust", forKey: .kind)
                try it.encode(to: encoder)
            case .provider:
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("provider", forKey: .kind)
            case .stopOld(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("stop_old", forKey: .kind)
                try it.encode(to: encoder)
            case .locked(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("locked", forKey: .kind)
                try it.encode(to: encoder)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// Network access added to one run.
    public enum NetworkGrant: Codable, Hashable, Sendable {
        /// Every destination.
        case open
        /// These `host:port` destinations, through the egress broker.
        case hosts([Swift.String])
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        private enum CodingKeys: Swift.String, CodingKey {
            case hosts
        }

        public init(from decoder: any Decoder) throws {
            let whole = try decoder.singleValueContainer()
            if let word = try? whole.decode(Swift.String.self) {
                switch word {
                case "open": self = .open
                default: self = .newer(.string(word))
                }
                return
            }
            let box = try decoder.container(keyedBy: CodingKeys.self)
            if box.contains(.hosts) {
                self = .hosts(try box.decode([Swift.String].self, forKey: .hosts))
            } else {
                self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .open:
                var box = encoder.singleValueContainer()
                try box.encode("open")
            case .hosts(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(it, forKey: .hosts)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// How much network a command may use.
    public enum NetworkMode: RawRepresentable, Codable, Hashable, Sendable {
        /// No outbound network at all.
        case off
        /// Only hosts named by the allowlist, reached through the session's loopback
        /// egress broker. Direct egress is denied.
        case allowlist
        /// Outbound network with no host filter. User-level configuration only.
        case open
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "off": self = .off
            case "allowlist": self = .allowlist
            case "open": self = .open
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .off: "off"
            case .allowlist: "allowlist"
            case .open: "open"
            case .newer(let word): word
            }
        }
    }

    /// The network policy a session runs under.
    public struct NetworkPolicy: Codable, Hashable, Sendable {
        /// Hosts allowed in `NetworkMode::Allowlist`.
        public var allow: [Servo.HostPort]
        /// Ports on this computer that commands may connect to. User configuration
        /// only.
        public var connect: [Swift.Int]
        /// Hosts denied before the allowlist is consulted.
        public var deny: [Servo.HostPort]
        /// Ports on this computer that jobs may listen on without asking. User
        /// configuration only.
        public var listen: [Swift.Int]
        /// The chosen mode.
        public var mode: Servo.NetworkMode

        public init(
            allow: [Servo.HostPort] = [],
            connect: [Swift.Int] = [],
            deny: [Servo.HostPort] = [],
            listen: [Swift.Int] = [],
            mode: Servo.NetworkMode = Servo.NetworkMode.off
        ) {
            self.allow = allow
            self.connect = connect
            self.deny = deny
            self.listen = listen
            self.mode = mode
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case allow
            case connect
            case deny
            case listen
            case mode
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            allow = try box.decodeIfPresent([Servo.HostPort].self, forKey: .allow) ?? []
            connect = try box.decodeIfPresent([Swift.Int].self, forKey: .connect) ?? []
            deny = try box.decodeIfPresent([Servo.HostPort].self, forKey: .deny) ?? []
            listen = try box.decodeIfPresent([Swift.Int].self, forKey: .listen) ?? []
            mode = try box.decodeIfPresent(Servo.NetworkMode.self, forKey: .mode) ?? Servo.NetworkMode.off
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if allow != [] { try box.encode(allow, forKey: .allow) }
            if connect != [] { try box.encode(connect, forKey: .connect) }
            if deny != [] { try box.encode(deny, forKey: .deny) }
            if listen != [] { try box.encode(listen, forKey: .listen) }
            if mode != Servo.NetworkMode.off { try box.encode(mode, forKey: .mode) }
        }
    }

    /// A session that was made by forking another.
    public struct NewFork: Codable, Hashable, Sendable {
        public var branch: Swift.String?
        public var files: Servo.ForkedFiles
        public var id: Servo.SessionId
        /// What the person should know, such as why it has no worktree.
        public var notes: [Swift.String]
        /// The turn that it ends on.
        public var turn: Swift.Int
        /// The root of its worktree, unless it works in the folder of its source.
        public var worktree: Swift.String?

        public init(
            branch: Swift.String? = nil,
            files: Servo.ForkedFiles,
            id: Servo.SessionId,
            notes: [Swift.String] = [],
            turn: Swift.Int,
            worktree: Swift.String? = nil
        ) {
            self.branch = branch
            self.files = files
            self.id = id
            self.notes = notes
            self.turn = turn
            self.worktree = worktree
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case branch
            case files
            case id
            case notes
            case turn
            case worktree
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            branch = try box.decodeIfPresent(Swift.String.self, forKey: .branch)
            files = try box.decode(Servo.ForkedFiles.self, forKey: .files)
            id = try box.decode(Servo.SessionId.self, forKey: .id)
            notes = try box.decodeIfPresent([Swift.String].self, forKey: .notes) ?? []
            turn = try box.decode(Swift.Int.self, forKey: .turn)
            worktree = try box.decodeIfPresent(Swift.String.self, forKey: .worktree)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(branch, forKey: .branch)
            try box.encode(files, forKey: .files)
            try box.encode(id, forKey: .id)
            if notes != [] { try box.encode(notes, forKey: .notes) }
            try box.encode(turn, forKey: .turn)
            try box.encodeIfPresent(worktree, forKey: .worktree)
        }
    }

    /// What a command wants a session it asks for to be.
    public struct NewSession: Codable, Hashable, Sendable {
        /// The directory it works in; `None` is the manager's own.
        public var cwd: Swift.String?
        /// Whether it gets a worktree of its own.
        public var worktree: Servo.WorktreeChoice

        public init(
            cwd: Swift.String? = nil,
            worktree: Servo.WorktreeChoice = Servo.WorktreeChoice.auto
        ) {
            self.cwd = cwd
            self.worktree = worktree
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case cwd
            case worktree
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            cwd = try box.decodeIfPresent(Swift.String.self, forKey: .cwd)
            worktree = try box.decodeIfPresent(Servo.WorktreeChoice.self, forKey: .worktree) ?? Servo.WorktreeChoice.auto
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(cwd, forKey: .cwd)
            if worktree != Servo.WorktreeChoice.auto { try box.encode(worktree, forKey: .worktree) }
        }
    }

    /// Why a project's pull requests are not shown.
    public enum NoPulls: RawRepresentable, Codable, Hashable, Sendable {
        /// The `github` plugin is off there.
        case off
        /// The owner has not trusted the project, whose files say which repository is asked.
        case untrusted
        /// It has no repository on GitHub.
        case noRepository
        /// Nobody is signed in to GitHub.
        case signedOut
        /// GitHub does not show the repository to this sign-in, or it is gone.
        case notVisible
        /// Something else, or a reason that this build does not know.
        case failed
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "off": self = .off
            case "untrusted": self = .untrusted
            case "no_repository": self = .noRepository
            case "signed_out": self = .signedOut
            case "not_visible": self = .notVisible
            case "failed": self = .failed
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .off: "off"
            case .untrusted: "untrusted"
            case .noRepository: "no_repository"
            case .signedOut: "signed_out"
            case .notVisible: "not_visible"
            case .failed: "failed"
            case .newer(let word): word
            }
        }
    }

    public enum NoteAbout: RawRepresentable, Codable, Hashable, Sendable {
        case model
        case effort
        case mode
        case name
        case compaction
        /// What the session may cost.
        case budget
        /// The session started to work by itself, such as after a job ended.
        case wake
        /// Anything else, and what this build does not know.
        case other
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "model": self = .model
            case "effort": self = .effort
            case "mode": self = .mode
            case "name": self = .name
            case "compaction": self = .compaction
            case "budget": self = .budget
            case "wake": self = .wake
            case "other": self = .other
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .model: "model"
            case .effort: "effort"
            case .mode: "mode"
            case .name: "name"
            case .compaction: "compaction"
            case .budget: "budget"
            case .wake: "wake"
            case .other: "other"
            case .newer(let word): word
            }
        }
    }

    /// A line about the session itself, which `Block::text` has.
    public struct NoteBlock: Codable, Hashable, Sendable {
        public var about: Servo.NoteAbout
        /// The models that the line names, as `provider/model`.
        public var models: [Swift.String]

        public init(
            about: Servo.NoteAbout,
            models: [Swift.String] = []
        ) {
            self.about = about
            self.models = models
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case about
            case models
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            about = try box.decode(Servo.NoteAbout.self, forKey: .about)
            models = try box.decodeIfPresent([Swift.String].self, forKey: .models) ?? []
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(about, forKey: .about)
            if models != [] { try box.encode(models, forKey: .models) }
        }
    }

    /// What the owner wants to be told of while they look elsewhere, and how.
    public struct Notifications: Codable, Hashable, Sendable {
        /// Whether to tell them that a turn failed or was stopped.
        public var error: Swift.Bool
        /// Whether to tell them that their work is over.
        public var finished: Swift.Bool
        /// How the terminal that shows a session says it.
        public var method: Servo.NotifyMethod
        /// How many seconds work without agents takes before its end is worth telling.
        public var minWorkS: Swift.UInt64
        /// Whether to tell them that something waits for them.
        public var needsYou: Swift.Bool

        public init(
            error: Swift.Bool = true,
            finished: Swift.Bool = true,
            method: Servo.NotifyMethod = Servo.NotifyMethod.auto,
            minWorkS: Swift.UInt64 = 30,
            needsYou: Swift.Bool = true
        ) {
            self.error = error
            self.finished = finished
            self.method = method
            self.minWorkS = minWorkS
            self.needsYou = needsYou
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case error
            case finished
            case method
            case minWorkS = "min_work_s"
            case needsYou = "needs_you"
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            error = try box.decodeIfPresent(Swift.Bool.self, forKey: .error) ?? true
            finished = try box.decodeIfPresent(Swift.Bool.self, forKey: .finished) ?? true
            method = try box.decodeIfPresent(Servo.NotifyMethod.self, forKey: .method) ?? Servo.NotifyMethod.auto
            minWorkS = try box.decodeIfPresent(Swift.UInt64.self, forKey: .minWorkS) ?? 30
            needsYou = try box.decodeIfPresent(Swift.Bool.self, forKey: .needsYou) ?? true
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if error != true { try box.encode(error, forKey: .error) }
            if finished != true { try box.encode(finished, forKey: .finished) }
            if method != Servo.NotifyMethod.auto { try box.encode(method, forKey: .method) }
            if minWorkS != 30 { try box.encode(minWorkS, forKey: .minWorkS) }
            if needsYou != true { try box.encode(needsYou, forKey: .needsYou) }
        }
    }

    /// How a terminal tells its owner about the session it shows.
    public enum NotifyMethod: RawRepresentable, Codable, Hashable, Sendable {
        /// By a notification of the terminal's own where it is known to have them, and
        /// otherwise by its bell.
        case auto
        /// By its bell.
        case bell
        /// By nothing.
        case off
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "auto": self = .auto
            case "bell": self = .bell
            case "off": self = .off
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .auto: "auto"
            case .bell: "bell"
            case .off: "off"
            case .newer(let word): word
            }
        }
    }

    /// What a running session does.
    public struct Now: Codable, Hashable, Sendable {
        /// How many of its agents are at work.
        public var agents: Swift.Int
        /// Whether any of them has it in view.
        public var attended: Swift.Bool
        /// The last thing its owner should hear of.
        public var event: Servo.LastEvent?
        /// What it does or waits for, in a line.
        public var line: Swift.String?
        /// When `state` became what it is, as RFC 3339 UTC.
        public var since: Swift.String
        public var state: Servo.RunState
        /// How many surfaces show it.
        public var surfaces: Swift.Int

        public init(
            agents: Swift.Int,
            attended: Swift.Bool,
            event: Servo.LastEvent? = nil,
            line: Swift.String? = nil,
            since: Swift.String,
            state: Servo.RunState,
            surfaces: Swift.Int
        ) {
            self.agents = agents
            self.attended = attended
            self.event = event
            self.line = line
            self.since = since
            self.state = state
            self.surfaces = surfaces
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case agents
            case attended
            case event
            case line
            case since
            case state
            case surfaces
        }
    }

    /// One model a session could ask.
    public struct OfferedModel: Codable, Hashable, Sendable {
        /// The most tokens a conversation may hold.
        public var contextWindow: Swift.UInt64?
        /// What a person calls it, when something says so.
        public var displayName: Swift.String?
        /// The level it would be asked for: the one last used with it, or its default.
        public var effort: Swift.String?
        /// The effort levels it takes. An empty list is a model that has none.
        public var efforts: [Swift.String]?
        /// Whether to show it before anything is searched for.
        public var featured: Swift.Bool
        /// The id a request names it by, without the provider.
        public var id: Swift.String
        /// What it reads beside text, `image` and `pdf` among them, when that is known.
        public var inputs: [Swift.String]?
        public var price: Servo.OfferedPrice?
        /// Why this session cannot use it.
        public var unusable: Servo.Unusable?

        public init(
            contextWindow: Swift.UInt64? = nil,
            displayName: Swift.String? = nil,
            effort: Swift.String? = nil,
            efforts: [Swift.String]? = nil,
            featured: Swift.Bool = false,
            id: Swift.String,
            inputs: [Swift.String]? = nil,
            price: Servo.OfferedPrice? = nil,
            unusable: Servo.Unusable? = nil
        ) {
            self.contextWindow = contextWindow
            self.displayName = displayName
            self.effort = effort
            self.efforts = efforts
            self.featured = featured
            self.id = id
            self.inputs = inputs
            self.price = price
            self.unusable = unusable
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case contextWindow = "context_window"
            case displayName = "display_name"
            case effort
            case efforts
            case featured
            case id
            case inputs
            case price
            case unusable
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            contextWindow = try box.decodeIfPresent(Swift.UInt64.self, forKey: .contextWindow)
            displayName = try box.decodeIfPresent(Swift.String.self, forKey: .displayName)
            effort = try box.decodeIfPresent(Swift.String.self, forKey: .effort)
            efforts = try box.decodeIfPresent([Swift.String].self, forKey: .efforts)
            featured = try box.decodeIfPresent(Swift.Bool.self, forKey: .featured) ?? false
            id = try box.decode(Swift.String.self, forKey: .id)
            inputs = try box.decodeIfPresent([Swift.String].self, forKey: .inputs)
            price = try box.decodeIfPresent(Servo.OfferedPrice.self, forKey: .price)
            unusable = try box.decodeIfPresent(Servo.Unusable.self, forKey: .unusable)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(contextWindow, forKey: .contextWindow)
            try box.encodeIfPresent(displayName, forKey: .displayName)
            try box.encodeIfPresent(effort, forKey: .effort)
            try box.encodeIfPresent(efforts, forKey: .efforts)
            if featured != false { try box.encode(featured, forKey: .featured) }
            try box.encode(id, forKey: .id)
            try box.encodeIfPresent(inputs, forKey: .inputs)
            try box.encodeIfPresent(price, forKey: .price)
            try box.encodeIfPresent(unusable, forKey: .unusable)
        }
    }

    /// What a model costs, in millionths of a dollar.
    public struct OfferedPrice: Codable, Hashable, Sendable {
        /// For reading the conversation as it stands once, with nothing of it cached.
        public var conversationMicros: Swift.UInt64
        /// For a million tokens of input.
        public var inputMicros: Swift.UInt64
        /// For a million tokens of output.
        public var outputMicros: Swift.UInt64

        public init(
            conversationMicros: Swift.UInt64,
            inputMicros: Swift.UInt64,
            outputMicros: Swift.UInt64
        ) {
            self.conversationMicros = conversationMicros
            self.inputMicros = inputMicros
            self.outputMicros = outputMicros
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case conversationMicros = "conversation_micros"
            case inputMicros = "input_micros"
            case outputMicros = "output_micros"
        }
    }

    /// Where a provider's models come from, or why it cannot be used now.
    public enum OffersState: Codable, Hashable, Sendable {
        /// The provider's own list.
        case listed
        /// The public catalog, which can name a model this key cannot use.
        case fromCatalog
        /// Only what the config names.
        case fromConfig
        /// There is no key where the config says it is.
        case keyMissing(KeyMissing)
        /// The provider refused the key.
        case keyRefused(KeyRefused)
        /// Nothing answers at its address on this machine.
        case notRunning(NotRunning)
        /// It could not be asked for another reason.
        case unreachable(Unreachable)
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        /// There is no key where the config says it is.
        public struct KeyMissing: Codable, Hashable, Sendable {
            /// Where, such as `$OPENAI_API_KEY`.
            public var key: Swift.String

            public init(
                key: Swift.String
            ) {
                self.key = key
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case key
            }
        }

        /// The provider refused the key.
        public struct KeyRefused: Codable, Hashable, Sendable {
            public var key: Swift.String

            public init(
                key: Swift.String
            ) {
                self.key = key
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case key
            }
        }

        /// Nothing answers at its address on this machine.
        public struct NotRunning: Codable, Hashable, Sendable {
            public var address: Swift.String

            public init(
                address: Swift.String
            ) {
                self.address = address
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case address
            }
        }

        /// It could not be asked for another reason.
        public struct Unreachable: Codable, Hashable, Sendable {
            public var why: Swift.String

            public init(
                why: Swift.String
            ) {
                self.why = why
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case why
            }
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case `is`
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            switch try box.decode(Swift.String.self, forKey: .`is`) {
            case "listed": self = .listed
            case "from_catalog": self = .fromCatalog
            case "from_config": self = .fromConfig
            case "key_missing": self = .keyMissing(try KeyMissing(from: decoder))
            case "key_refused": self = .keyRefused(try KeyRefused(from: decoder))
            case "not_running": self = .notRunning(try NotRunning(from: decoder))
            case "unreachable": self = .unreachable(try Unreachable(from: decoder))
            default: self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .listed:
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("listed", forKey: .`is`)
            case .fromCatalog:
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("from_catalog", forKey: .`is`)
            case .fromConfig:
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("from_config", forKey: .`is`)
            case .keyMissing(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("key_missing", forKey: .`is`)
                try it.encode(to: encoder)
            case .keyRefused(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("key_refused", forKey: .`is`)
                try it.encode(to: encoder)
            case .notRunning(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("not_running", forKey: .`is`)
                try it.encode(to: encoder)
            case .unreachable(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("unreachable", forKey: .`is`)
                try it.encode(to: encoder)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// A host of another version.
    public struct OldHost: Codable, Hashable, Sendable {
        /// What ending it would interrupt.
        public var running: Servo.Running
        public var version: Swift.String

        public init(
            running: Servo.Running,
            version: Swift.String
        ) {
            self.running = running
            self.version = version
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case running
            case version
        }
    }

    /// What becomes of a question when nobody is there to answer it.
    public enum OnAsk: RawRepresentable, Codable, Hashable, Sendable {
        /// It waits for somebody to come and answer it.
        case wait
        /// It is refused, and the model goes on without what it asked for.
        case refuse
        /// It ends the run.
        case fail
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "wait": self = .wait
            case "refuse": self = .refuse
            case "fail": self = .fail
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .wait: "wait"
            case .refuse: "refuse"
            case .fail: "fail"
            case .newer(let word): word
            }
        }
    }

    /// What the end of a connection means when nobody said that it would end.
    public enum OnLost: RawRepresentable, Codable, Hashable, Sendable {
        /// The same as `Leave`.
        case detach
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "detach": self = .detach
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .detach: "detach"
            case .newer(let word): word
            }
        }
    }

    /// Join the session: the answer is one moment of it, and `StreamItem`s follow
    /// from exactly there.
    public struct Open: Codable, Hashable, Sendable {
        /// The `Moment::position` or last `seq` of a client that was here before: it
        /// gets the committed events since, instead of a page. Where those are more than
        /// one message holds it gets the newest, and asks for the others with `History`.
        public var after: Swift.UInt64?
        /// About how many events the newest page holds. The host has its own default
        /// and most.
        public var limit: Swift.Int?

        public init(
            after: Swift.UInt64? = nil,
            limit: Swift.Int? = nil
        ) {
            self.after = after
            self.limit = limit
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case after
            case limit
        }
    }

    /// Let the calls about files read the folder at `path`, which the owner chose in the app.
    ///
    /// A project of `Workspaces` and the worktrees of one need none of this.
    public struct OpenFolder: Codable, Hashable, Sendable {
        public var path: Swift.String

        public init(
            path: Swift.String
        ) {
            self.path = path
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case path
        }
    }

    /// Open the records of a session, whether it runs or not, as they are now. It starts nothing.
    public struct OpenRecords: Codable, Hashable, Sendable {
        public var id: Servo.SessionId

        public init(
            id: Servo.SessionId
        ) {
            self.id = id
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case id
        }
    }

    /// Open a session, in the host it has or in a new one.
    public struct OpenSession: Codable, Hashable, Sendable {
        /// The replies to what the last answer said it [needs](Need).
        public var answers: Servo.Answers?
        /// How much it counts that this app has it open.
        public var `as`: Servo.Shown
        /// MCP servers of the app, for a host that starts for this. To replace those of one that
        /// runs, and to hear what came of them, the app gives them again with
        /// `GiveServers`.
        public var mcpServers: [Servo.GivenServer]?
        /// What it means when this app is gone without a word, if not what
        /// `session.on_disconnect` says.
        public var onLost: Servo.OnLost?
        /// What it is, with what only that has.
        public var content: Content

        public enum Content: Codable, Hashable, Sendable {
            /// One that is stored.
            case id(Servo.SessionId)
            case new(Servo.StartSession)
            /// A form that is newer than this app, as it was sent.
            case newer(JSONValue)

            private enum CodingKeys: Swift.String, CodingKey {
                case id
                case new
            }

            public init(from decoder: any Decoder) throws {
                let box = try decoder.container(keyedBy: CodingKeys.self)
                if box.contains(.id) {
                    self = .id(try box.decode(Servo.SessionId.self, forKey: .id))
                } else if box.contains(.new) {
                    self = .new(try box.decode(Servo.StartSession.self, forKey: .new))
                } else {
                    self = .newer(try JSONValue(from: decoder))
                }
            }

            public func encode(to encoder: any Encoder) throws {
                switch self {
                case .id(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode(it, forKey: .id)
                case .new(let it):
                    var box = encoder.container(keyedBy: CodingKeys.self)
                    try box.encode(it, forKey: .new)
                case .newer(let it):
                    try it.encode(to: encoder)
                }
            }
        }

        public init(
            answers: Servo.Answers? = nil,
            `as`: Servo.Shown = Servo.Shown.surface,
            mcpServers: [Servo.GivenServer]? = nil,
            onLost: Servo.OnLost? = nil,
            content: Content
        ) {
            self.answers = answers
            self.as = `as`
            self.mcpServers = mcpServers
            self.onLost = onLost
            self.content = content
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case answers
            case `as`
            case mcpServers = "mcp_servers"
            case onLost = "on_lost"
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            answers = try box.decodeIfPresent(Servo.Answers.self, forKey: .answers)
            `as` = try box.decodeIfPresent(Servo.Shown.self, forKey: .`as`) ?? Servo.Shown.surface
            mcpServers = try box.decodeIfPresent([Servo.GivenServer].self, forKey: .mcpServers)
            onLost = try box.decodeIfPresent(Servo.OnLost.self, forKey: .onLost)
            content = try Content(from: decoder)
        }

        public func encode(to encoder: any Encoder) throws {
            try content.encode(to: encoder)
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(answers, forKey: .answers)
            if `as` != Servo.Shown.surface { try box.encode(`as`, forKey: .`as`) }
            try box.encodeIfPresent(mcpServers, forKey: .mcpServers)
            try box.encodeIfPresent(onLost, forKey: .onLost)
        }
    }

    /// A session that is open.
    public struct OpenedSession: Codable, Hashable, Sendable {
        /// What names it from here on. Unlike its ID, it stays when the session moves.
        public var handle: Swift.String
        public var id: Servo.SessionId
        /// What else there is to say of how it opened, such as which worktree it got.
        public var notes: [Swift.String]
        public var warnings: [Servo.Warning]

        public init(
            handle: Swift.String,
            id: Servo.SessionId,
            notes: [Swift.String] = [],
            warnings: [Servo.Warning] = []
        ) {
            self.handle = handle
            self.id = id
            self.notes = notes
            self.warnings = warnings
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case handle
            case id
            case notes
            case warnings
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            handle = try box.decode(Swift.String.self, forKey: .handle)
            id = try box.decode(Servo.SessionId.self, forKey: .id)
            notes = try box.decodeIfPresent([Swift.String].self, forKey: .notes) ?? []
            warnings = try box.decodeIfPresent([Servo.Warning].self, forKey: .warnings) ?? []
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(handle, forKey: .handle)
            try box.encode(id, forKey: .id)
            if notes != [] { try box.encode(notes, forKey: .notes) }
            if warnings != [] { try box.encode(warnings, forKey: .warnings) }
        }
    }

    /// What came of `OpenSession`.
    public enum Opening: Codable, Hashable, Sendable {
        case opened(Servo.OpenedSession)
        /// Nothing was opened. The app asks its owner, and then opens it again with the reply in
        /// `OpenSession::answers`.
        case needs(Servo.Need)
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        private enum CodingKeys: Swift.String, CodingKey {
            case opened
            case needs
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            if box.contains(.opened) {
                self = .opened(try box.decode(Servo.OpenedSession.self, forKey: .opened))
            } else if box.contains(.needs) {
                self = .needs(try box.decode(Servo.Need.self, forKey: .needs))
            } else {
                self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .opened(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(it, forKey: .opened)
            case .needs(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(it, forKey: .needs)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// What a `tool_after` hook records about a result, beside the text the model
    /// reads. It is stored with the result and never sent to a provider, so a
    /// plugin can rebuild what it knows from the transcript without trusting what a
    /// command printed.
    public struct OutputAnnotation: Codable, Hashable, Sendable {
        public var data: JSONValue
        /// What `data` describes, in the plugin's own words.
        public var kind: Swift.String
        /// The plugin that recorded it. The host sets this.
        public var plugin: Swift.String

        public init(
            data: JSONValue,
            kind: Swift.String,
            plugin: Swift.String
        ) {
            self.data = data
            self.kind = kind
            self.plugin = plugin
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case data
            case kind
            case plugin
        }
    }

    /// A stretch of what a command printed.
    public struct OutputPart: Codable, Hashable, Sendable {
        /// How many bytes the whole output has.
        public var bytes: Swift.UInt64
        /// Where the rest starts. Absent at the end.
        public var next: Swift.UInt64?
        /// Without the control sequences, so it can have fewer bytes than were read.
        public var text: Swift.String

        public init(
            bytes: Swift.UInt64,
            next: Swift.UInt64? = nil,
            text: Swift.String
        ) {
            self.bytes = bytes
            self.next = next
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case bytes
            case next
            case text
        }
    }

    /// The text of a `BlockKind::Outside`.
    public struct OutsideBlock: Codable, Hashable, Sendable {
        public var attachments: [Servo.AttachedFile]
        /// Where it came from, as whoever sent it says.
        public var from: Swift.String
        public var message: Swift.String
        public var msgId: Servo.MsgId?
        public var queueId: Servo.QueueId?
        public var steered: Swift.Bool

        public init(
            attachments: [Servo.AttachedFile] = [],
            from: Swift.String,
            message: Swift.String,
            msgId: Servo.MsgId? = nil,
            queueId: Servo.QueueId? = nil,
            steered: Swift.Bool = false
        ) {
            self.attachments = attachments
            self.from = from
            self.message = message
            self.msgId = msgId
            self.queueId = queueId
            self.steered = steered
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case attachments
            case from
            case message
            case msgId = "msg_id"
            case queueId = "queue_id"
            case steered
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            attachments = try box.decodeIfPresent([Servo.AttachedFile].self, forKey: .attachments) ?? []
            from = try box.decode(Swift.String.self, forKey: .from)
            message = try box.decode(Swift.String.self, forKey: .message)
            msgId = try box.decodeIfPresent(Servo.MsgId.self, forKey: .msgId)
            queueId = try box.decodeIfPresent(Servo.QueueId.self, forKey: .queueId)
            steered = try box.decodeIfPresent(Swift.Bool.self, forKey: .steered) ?? false
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if attachments != [] { try box.encode(attachments, forKey: .attachments) }
            try box.encode(from, forKey: .from)
            try box.encode(message, forKey: .message)
            try box.encodeIfPresent(msgId, forKey: .msgId)
            try box.encodeIfPresent(queueId, forKey: .queueId)
            if steered != false { try box.encode(steered, forKey: .steered) }
        }
    }

    /// Text that goes along with a message and is not its sender's: an issue, say, or what a
    /// check found.
    public struct OutsideText: Codable, Hashable, Sendable {
        /// Where it came from, as in `Input::from`.
        public var from: Swift.String
        public var text: Swift.String

        public init(
            from: Swift.String,
            text: Swift.String
        ) {
            self.from = from
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case from
            case text
        }
    }

    /// One thing that can be done to a row, or on a page.
    ///
    /// Those of a page are in `Browser::actions` and those of a row
    /// in `BrowserRow::actions`.
    public struct PageAction: Codable, Hashable, Sendable {
        /// What `PageAct::action` calls it.
        public var id: Swift.String
        /// The key that does it. One without a key is only in the list of all of them.
        public var key: Servo.PageKey?
        /// Whether it lets something in or run, so that its key has to be pressed: a click on
        /// the word for it does nothing. With `read_first` that is so anyway.
        public var keyOnly: Swift.Bool
        /// What it does, in a word or two, such as `Stop`.
        public var label: Swift.String
        /// Whether it says yes to what the row's details say, so that the surface does it only
        /// while the end of them is on screen.
        public var readFirst: Swift.Bool

        public init(
            id: Swift.String,
            key: Servo.PageKey? = nil,
            keyOnly: Swift.Bool = false,
            label: Swift.String,
            readFirst: Swift.Bool = false
        ) {
            self.id = id
            self.key = key
            self.keyOnly = keyOnly
            self.label = label
            self.readFirst = readFirst
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case id
            case key
            case keyOnly = "key_only"
            case label
            case readFirst = "read_first"
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            id = try box.decode(Swift.String.self, forKey: .id)
            key = try box.decodeIfPresent(Servo.PageKey.self, forKey: .key)
            keyOnly = try box.decodeIfPresent(Swift.Bool.self, forKey: .keyOnly) ?? false
            label = try box.decode(Swift.String.self, forKey: .label)
            readFirst = try box.decodeIfPresent(Swift.Bool.self, forKey: .readFirst) ?? false
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(id, forKey: .id)
            try box.encodeIfPresent(key, forKey: .key)
            if keyOnly != false { try box.encode(keyOnly, forKey: .keyOnly) }
            try box.encode(label, forKey: .label)
            if readFirst != false { try box.encode(readFirst, forKey: .readFirst) }
        }
    }

    /// The answer to a `PageQuestion`.
    public enum PageAnswer: Codable, Hashable, Sendable {
        /// The choice, by its place.
        case chosen(Swift.Int)
        /// What the field held, as typed. It can be empty.
        case typed(Swift.String)
        /// What the form was left with.
        case filled(Servo.PageFilled)
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        private enum CodingKeys: Swift.String, CodingKey {
            case chosen
            case typed
            case filled
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            if box.contains(.chosen) {
                self = .chosen(try box.decode(Swift.Int.self, forKey: .chosen))
            } else if box.contains(.typed) {
                self = .typed(try box.decode(Swift.String.self, forKey: .typed))
            } else if box.contains(.filled) {
                self = .filled(try box.decode(Servo.PageFilled.self, forKey: .filled))
            } else {
                self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .chosen(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(it, forKey: .chosen)
            case .typed(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(it, forKey: .typed)
            case .filled(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(it, forKey: .filled)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// The answer to an `AskOnPage`.
    public struct PageAnswered: Codable, Hashable, Sendable {
        /// Nothing when the person went back.
        public var answer: Servo.PageAnswer?

        public init(
            answer: Servo.PageAnswer? = nil
        ) {
            self.answer = answer
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case answer
        }
    }

    /// One answer to choose.
    public struct PageChoice: Codable, Hashable, Sendable {
        public var label: Swift.String
        /// What there is to know of it, beside it.
        public var note: Swift.String
        /// The `https` address that choosing it opens in the browser. The question stays up then,
        /// and the command hears nothing of it.
        public var opens: Swift.String?

        public init(
            label: Swift.String,
            note: Swift.String = "",
            opens: Swift.String? = nil
        ) {
            self.label = label
            self.note = note
            self.opens = opens
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case label
            case note
            case opens
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            label = try box.decode(Swift.String.self, forKey: .label)
            note = try box.decodeIfPresent(Swift.String.self, forKey: .note) ?? ""
            opens = try box.decodeIfPresent(Swift.String.self, forKey: .opens)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(label, forKey: .label)
            if note != "" { try box.encode(note, forKey: .note) }
            try box.encodeIfPresent(opens, forKey: .opens)
        }
    }

    /// A code for the person to enter somewhere else, such as on a web page.
    ///
    /// The surface puts it on the clipboard once it shows it, says so beside it, and does it
    /// again when the person clicks on it. So it is never a secret.
    public struct PageCode: Codable, Hashable, Sendable {
        public var text: Swift.String
        /// What there is to know of it, under it.
        public var under: [Servo.PagePart]

        public init(
            text: Swift.String,
            under: [Servo.PagePart] = []
        ) {
            self.text = text
            self.under = under
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case text
            case under
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            text = try box.decode(Swift.String.self, forKey: .text)
            under = try box.decodeIfPresent([Servo.PagePart].self, forKey: .under) ?? []
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(text, forKey: .text)
            if under != [] { try box.encode(under, forKey: .under) }
        }
    }

    /// A place to type in.
    public struct PageField: Codable, Hashable, Sendable {
        /// What it says while it is empty.
        public var hint: Swift.String
        /// Whether it takes several lines. A terminal opens the person's own editor on it.
        public var lines: Swift.Bool
        /// Whether what is typed is not to be shown.
        public var secret: Swift.Bool
        /// What it holds to begin with.
        public var text: Swift.String

        public init(
            hint: Swift.String = "",
            lines: Swift.Bool = false,
            secret: Swift.Bool = false,
            text: Swift.String = ""
        ) {
            self.hint = hint
            self.lines = lines
            self.secret = secret
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case hint
            case lines
            case secret
            case text
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            hint = try box.decodeIfPresent(Swift.String.self, forKey: .hint) ?? ""
            lines = try box.decodeIfPresent(Swift.Bool.self, forKey: .lines) ?? false
            secret = try box.decodeIfPresent(Swift.Bool.self, forKey: .secret) ?? false
            text = try box.decodeIfPresent(Swift.String.self, forKey: .text) ?? ""
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if hint != "" { try box.encode(hint, forKey: .hint) }
            if lines != false { try box.encode(lines, forKey: .lines) }
            if secret != false { try box.encode(secret, forKey: .secret) }
            if text != "" { try box.encode(text, forKey: .text) }
        }
    }

    /// What a `PageForm` was left with.
    public struct PageFilled: Codable, Hashable, Sendable {
        /// The value that is chosen, by its place.
        public var level: Swift.Int
        /// Whether each switch is on. One whose own switch is off is off.
        public var on: [Swift.Bool]
        /// The items that are picked, by their places.
        public var picked: [Swift.Int]
        /// What each line holds.
        public var typed: [Swift.String]

        public init(
            level: Swift.Int = 0,
            on: [Swift.Bool] = [],
            picked: [Swift.Int] = [],
            typed: [Swift.String] = []
        ) {
            self.level = level
            self.on = on
            self.picked = picked
            self.typed = typed
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case level
            case on
            case picked
            case typed
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            level = try box.decodeIfPresent(Swift.Int.self, forKey: .level) ?? 0
            on = try box.decodeIfPresent([Swift.Bool].self, forKey: .on) ?? []
            picked = try box.decodeIfPresent([Swift.Int].self, forKey: .picked) ?? []
            typed = try box.decodeIfPresent([Swift.String].self, forKey: .typed) ?? []
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if level != 0 { try box.encode(level, forKey: .level) }
            if on != [] { try box.encode(on, forKey: .on) }
            if picked != [] { try box.encode(picked, forKey: .picked) }
            if typed != [] { try box.encode(typed, forKey: .typed) }
        }
    }

    /// Things to pick, and settings: lines to type in, some to turn on or off, and one with
    /// several values.
    ///
    /// With both, the settings stand beside what is picked, or behind it where there is no room.
    public struct PageForm: Codable, Hashable, Sendable {
        /// The line it opens on, by its place in `fields`. An `error` of
        /// the question is said under it.
        public var field: Swift.Int
        /// Lines to type in, which stand before the other settings.
        public var fields: [Servo.FormField]
        /// What can be picked, any number of them but one at least. Empty for settings alone.
        public var items: [Servo.FormItem]
        /// The value it opens on, by its place in `levels`.
        public var level: Swift.Int
        /// What the values of `levels` are of, such as `Merge`.
        public var levelName: Swift.String
        public var levels: [Servo.FormLevel]
        /// What there is to know of the settings, when they are beside something to pick.
        public var note: Swift.String
        public var switches: [Servo.FormSwitch]

        public init(
            field: Swift.Int = 0,
            fields: [Servo.FormField] = [],
            items: [Servo.FormItem] = [],
            level: Swift.Int = 0,
            levelName: Swift.String = "",
            levels: [Servo.FormLevel] = [],
            note: Swift.String = "",
            switches: [Servo.FormSwitch] = []
        ) {
            self.field = field
            self.fields = fields
            self.items = items
            self.level = level
            self.levelName = levelName
            self.levels = levels
            self.note = note
            self.switches = switches
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case field
            case fields
            case items
            case level
            case levelName = "level_name"
            case levels
            case note
            case switches
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            field = try box.decodeIfPresent(Swift.Int.self, forKey: .field) ?? 0
            fields = try box.decodeIfPresent([Servo.FormField].self, forKey: .fields) ?? []
            items = try box.decodeIfPresent([Servo.FormItem].self, forKey: .items) ?? []
            level = try box.decodeIfPresent(Swift.Int.self, forKey: .level) ?? 0
            levelName = try box.decodeIfPresent(Swift.String.self, forKey: .levelName) ?? ""
            levels = try box.decodeIfPresent([Servo.FormLevel].self, forKey: .levels) ?? []
            note = try box.decodeIfPresent(Swift.String.self, forKey: .note) ?? ""
            switches = try box.decodeIfPresent([Servo.FormSwitch].self, forKey: .switches) ?? []
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if field != 0 { try box.encode(field, forKey: .field) }
            if fields != [] { try box.encode(fields, forKey: .fields) }
            if items != [] { try box.encode(items, forKey: .items) }
            if level != 0 { try box.encode(level, forKey: .level) }
            if levelName != "" { try box.encode(levelName, forKey: .levelName) }
            if levels != [] { try box.encode(levels, forKey: .levels) }
            if note != "" { try box.encode(note, forKey: .note) }
            if switches != [] { try box.encode(switches, forKey: .switches) }
        }
    }

    /// A key that does a `PageAction`.
    ///
    /// A row's action comes before one of the page with the same key, and either comes before
    /// what the surface does with a letter. The surface keeps `j`, `k`, `g` and `/`, and
    /// `Ctrl` with `C` and `K`: an action that asks for one of those has no key.
    public enum PageKey: Codable, Hashable, Sendable {
        /// Where there is no room for a row's details beside it, the first press shows them
        /// and the next one does this. A row that others are within is gone into instead.
        case enter
        /// The letter itself, without `Ctrl`.
        case letter(Swift.String)
        /// The letter with `Ctrl`.
        case ctrl(Swift.String)
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        private enum CodingKeys: Swift.String, CodingKey {
            case letter
            case ctrl
        }

        public init(from decoder: any Decoder) throws {
            let whole = try decoder.singleValueContainer()
            if let word = try? whole.decode(Swift.String.self) {
                switch word {
                case "enter": self = .enter
                default: self = .newer(.string(word))
                }
                return
            }
            let box = try decoder.container(keyedBy: CodingKeys.self)
            if box.contains(.letter) {
                self = .letter(try box.decode(Swift.String.self, forKey: .letter))
            } else if box.contains(.ctrl) {
                self = .ctrl(try box.decode(Swift.String.self, forKey: .ctrl))
            } else {
                self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .enter:
                var box = encoder.singleValueContainer()
                try box.encode("enter")
            case .letter(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(it, forKey: .letter)
            case .ctrl(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(it, forKey: .ctrl)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// One part of a page of `PageContent::Parts`, or of what is behind a row of a
    /// `PageContent::Browser`.
    public enum PagePart: Codable, Hashable, Sendable {
        /// What is being read, drawn exactly as given.
        case text(Text)
        /// A file, with a number before each of its lines. The person can copy it.
        case source(Source)
        /// Words about what is being read, drawn dimmed so they are not taken for it.
        case note(Note)
        /// Markdown, drawn as a reply is.
        case markdown(Markdown)
        /// Words of several colours, some of which can lead to an address.
        case spans(Spans)
        /// A line across the page.
        case rule
        /// What the parts after it are about.
        case heading(Heading)
        /// One thing and what it is, its name in a column of its own.
        case field(Field)
        /// A command line, drawn as one the agent runs.
        case command(Command)
        /// What a command printed, dimmed so that it stands apart from what is said of it.
        case output(Output)
        /// The end of something that goes on elsewhere, in a dim box that has `title` in its edge.
        case preview(Preview)
        /// How much of a whole something is, or when it was.
        case bar(Bar)
        /// Words that lead to another row of the browser, to another sheet of this one, or to
        /// a sheet of another row.
        case link(Link)
        /// One of several things on a line, which the person goes through and takes. The command
        /// is told of it with a `PageAct` of `action` and `id`.
        case entry(Entry)
        /// One record of the log, for a surface to lay out or to show as it is stored.
        case record(Record)
        /// Parts under a line of their own, which the person opens and closes.
        case fold(Fold)
        /// One changed file, on a line.
        case file(File)
        /// How one file differs, drawn as `/diff` draws it.
        case diff(Diff)
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        /// What is being read, drawn exactly as given.
        public struct Text: Codable, Hashable, Sendable {
            /// The language that it is code in, such as `python`, for a surface that colors code.
            public var language: Swift.String?
            /// What the part is called, drawn at the right of its first line and again
            /// at the top while it is scrolled through.
            public var marker: Swift.String?
            public var text: Swift.String

            public init(
                language: Swift.String? = nil,
                marker: Swift.String? = nil,
                text: Swift.String
            ) {
                self.language = language
                self.marker = marker
                self.text = text
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case language
                case marker
                case text
            }
        }

        /// A file, with a number before each of its lines. The person can copy it.
        public struct Source: Codable, Hashable, Sendable {
            /// The language that it is code in, such as `python`.
            public var language: Swift.String?
            /// The line, counted from 1, that it is opened at.
            public var line: Swift.Int?
            public var text: Swift.String

            public init(
                language: Swift.String? = nil,
                line: Swift.Int? = nil,
                text: Swift.String
            ) {
                self.language = language
                self.line = line
                self.text = text
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case language
                case line
                case text
            }
        }

        /// Words about what is being read, drawn dimmed so they are not taken for it.
        public struct Note: Codable, Hashable, Sendable {
            public var text: Swift.String

            public init(
                text: Swift.String
            ) {
                self.text = text
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case text
            }
        }

        /// Markdown, drawn as a reply is.
        public struct Markdown: Codable, Hashable, Sendable {
            public var text: Swift.String

            public init(
                text: Swift.String
            ) {
                self.text = text
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case text
            }
        }

        /// Words of several colours, some of which can lead to an address.
        public struct Spans: Codable, Hashable, Sendable {
            public var spans: [Servo.PromptAdornmentSpan]

            public init(
                spans: [Servo.PromptAdornmentSpan]
            ) {
                self.spans = spans
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case spans
            }
        }

        /// What the parts after it are about.
        public struct Heading: Codable, Hashable, Sendable {
            /// How many lines came and went in what is under it, each in its own colour.
            public var counts: Servo.LineCounts?
            /// What is said beside it, dimmed.
            public var note: Swift.String?
            public var text: Swift.String
            public var tone: Servo.Role

            public init(
                counts: Servo.LineCounts? = nil,
                note: Swift.String? = nil,
                text: Swift.String,
                tone: Servo.Role = Servo.Role.prose
            ) {
                self.counts = counts
                self.note = note
                self.text = text
                self.tone = tone
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case counts
                case note
                case text
                case tone
            }

            public init(from decoder: any Decoder) throws {
                let box = try decoder.container(keyedBy: CodingKeys.self)
                counts = try box.decodeIfPresent(Servo.LineCounts.self, forKey: .counts)
                note = try box.decodeIfPresent(Swift.String.self, forKey: .note)
                text = try box.decode(Swift.String.self, forKey: .text)
                tone = try box.decodeIfPresent(Servo.Role.self, forKey: .tone) ?? Servo.Role.prose
            }

            public func encode(to encoder: any Encoder) throws {
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encodeIfPresent(counts, forKey: .counts)
                try box.encodeIfPresent(note, forKey: .note)
                try box.encode(text, forKey: .text)
                if tone != Servo.Role.prose { try box.encode(tone, forKey: .tone) }
            }
        }

        /// One thing and what it is, its name in a column of its own.
        public struct Field: Codable, Hashable, Sendable {
            public var name: Swift.String
            public var tone: Servo.Role
            public var value: Swift.String

            public init(
                name: Swift.String,
                tone: Servo.Role = Servo.Role.prose,
                value: Swift.String
            ) {
                self.name = name
                self.tone = tone
                self.value = value
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case name
                case tone
                case value
            }

            public init(from decoder: any Decoder) throws {
                let box = try decoder.container(keyedBy: CodingKeys.self)
                name = try box.decode(Swift.String.self, forKey: .name)
                tone = try box.decodeIfPresent(Servo.Role.self, forKey: .tone) ?? Servo.Role.prose
                value = try box.decode(Swift.String.self, forKey: .value)
            }

            public func encode(to encoder: any Encoder) throws {
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(name, forKey: .name)
                if tone != Servo.Role.prose { try box.encode(tone, forKey: .tone) }
                try box.encode(value, forKey: .value)
            }
        }

        /// A command line, drawn as one the agent runs.
        public struct Command: Codable, Hashable, Sendable {
            public var text: Swift.String

            public init(
                text: Swift.String
            ) {
                self.text = text
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case text
            }
        }

        /// What a command printed, dimmed so that it stands apart from what is said of it.
        public struct Output: Codable, Hashable, Sendable {
            public var text: Swift.String

            public init(
                text: Swift.String
            ) {
                self.text = text
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case text
            }
        }

        /// The end of something that goes on elsewhere, in a dim box that has `title` in its edge.
        public struct Preview: Codable, Hashable, Sendable {
            public var text: Swift.String
            public var title: Swift.String

            public init(
                text: Swift.String,
                title: Swift.String
            ) {
                self.text = text
                self.title = title
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case text
                case title
            }
        }

        /// How much of a whole something is, or when it was.
        public struct Bar: Codable, Hashable, Sendable {
            /// The filled stretches, each where it begins and how long it is, in thousandths
            /// of the width.
            public var fill: [[Swift.Int]]
            public var name: Swift.String
            public var tone: Servo.Role
            public var value: Swift.String

            public init(
                fill: [[Swift.Int]],
                name: Swift.String,
                tone: Servo.Role,
                value: Swift.String
            ) {
                self.fill = fill
                self.name = name
                self.tone = tone
                self.value = value
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case fill
                case name
                case tone
                case value
            }
        }

        /// Words that lead to another row of the browser, to another sheet of this one, or to
        /// a sheet of another row.
        public struct Link: Codable, Hashable, Sendable {
            public var row: Swift.Int?
            public var sheet: Servo.Sheet?
            public var text: Swift.String

            public init(
                row: Swift.Int? = nil,
                sheet: Servo.Sheet? = nil,
                text: Swift.String
            ) {
                self.row = row
                self.sheet = sheet
                self.text = text
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case row
                case sheet
                case text
            }
        }

        /// One of several things on a line, which the person goes through and takes. The command
        /// is told of it with a `PageAct` of `action` and `id`.
        public struct Entry: Codable, Hashable, Sendable {
            public var action: Swift.String
            public var id: Swift.String
            /// What taking it does, in a word or two.
            public var label: Swift.String
            public var mark: Servo.BrowserCell
            /// What it is called, in a column of its own, such as when it was.
            public var name: Swift.String
            /// What there is to say of it. This gives way when there is no room.
            public var text: Swift.String
            /// What is said at the right of the line, such as what it cost.
            public var value: Swift.String

            public init(
                action: Swift.String,
                id: Swift.String,
                label: Swift.String,
                mark: Servo.BrowserCell,
                name: Swift.String,
                text: Swift.String,
                value: Swift.String = ""
            ) {
                self.action = action
                self.id = id
                self.label = label
                self.mark = mark
                self.name = name
                self.text = text
                self.value = value
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case action
                case id
                case label
                case mark
                case name
                case text
                case value
            }

            public init(from decoder: any Decoder) throws {
                let box = try decoder.container(keyedBy: CodingKeys.self)
                action = try box.decode(Swift.String.self, forKey: .action)
                id = try box.decode(Swift.String.self, forKey: .id)
                label = try box.decode(Swift.String.self, forKey: .label)
                mark = try box.decode(Servo.BrowserCell.self, forKey: .mark)
                name = try box.decode(Swift.String.self, forKey: .name)
                text = try box.decode(Swift.String.self, forKey: .text)
                value = try box.decodeIfPresent(Swift.String.self, forKey: .value) ?? ""
            }

            public func encode(to encoder: any Encoder) throws {
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(action, forKey: .action)
                try box.encode(id, forKey: .id)
                try box.encode(label, forKey: .label)
                try box.encode(mark, forKey: .mark)
                try box.encode(name, forKey: .name)
                try box.encode(text, forKey: .text)
                if value != "" { try box.encode(value, forKey: .value) }
            }
        }

        /// One record of the log, for a surface to lay out or to show as it is stored.
        public struct Record: Codable, Hashable, Sendable {
            /// When it was written, as a clock shows it.
            public var clock: Swift.String
            /// The line the log holds for it, or nothing when it holds none.
            public var json: Swift.String?
            /// Its type, such as `tool.finished`.
            public var kind: Swift.String
            public var seq: Swift.UInt64

            public init(
                clock: Swift.String = "",
                json: Swift.String? = nil,
                kind: Swift.String,
                seq: Swift.UInt64
            ) {
                self.clock = clock
                self.json = json
                self.kind = kind
                self.seq = seq
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case clock
                case json
                case kind
                case seq
            }

            public init(from decoder: any Decoder) throws {
                let box = try decoder.container(keyedBy: CodingKeys.self)
                clock = try box.decodeIfPresent(Swift.String.self, forKey: .clock) ?? ""
                json = try box.decodeIfPresent(Swift.String.self, forKey: .json)
                kind = try box.decode(Swift.String.self, forKey: .kind)
                seq = try box.decode(Swift.UInt64.self, forKey: .seq)
            }

            public func encode(to encoder: any Encoder) throws {
                var box = encoder.container(keyedBy: CodingKeys.self)
                if clock != "" { try box.encode(clock, forKey: .clock) }
                try box.encodeIfPresent(json, forKey: .json)
                try box.encode(kind, forKey: .kind)
                try box.encode(seq, forKey: .seq)
            }
        }

        /// Parts under a line of their own, which the person opens and closes.
        public struct Fold: Codable, Hashable, Sendable {
            public var name: Swift.String
            /// Whether it is new, which is said beside its size.
            public var new: Swift.Bool
            /// Whether it starts open.
            public var open: Swift.Bool
            public var parts: [Servo.PagePart]
            /// The start of what is inside, for while it is closed.
            public var preview: Swift.String
            /// What is said at the right of the line, such as a size.
            public var size: Swift.String

            public init(
                name: Swift.String,
                new: Swift.Bool = false,
                open: Swift.Bool = false,
                parts: [Servo.PagePart],
                preview: Swift.String = "",
                size: Swift.String = ""
            ) {
                self.name = name
                self.new = new
                self.open = open
                self.parts = parts
                self.preview = preview
                self.size = size
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case name
                case new
                case open
                case parts
                case preview
                case size
            }

            public init(from decoder: any Decoder) throws {
                let box = try decoder.container(keyedBy: CodingKeys.self)
                name = try box.decode(Swift.String.self, forKey: .name)
                new = try box.decodeIfPresent(Swift.Bool.self, forKey: .new) ?? false
                open = try box.decodeIfPresent(Swift.Bool.self, forKey: .open) ?? false
                parts = try box.decode([Servo.PagePart].self, forKey: .parts)
                preview = try box.decodeIfPresent(Swift.String.self, forKey: .preview) ?? ""
                size = try box.decodeIfPresent(Swift.String.self, forKey: .size) ?? ""
            }

            public func encode(to encoder: any Encoder) throws {
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(name, forKey: .name)
                if new != false { try box.encode(new, forKey: .new) }
                if open != false { try box.encode(open, forKey: .open) }
                try box.encode(parts, forKey: .parts)
                if preview != "" { try box.encode(preview, forKey: .preview) }
                if size != "" { try box.encode(size, forKey: .size) }
            }
        }

        /// One changed file, on a line.
        public struct File: Codable, Hashable, Sendable {
            /// Absent for a file that has no lines to count.
            public var counts: Servo.LineCounts?
            /// What became of it, in words.
            public var note: Swift.String
            /// Where it is, from the top of the checkout.
            public var path: Swift.String
            public var status: Servo.ChangeStatus

            public init(
                counts: Servo.LineCounts? = nil,
                note: Swift.String = "",
                path: Swift.String,
                status: Servo.ChangeStatus
            ) {
                self.counts = counts
                self.note = note
                self.path = path
                self.status = status
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case counts
                case note
                case path
                case status
            }

            public init(from decoder: any Decoder) throws {
                let box = try decoder.container(keyedBy: CodingKeys.self)
                counts = try box.decodeIfPresent(Servo.LineCounts.self, forKey: .counts)
                note = try box.decodeIfPresent(Swift.String.self, forKey: .note) ?? ""
                path = try box.decode(Swift.String.self, forKey: .path)
                status = try box.decode(Servo.ChangeStatus.self, forKey: .status)
            }

            public func encode(to encoder: any Encoder) throws {
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encodeIfPresent(counts, forKey: .counts)
                if note != "" { try box.encode(note, forKey: .note) }
                try box.encode(path, forKey: .path)
                try box.encode(status, forKey: .status)
            }
        }

        /// How one file differs, drawn as `/diff` draws it.
        public struct Diff: Codable, Hashable, Sendable {
            public var diff: Servo.FileDiff
            /// The file, whose name says which language to colour it as.
            public var path: Swift.String

            public init(
                diff: Servo.FileDiff,
                path: Swift.String
            ) {
                self.diff = diff
                self.path = path
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case diff
                case path
            }
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case type
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            switch try box.decode(Swift.String.self, forKey: .type) {
            case "text": self = .text(try Text(from: decoder))
            case "source": self = .source(try Source(from: decoder))
            case "note": self = .note(try Note(from: decoder))
            case "markdown": self = .markdown(try Markdown(from: decoder))
            case "spans": self = .spans(try Spans(from: decoder))
            case "rule": self = .rule
            case "heading": self = .heading(try Heading(from: decoder))
            case "field": self = .field(try Field(from: decoder))
            case "command": self = .command(try Command(from: decoder))
            case "output": self = .output(try Output(from: decoder))
            case "preview": self = .preview(try Preview(from: decoder))
            case "bar": self = .bar(try Bar(from: decoder))
            case "link": self = .link(try Link(from: decoder))
            case "entry": self = .entry(try Entry(from: decoder))
            case "record": self = .record(try Record(from: decoder))
            case "fold": self = .fold(try Fold(from: decoder))
            case "file": self = .file(try File(from: decoder))
            case "diff": self = .diff(try Diff(from: decoder))
            default: self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .text(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("text", forKey: .type)
                try it.encode(to: encoder)
            case .source(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("source", forKey: .type)
                try it.encode(to: encoder)
            case .note(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("note", forKey: .type)
                try it.encode(to: encoder)
            case .markdown(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("markdown", forKey: .type)
                try it.encode(to: encoder)
            case .spans(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("spans", forKey: .type)
                try it.encode(to: encoder)
            case .rule:
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("rule", forKey: .type)
            case .heading(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("heading", forKey: .type)
                try it.encode(to: encoder)
            case .field(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("field", forKey: .type)
                try it.encode(to: encoder)
            case .command(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("command", forKey: .type)
                try it.encode(to: encoder)
            case .output(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("output", forKey: .type)
                try it.encode(to: encoder)
            case .preview(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("preview", forKey: .type)
                try it.encode(to: encoder)
            case .bar(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("bar", forKey: .type)
                try it.encode(to: encoder)
            case .link(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("link", forKey: .type)
                try it.encode(to: encoder)
            case .entry(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("entry", forKey: .type)
                try it.encode(to: encoder)
            case .record(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("record", forKey: .type)
                try it.encode(to: encoder)
            case .fold(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("fold", forKey: .type)
                try it.encode(to: encoder)
            case .file(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("file", forKey: .type)
                try it.encode(to: encoder)
            case .diff(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("diff", forKey: .type)
                try it.encode(to: encoder)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// Something to ask on a page.
    ///
    /// With no title it is a small list beside the row the person is on, with one it is a box
    /// over the page, and with a `path` it has the whole page, as one step of
    /// several. It has a field to type in, choices, or both, which answer it either way. With
    /// a `form` it has that instead.
    public struct PageQuestion: Codable, Hashable, Sendable {
        public var choices: [Servo.PageChoice]
        /// A code that the person takes somewhere else, under the text.
        public var code: Servo.PageCode?
        /// Why the last answer was not taken. To refuse one is to ask again with this.
        public var error: Swift.String?
        public var field: Servo.PageField?
        /// Several things to set at once, which `PageAnswer::Filled` answers. It has the whole
        /// page, so the question has a `path`.
        public var form: Servo.PageForm?
        /// What has to be read first. The question is then this with its choices, the last of
        /// which changes nothing, and it uses none of the other fields.
        public var page: Servo.QuestionPage?
        /// The way to this step, such as `Permissions`, `Rules`, `Add a rule`.
        public var path: [Swift.String]
        /// The choice it opens on.
        public var start: Swift.Int
        /// What there is to know before answering.
        public var text: [Servo.PagePart]
        public var title: Swift.String
        /// What answering does, in a word, such as `Save`. The surface has its own when there
        /// is none.
        public var verb: Swift.String?
        /// What goes on while the question is up and can end it, in a line under the choices.
        public var waits: [Servo.PromptAdornmentSpan]

        public init(
            choices: [Servo.PageChoice] = [],
            code: Servo.PageCode? = nil,
            error: Swift.String? = nil,
            field: Servo.PageField? = nil,
            form: Servo.PageForm? = nil,
            page: Servo.QuestionPage? = nil,
            path: [Swift.String] = [],
            start: Swift.Int = 0,
            text: [Servo.PagePart] = [],
            title: Swift.String = "",
            verb: Swift.String? = nil,
            waits: [Servo.PromptAdornmentSpan] = []
        ) {
            self.choices = choices
            self.code = code
            self.error = error
            self.field = field
            self.form = form
            self.page = page
            self.path = path
            self.start = start
            self.text = text
            self.title = title
            self.verb = verb
            self.waits = waits
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case choices
            case code
            case error
            case field
            case form
            case page
            case path
            case start
            case text
            case title
            case verb
            case waits
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            choices = try box.decodeIfPresent([Servo.PageChoice].self, forKey: .choices) ?? []
            code = try box.decodeIfPresent(Servo.PageCode.self, forKey: .code)
            error = try box.decodeIfPresent(Swift.String.self, forKey: .error)
            field = try box.decodeIfPresent(Servo.PageField.self, forKey: .field)
            form = try box.decodeIfPresent(Servo.PageForm.self, forKey: .form)
            page = try box.decodeIfPresent(Servo.QuestionPage.self, forKey: .page)
            path = try box.decodeIfPresent([Swift.String].self, forKey: .path) ?? []
            start = try box.decodeIfPresent(Swift.Int.self, forKey: .start) ?? 0
            text = try box.decodeIfPresent([Servo.PagePart].self, forKey: .text) ?? []
            title = try box.decodeIfPresent(Swift.String.self, forKey: .title) ?? ""
            verb = try box.decodeIfPresent(Swift.String.self, forKey: .verb)
            waits = try box.decodeIfPresent([Servo.PromptAdornmentSpan].self, forKey: .waits) ?? []
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if choices != [] { try box.encode(choices, forKey: .choices) }
            try box.encodeIfPresent(code, forKey: .code)
            try box.encodeIfPresent(error, forKey: .error)
            try box.encodeIfPresent(field, forKey: .field)
            try box.encodeIfPresent(form, forKey: .form)
            try box.encodeIfPresent(page, forKey: .page)
            if path != [] { try box.encode(path, forKey: .path) }
            if start != 0 { try box.encode(start, forKey: .start) }
            if text != [] { try box.encode(text, forKey: .text) }
            if title != "" { try box.encode(title, forKey: .title) }
            try box.encodeIfPresent(verb, forKey: .verb)
            if waits != [] { try box.encode(waits, forKey: .waits) }
        }
    }

    /// What would be done to a file.
    public enum PermissionAccess: RawRepresentable, Codable, Hashable, Sendable {
        /// What would be done to a file.
        case read
        /// What would be done to a file.
        case write
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "read": self = .read
            case "write": self = .write
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .read: "read"
            case .write: "write"
            case .newer(let word): word
            }
        }
    }

    /// How the owner answered a permission question.
    public enum PermissionAnswer: Codable, Hashable, Sendable {
        /// Do not run it, and tell the model why when there is a reason.
        case deny(Deny)
        /// Run this line.
        case once
        /// Run it, and remember these for the session.
        case session([Servo.PermissionPattern])
        /// Run it. The caller has written an `allow` entry for each of these to the
        /// user config, and the session applies them from now on.
        case always([Servo.PermissionPattern])
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        /// Do not run it, and tell the model why when there is a reason.
        public struct Deny: Codable, Hashable, Sendable {
            public var reason: Swift.String?

            public init(
                reason: Swift.String? = nil
            ) {
                self.reason = reason
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case reason
            }
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case deny
            case session
            case always
        }

        public init(from decoder: any Decoder) throws {
            let whole = try decoder.singleValueContainer()
            if let word = try? whole.decode(Swift.String.self) {
                switch word {
                case "once": self = .once
                default: self = .newer(.string(word))
                }
                return
            }
            let box = try decoder.container(keyedBy: CodingKeys.self)
            if box.contains(.deny) {
                self = .deny(try box.decode(Deny.self, forKey: .deny))
            } else if box.contains(.session) {
                self = .session(try box.decode([Servo.PermissionPattern].self, forKey: .session))
            } else if box.contains(.always) {
                self = .always(try box.decode([Servo.PermissionPattern].self, forKey: .always))
            } else {
                self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .deny(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(it, forKey: .deny)
            case .once:
                var box = encoder.singleValueContainer()
                try box.encode("once")
            case .session(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(it, forKey: .session)
            case .always(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(it, forKey: .always)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// The line that a `BlockKind::Permission` asks about.
    public struct PermissionBlock: Codable, Hashable, Sendable {
        public var agent: Servo.AskingAgent?
        /// Absent while it waits, and when it was dropped with its turn.
        public var answer: Servo.PermissionDecision?
        public var by: Servo.ApprovalBy?
        public var callId: Servo.CallId?
        public var items: [Servo.PermissionItem]
        public var line: Swift.String
        public var permissionId: Servo.PermissionId
        public var reason: Swift.String?
        /// Whether it asks to run the whole command again.
        public var rerun: Swift.Bool
        public var shell: Servo.AskingShell?
        /// Why the line could not be read.
        public var unreadable: Swift.String?

        public init(
            agent: Servo.AskingAgent? = nil,
            answer: Servo.PermissionDecision? = nil,
            by: Servo.ApprovalBy? = nil,
            callId: Servo.CallId? = nil,
            items: [Servo.PermissionItem] = [],
            line: Swift.String,
            permissionId: Servo.PermissionId,
            reason: Swift.String? = nil,
            rerun: Swift.Bool = false,
            shell: Servo.AskingShell? = nil,
            unreadable: Swift.String? = nil
        ) {
            self.agent = agent
            self.answer = answer
            self.by = by
            self.callId = callId
            self.items = items
            self.line = line
            self.permissionId = permissionId
            self.reason = reason
            self.rerun = rerun
            self.shell = shell
            self.unreadable = unreadable
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case agent
            case answer
            case by
            case callId = "call_id"
            case items
            case line
            case permissionId = "permission_id"
            case reason
            case rerun
            case shell
            case unreadable
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            agent = try box.decodeIfPresent(Servo.AskingAgent.self, forKey: .agent)
            answer = try box.decodeIfPresent(Servo.PermissionDecision.self, forKey: .answer)
            by = try box.decodeIfPresent(Servo.ApprovalBy.self, forKey: .by)
            callId = try box.decodeIfPresent(Servo.CallId.self, forKey: .callId)
            items = try box.decodeIfPresent([Servo.PermissionItem].self, forKey: .items) ?? []
            line = try box.decode(Swift.String.self, forKey: .line)
            permissionId = try box.decode(Servo.PermissionId.self, forKey: .permissionId)
            reason = try box.decodeIfPresent(Swift.String.self, forKey: .reason)
            rerun = try box.decodeIfPresent(Swift.Bool.self, forKey: .rerun) ?? false
            shell = try box.decodeIfPresent(Servo.AskingShell.self, forKey: .shell)
            unreadable = try box.decodeIfPresent(Swift.String.self, forKey: .unreadable)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(agent, forKey: .agent)
            try box.encodeIfPresent(answer, forKey: .answer)
            try box.encodeIfPresent(by, forKey: .by)
            try box.encodeIfPresent(callId, forKey: .callId)
            if items != [] { try box.encode(items, forKey: .items) }
            try box.encode(line, forKey: .line)
            try box.encode(permissionId, forKey: .permissionId)
            try box.encodeIfPresent(reason, forKey: .reason)
            if rerun != false { try box.encode(rerun, forKey: .rerun) }
            try box.encodeIfPresent(shell, forKey: .shell)
            try box.encodeIfPresent(unreadable, forKey: .unreadable)
        }
    }

    /// Why an item was decided the way it was.
    public enum PermissionCause: Codable, Hashable, Sendable {
        /// An entry in config matched it.
        case entry(Entry)
        /// No entry matched it, and the mode decided.
        case mode(Mode)
        /// Servo refuses it whatever the entries say, for the reason given.
        case `guard`(Guard)
        /// The command begins work of its own, such as a workflow, which the owner is asked
        /// about in every mode.
        case start(Start)
        /// The mode is `auto`, and the reviewer did not let it run.
        case reviewer(Reviewer)
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        /// An entry in config matched it.
        public struct Entry: Codable, Hashable, Sendable {
            /// The glob, as it is written.
            public var entry: Swift.String
            /// The file that holds the entry, or `-c`.
            public var source: Swift.String?

            public init(
                entry: Swift.String,
                source: Swift.String? = nil
            ) {
                self.entry = entry
                self.source = source
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case entry
                case source
            }
        }

        /// No entry matched it, and the mode decided.
        public struct Mode: Codable, Hashable, Sendable {
            public var mode: Servo.PermissionMode
            public var source: Swift.String?

            public init(
                mode: Servo.PermissionMode,
                source: Swift.String? = nil
            ) {
                self.mode = mode
                self.source = source
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case mode
                case source
            }
        }

        /// Servo refuses it whatever the entries say, for the reason given.
        public struct Guard: Codable, Hashable, Sendable {
            public var reason: Swift.String

            public init(
                reason: Swift.String
            ) {
                self.reason = reason
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case reason
            }
        }

        /// The command begins work of its own, such as a workflow, which the owner is asked
        /// about in every mode.
        public struct Start: Codable, Hashable, Sendable {
            /// What would begin, a line each.
            public var about: [Swift.String]
            /// What they are asked.
            public var question: Swift.String

            public init(
                about: [Swift.String],
                question: Swift.String
            ) {
                self.about = about
                self.question = question
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case about
                case question
            }
        }

        /// The mode is `auto`, and the reviewer did not let it run.
        public struct Reviewer: Codable, Hashable, Sendable {
            /// There was no answer to the review, so nothing says the command is risky.
            public var failed: Swift.Bool
            /// How many commands were flagged since the owner's last message, this one
            /// included.
            public var flagged: Swift.Int
            /// Why it was flagged, or what went wrong with the review.
            public var reason: Swift.String

            public init(
                failed: Swift.Bool,
                flagged: Swift.Int,
                reason: Swift.String
            ) {
                self.failed = failed
                self.flagged = flagged
                self.reason = reason
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case failed
                case flagged
                case reason
            }
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case type
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            switch try box.decode(Swift.String.self, forKey: .type) {
            case "entry": self = .entry(try Entry(from: decoder))
            case "mode": self = .mode(try Mode(from: decoder))
            case "guard": self = .`guard`(try Guard(from: decoder))
            case "start": self = .start(try Start(from: decoder))
            case "reviewer": self = .reviewer(try Reviewer(from: decoder))
            default: self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .entry(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("entry", forKey: .type)
                try it.encode(to: encoder)
            case .mode(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("mode", forKey: .type)
                try it.encode(to: encoder)
            case .`guard`(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("guard", forKey: .type)
                try it.encode(to: encoder)
            case .start(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("start", forKey: .type)
                try it.encode(to: encoder)
            case .reviewer(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("reviewer", forKey: .type)
                try it.encode(to: encoder)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// What a session would make of a line, which it is told without running it.
    public struct PermissionCheck: Codable, Hashable, Sendable {
        public var parts: [Servo.PermissionCheckPart]
        /// The mode is `auto`, and the reviewer would decide.
        public var reviewed: Swift.Bool
        /// Why the line cannot be read, when it would be asked about for that.
        public var unreadable: Swift.String?
        /// The strictest of its parts.
        public var verdict: Servo.PermissionVerdict

        public init(
            parts: [Servo.PermissionCheckPart] = [],
            reviewed: Swift.Bool = false,
            unreadable: Swift.String? = nil,
            verdict: Servo.PermissionVerdict
        ) {
            self.parts = parts
            self.reviewed = reviewed
            self.unreadable = unreadable
            self.verdict = verdict
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case parts
            case reviewed
            case unreadable
            case verdict
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            parts = try box.decodeIfPresent([Servo.PermissionCheckPart].self, forKey: .parts) ?? []
            reviewed = try box.decodeIfPresent(Swift.Bool.self, forKey: .reviewed) ?? false
            unreadable = try box.decodeIfPresent(Swift.String.self, forKey: .unreadable)
            verdict = try box.decode(Servo.PermissionVerdict.self, forKey: .verdict)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if parts != [] { try box.encode(parts, forKey: .parts) }
            if reviewed != false { try box.encode(reviewed, forKey: .reviewed) }
            try box.encodeIfPresent(unreadable, forKey: .unreadable)
            try box.encode(verdict, forKey: .verdict)
        }
    }

    /// One command of a line, or one file it names.
    public struct PermissionCheckPart: Codable, Hashable, Sendable {
        /// How a file is used. Absent for a command.
        public var access: Servo.PermissionAccess?
        /// What decided it. An entry with no source is something the owner allowed for the
        /// session. Absent for a command that runs because it only reads, or only touches
        /// the session.
        public var cause: Servo.PermissionCause?
        /// The command's words, with `...` for one known only when it runs. For a file, its
        /// absolute path.
        public var text: Swift.String
        public var verdict: Servo.PermissionVerdict

        public init(
            access: Servo.PermissionAccess? = nil,
            cause: Servo.PermissionCause? = nil,
            text: Swift.String,
            verdict: Servo.PermissionVerdict
        ) {
            self.access = access
            self.cause = cause
            self.text = text
            self.verdict = verdict
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case access
            case cause
            case text
            case verdict
        }
    }

    /// How a permission question was answered.
    public enum PermissionDecision: RawRepresentable, Codable, Hashable, Sendable {
        /// The line does not run.
        case deny
        /// This line runs.
        case once
        /// It runs, and the session remembers what was allowed.
        case session
        /// It runs, and the user config holds an `allow` entry for it.
        case always
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "deny": self = .deny
            case "once": self = .once
            case "session": self = .session
            case "always": self = .always
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .deny: "deny"
            case .once: "once"
            case .session: "session"
            case .always: "always"
            case .newer(let word): word
            }
        }
    }

    /// One entry in force, and where it was written.
    public struct PermissionEntry: Codable, Hashable, Sendable {
        public var pattern: Servo.PermissionPattern
        /// The file that holds it, or `-c`. Absent when it is known only to this
        /// session.
        public var source: Swift.String?
        public var verdict: Servo.PermissionVerdict

        public init(
            pattern: Servo.PermissionPattern,
            source: Swift.String? = nil,
            verdict: Servo.PermissionVerdict
        ) {
            self.pattern = pattern
            self.source = source
            self.verdict = verdict
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case pattern
            case source
            case verdict
        }
    }

    /// Identifies one permission question, so an answer applies to that question
    /// and no other.
    public struct PermissionId: RawRepresentable, Codable, Hashable, Sendable {
        public var rawValue: Swift.String

        public init(rawValue: Swift.String) {
            self.rawValue = rawValue
        }
    }

    /// One command in a line, or one file it names, and what was decided about it.
    public struct PermissionItem: Codable, Hashable, Sendable {
        public var access: Servo.PermissionAccess?
        public var cause: Servo.PermissionCause
        /// Where that part ends.
        public var end: Swift.Int?
        public var kind: Servo.PermissionKind
        /// The file, absolute. Absent for a command.
        public var path: Swift.String?
        /// Where the part that raised it starts in the recorded line, in bytes.
        /// Absent when the part is not in the line as written, such as a command
        /// inside a quoted `bash -c`.
        public var start: Swift.Int?
        /// The glob offered for "this session" and "always". Absent when no glob can
        /// describe the item.
        public var suggested: Swift.String?
        public var verdict: Servo.PermissionVerdict
        /// The command's words with quotes removed. A word that is only known when
        /// the line runs, such as `$X`, is `null`. Empty for a file.
        public var words: [Swift.String?]

        public init(
            access: Servo.PermissionAccess? = nil,
            cause: Servo.PermissionCause,
            end: Swift.Int? = nil,
            kind: Servo.PermissionKind,
            path: Swift.String? = nil,
            start: Swift.Int? = nil,
            suggested: Swift.String? = nil,
            verdict: Servo.PermissionVerdict,
            words: [Swift.String?] = []
        ) {
            self.access = access
            self.cause = cause
            self.end = end
            self.kind = kind
            self.path = path
            self.start = start
            self.suggested = suggested
            self.verdict = verdict
            self.words = words
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case access
            case cause
            case end
            case kind
            case path
            case start
            case suggested
            case verdict
            case words
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            access = try box.decodeIfPresent(Servo.PermissionAccess.self, forKey: .access)
            cause = try box.decode(Servo.PermissionCause.self, forKey: .cause)
            end = try box.decodeIfPresent(Swift.Int.self, forKey: .end)
            kind = try box.decode(Servo.PermissionKind.self, forKey: .kind)
            path = try box.decodeIfPresent(Swift.String.self, forKey: .path)
            start = try box.decodeIfPresent(Swift.Int.self, forKey: .start)
            suggested = try box.decodeIfPresent(Swift.String.self, forKey: .suggested)
            verdict = try box.decode(Servo.PermissionVerdict.self, forKey: .verdict)
            words = try box.decodeIfPresent([Swift.String?].self, forKey: .words) ?? []
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(access, forKey: .access)
            try box.encode(cause, forKey: .cause)
            try box.encodeIfPresent(end, forKey: .end)
            try box.encode(kind, forKey: .kind)
            try box.encodeIfPresent(path, forKey: .path)
            try box.encodeIfPresent(start, forKey: .start)
            try box.encodeIfPresent(suggested, forKey: .suggested)
            try box.encode(verdict, forKey: .verdict)
            if words != [] { try box.encode(words, forKey: .words) }
        }
    }

    /// What a pattern or an item is about.
    public enum PermissionKind: RawRepresentable, Codable, Hashable, Sendable {
        /// What a pattern or an item is about.
        case command
        /// What a pattern or an item is about.
        case file
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "command": self = .command
            case "file": self = .file
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .command: "command"
            case .file: "file"
            case .newer(let word): word
            }
        }
    }

    /// What happens to a command that no entry decides.
    ///
    /// Ordered from loosest to strictest, so the stricter of two is their maximum.
    public enum PermissionMode: RawRepresentable, Codable, Hashable, Sendable {
        /// It runs.
        case all
        /// A model reviews it, and the owner is asked about what it keeps flagging.
        case auto
        /// The owner is asked.
        case manual
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "all": self = .all
            case "auto": self = .auto
            case "manual": self = .manual
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .all: "all"
            case .auto: "auto"
            case .manual: "manual"
            case .newer(let word): word
            }
        }
    }

    /// Where a session's mode came from.
    public enum PermissionModeSource: Codable, Hashable, Sendable {
        /// Nothing set one.
        case `default`
        /// The config file named, or `-c`.
        case config(Swift.String)
        /// The owner chose it for this session.
        case session
        /// The session that started this one.
        case parent
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        private enum CodingKeys: Swift.String, CodingKey {
            case config
        }

        public init(from decoder: any Decoder) throws {
            let whole = try decoder.singleValueContainer()
            if let word = try? whole.decode(Swift.String.self) {
                switch word {
                case "default": self = .`default`
                case "session": self = .session
                case "parent": self = .parent
                default: self = .newer(.string(word))
                }
                return
            }
            let box = try decoder.container(keyedBy: CodingKeys.self)
            if box.contains(.config) {
                self = .config(try box.decode(Swift.String.self, forKey: .config))
            } else {
                self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .`default`:
                var box = encoder.singleValueContainer()
                try box.encode("default")
            case .config(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(it, forKey: .config)
            case .session:
                var box = encoder.singleValueContainer()
                try box.encode("session")
            case .parent:
                var box = encoder.singleValueContainer()
                try box.encode("parent")
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// A glob the owner allowed, for a command or for one kind of access to a file.
    public struct PermissionPattern: Codable, Hashable, Sendable {
        /// Set for a file, absent for a command.
        public var access: Servo.PermissionAccess?
        public var kind: Servo.PermissionKind
        public var pattern: Swift.String

        public init(
            access: Servo.PermissionAccess? = nil,
            kind: Servo.PermissionKind,
            pattern: Swift.String
        ) {
            self.access = access
            self.kind = kind
            self.pattern = pattern
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case access
            case kind
            case pattern
        }
    }

    /// What decides a session's commands right now.
    public struct PermissionReport: Codable, Hashable, Sendable {
        /// What Servo refuses by itself in every mode, one kind of command each.
        public var alwaysRefused: [Swift.String]
        /// What the owner allowed for this session.
        public var answers: [Servo.PermissionPattern]
        public var entries: [Servo.PermissionEntry]
        /// Whether the sandbox also holds the file rules while a command runs.
        /// Without it they are checked only where a command names a path.
        public var filesEnforced: Swift.Bool
        /// Local ports the owner allowed for this session or for this project.
        public var localPorts: Servo.LocalPortGrants?
        public var mode: Servo.PermissionMode
        public var modeSource: Servo.PermissionModeSource
        /// The mode a project file asks for, when the owner chose another.
        public var projectMode: Servo.ProjectMode?
        /// The built-in commands that run without a question in `manual`, with the
        /// options that only read. Empty when the list is off.
        public var readOnlyCommands: [Swift.String]
        /// The model that reviews commands in `auto`, whichever mode the session is in.
        public var reviewer: Servo.ReviewerReport?

        public init(
            alwaysRefused: [Swift.String] = [],
            answers: [Servo.PermissionPattern] = [],
            entries: [Servo.PermissionEntry] = [],
            filesEnforced: Swift.Bool,
            localPorts: Servo.LocalPortGrants? = nil,
            mode: Servo.PermissionMode,
            modeSource: Servo.PermissionModeSource,
            projectMode: Servo.ProjectMode? = nil,
            readOnlyCommands: [Swift.String] = [],
            reviewer: Servo.ReviewerReport? = nil
        ) {
            self.alwaysRefused = alwaysRefused
            self.answers = answers
            self.entries = entries
            self.filesEnforced = filesEnforced
            self.localPorts = localPorts
            self.mode = mode
            self.modeSource = modeSource
            self.projectMode = projectMode
            self.readOnlyCommands = readOnlyCommands
            self.reviewer = reviewer
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case alwaysRefused = "always_refused"
            case answers
            case entries
            case filesEnforced = "files_enforced"
            case localPorts = "local_ports"
            case mode
            case modeSource = "mode_source"
            case projectMode = "project_mode"
            case readOnlyCommands = "read_only_commands"
            case reviewer
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            alwaysRefused = try box.decodeIfPresent([Swift.String].self, forKey: .alwaysRefused) ?? []
            answers = try box.decodeIfPresent([Servo.PermissionPattern].self, forKey: .answers) ?? []
            entries = try box.decodeIfPresent([Servo.PermissionEntry].self, forKey: .entries) ?? []
            filesEnforced = try box.decode(Swift.Bool.self, forKey: .filesEnforced)
            localPorts = try box.decodeIfPresent(Servo.LocalPortGrants.self, forKey: .localPorts)
            mode = try box.decode(Servo.PermissionMode.self, forKey: .mode)
            modeSource = try box.decode(Servo.PermissionModeSource.self, forKey: .modeSource)
            projectMode = try box.decodeIfPresent(Servo.ProjectMode.self, forKey: .projectMode)
            readOnlyCommands = try box.decodeIfPresent([Swift.String].self, forKey: .readOnlyCommands) ?? []
            reviewer = try box.decodeIfPresent(Servo.ReviewerReport.self, forKey: .reviewer)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if alwaysRefused != [] { try box.encode(alwaysRefused, forKey: .alwaysRefused) }
            if answers != [] { try box.encode(answers, forKey: .answers) }
            if entries != [] { try box.encode(entries, forKey: .entries) }
            try box.encode(filesEnforced, forKey: .filesEnforced)
            try box.encodeIfPresent(localPorts, forKey: .localPorts)
            try box.encode(mode, forKey: .mode)
            try box.encode(modeSource, forKey: .modeSource)
            try box.encodeIfPresent(projectMode, forKey: .projectMode)
            if readOnlyCommands != [] { try box.encode(readOnlyCommands, forKey: .readOnlyCommands) }
            try box.encodeIfPresent(reviewer, forKey: .reviewer)
        }
    }

    /// What an entry says about what it matches.
    ///
    /// Ordered from loosest to strictest: the strictest match wins, whatever order
    /// the entries were written in.
    public enum PermissionVerdict: RawRepresentable, Codable, Hashable, Sendable {
        /// What an entry says about what it matches.
        ///
        /// Ordered from loosest to strictest: the strictest match wins, whatever order
        /// the entries were written in.
        case allow
        /// What an entry says about what it matches.
        ///
        /// Ordered from loosest to strictest: the strictest match wins, whatever order
        /// the entries were written in.
        case ask
        /// What an entry says about what it matches.
        ///
        /// Ordered from loosest to strictest: the strictest match wins, whatever order
        /// the entries were written in.
        case deny
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "allow": self = .allow
            case "ask": self = .ask
            case "deny": self = .deny
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .allow: "allow"
            case .ask: "ask"
            case .deny: "deny"
            case .newer(let word): word
            }
        }
    }

    /// Whether the session is at work.
    public enum Phase: RawRepresentable, Codable, Hashable, Sendable {
        case idle
        case working
        /// The session has ended and the connection closes next. One that closes with no
        /// `ended` before it has lost its host.
        case ended
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "idle": self = .idle
            case "working": self = .working
            case "ended": self = .ended
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .idle: "idle"
            case .working: "working"
            case .ended: "ended"
            case .newer(let word): word
            }
        }
    }

    /// One row of a picker a slash command asks the frontend to show.
    public struct PickItem: Codable, Hashable, Sendable {
        /// The second line, when there is something more to say than the label.
        public var detail: Swift.String?
        /// What the row says: one line, already formatted by the command.
        public var label: Swift.String
        /// A column the row is known by, drawn at the right edge and dimmed: the id
        /// of what the label names. It gives up width before the label does.
        public var trailing: Swift.String?

        public init(
            detail: Swift.String? = nil,
            label: Swift.String,
            trailing: Swift.String? = nil
        ) {
            self.detail = detail
            self.label = label
            self.trailing = trailing
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case detail
            case label
            case trailing
        }
    }

    /// Show the models a slash command offers, and answer with the one the person chose.
    public struct PickModel: Codable, Hashable, Sendable {
        public var offers: Servo.ModelOffers

        public init(
            offers: Servo.ModelOffers
        ) {
            self.offers = offers
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case offers
        }
    }

    /// The parameters of `METHOD_UI_PICK`.
    public struct PickParams: Codable, Hashable, Sendable {
        public var items: [Servo.PickItem]
        public var sessionId: Servo.SessionId
        public var title: Swift.String

        public init(
            items: [Servo.PickItem],
            sessionId: Servo.SessionId,
            title: Swift.String
        ) {
            self.items = items
            self.sessionId = sessionId
            self.title = title
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case items
            case sessionId = "session_id"
            case title
        }
    }

    /// The result of `METHOD_UI_PICK`.
    public struct PickResult: Codable, Hashable, Sendable {
        /// The row chosen, counted from zero; absent when the person backed out.
        public var index: Swift.Int?

        public init(
            index: Swift.Int? = nil
        ) {
            self.index = index
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case index
        }
    }

    /// A part of one message that is too long for a line.
    ///
    /// The parts of a message share an `id` and arrive in order, with other messages
    /// between them. Joined, `data` is the message's JSON.
    public struct Piece: Codable, Hashable, Sendable {
        public var data: Swift.String
        /// The sender's number for the message.
        public var id: Swift.UInt64
        /// Whether the message is whole now.
        public var last: Swift.Bool

        public init(
            data: Swift.String,
            id: Swift.UInt64,
            last: Swift.Bool = false
        ) {
            self.data = data
            self.id = id
            self.last = last
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case data
            case id
            case last
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            data = try box.decode(Swift.String.self, forKey: .data)
            id = try box.decode(Swift.UInt64.self, forKey: .id)
            last = try box.decodeIfPresent(Swift.Bool.self, forKey: .last) ?? false
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(data, forKey: .data)
            try box.encode(id, forKey: .id)
            if last != false { try box.encode(last, forKey: .last) }
        }
    }

    /// Pin a session, or stop that. It only says that lists show it first: what keeps its files is
    /// `KeepSession`.
    public struct PinSession: Codable, Hashable, Sendable {
        public var id: Servo.SessionId
        public var pinned: Swift.Bool

        public init(
            id: Servo.SessionId,
            pinned: Swift.Bool
        ) {
            self.id = id
            self.pinned = pinned
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case id
            case pinned
        }
    }

    /// Settle where the session goes on, which a surface asks right before the first message
    /// it sends. A new session can move to a worktree of its own then, as another session of the
    /// same host.
    ///
    /// Whatever else is sent to the session waits until that is settled and goes to the session
    /// that is left. Asked again, it answers the same. If it fails, nothing has moved, and the
    /// next one that asks tries again.
    public struct Place: Codable, Hashable, Sendable {
        /// The session that the next message of this client was typed in, when this one took its
        /// place. What the message names is read there.
        public var from: Servo.SessionId?

        public init(
            from: Servo.SessionId? = nil
        ) {
            self.from = from
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case from
        }
    }

    public struct PluginRef: Codable, Hashable, Sendable {
        public var id: Swift.String
        public var version: Swift.String

        public init(
            id: Swift.String,
            version: Swift.String
        ) {
            self.id = id
            self.version = version
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case id
            case version
        }
    }

    /// One entry of the policy a reviewer goes by, in the owner's words.
    public struct PolicyEntry: Codable, Hashable, Sendable {
        /// The file that holds it, or `-c`.
        public var source: Swift.String?
        public var text: Swift.String

        public init(
            source: Swift.String? = nil,
            text: Swift.String
        ) {
            self.source = source
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case source
            case text
        }
    }

    /// Say how much it counts from here on that this client is connected. One that goes from a
    /// surface to something else leaves, as with `Leave`, and stays connected.
    public struct Present: Codable, Hashable, Sendable {
        public var `as`: Servo.ClientKind
        /// As in `Hello`, for a client that becomes a surface.
        public var env: Servo.SurfaceEnv?
        /// Whether its owner has the session in view, which only a surface can say. A surface
        /// that never said has it in view.
        public var inView: Swift.Bool
        /// What it means when the connection ends without a word. `session.on_disconnect` says
        /// so when this does not.
        public var onLost: Servo.OnLost?

        public init(
            `as`: Servo.ClientKind,
            env: Servo.SurfaceEnv? = nil,
            inView: Swift.Bool,
            onLost: Servo.OnLost? = nil
        ) {
            self.as = `as`
            self.env = env
            self.inView = inView
            self.onLost = onLost
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case `as`
            case env
            case inView = "in_view"
            case onLost = "on_lost"
        }
    }

    /// Say how much it counts from here on that this app has a session open.
    public struct PresentSession: Codable, Hashable, Sendable {
        /// A change to `Shown::Preview` is leaving, as closing the session is.
        public var `as`: Servo.Shown
        public var handle: Swift.String
        /// Whether the owner has the session in view, for a `Shown::Surface`.
        public var inView: Swift.Bool

        public init(
            `as`: Servo.Shown,
            handle: Swift.String,
            inView: Swift.Bool
        ) {
            self.as = `as`
            self.handle = handle
            self.inView = inView
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case `as`
            case handle
            case inView = "in_view"
        }
    }

    /// How a frontend should present a workspace's session.
    ///
    /// A resumed session runs where it was stored, so its surface reads the
    /// presentation settings of that workspace rather than those of the directory the
    /// resume was typed in.
    public struct Presentation: Codable, Hashable, Sendable {
        /// How much of a command the surface shows by default.
        public var commands: Servo.CommandLevel
        /// Whether changed lines are filled with a color where they are shown.
        public var diffTint: Swift.Bool
        /// How keys edit the line in the prompt field.
        public var editingMode: Servo.EditingMode
        /// How the keys that the surface teaches are named.
        public var keyNames: Servo.KeyNames
        /// What an empty conversation has behind it.
        public var logo: Servo.Logo
        /// The most options a completion list shows at once, or 0 for no list.
        public var maxCompletions: Swift.Int
        /// The most columns the conversation takes, or `None` for all there are.
        public var maxWidth: Swift.Int?
        /// Whether new text fades in, and what is only news fades out.
        public var motion: Swift.Bool
        /// What the person is told while they look elsewhere, and how. A host from before it
        /// had this says nothing of it.
        public var notifications: Servo.Notifications?
        /// The lights around the prompt.
        public var promptLights: Servo.PromptLights
        /// Whether misspelled words of a message are marked.
        public var spelling: Swift.Bool
        /// What a line sent while a turn runs does by default.
        public var submitWhileRunning: Servo.SubmitWhileRunning
        /// Whether the terminal's tab says how the session stands.
        public var tabStatus: Swift.Bool
        /// How much of a thought the surface shows while the model has it.
        public var thinking: Servo.ThinkingVerbosity
        /// Whether an empty conversation shows a tip.
        public var tips: Swift.Bool
        /// How much working the transcript folds into a summary.
        public var transcript: Servo.TranscriptVerbosity

        public init(
            commands: Servo.CommandLevel,
            diffTint: Swift.Bool = true,
            editingMode: Servo.EditingMode,
            keyNames: Servo.KeyNames = Servo.KeyNames.auto,
            logo: Servo.Logo = Servo.Logo.moving,
            maxCompletions: Swift.Int = 8,
            maxWidth: Swift.Int? = nil,
            motion: Swift.Bool = true,
            notifications: Servo.Notifications? = nil,
            promptLights: Servo.PromptLights = Servo.PromptLights.monotone,
            spelling: Swift.Bool = true,
            submitWhileRunning: Servo.SubmitWhileRunning,
            tabStatus: Swift.Bool = true,
            thinking: Servo.ThinkingVerbosity = Servo.ThinkingVerbosity.line,
            tips: Swift.Bool = true,
            transcript: Servo.TranscriptVerbosity
        ) {
            self.commands = commands
            self.diffTint = diffTint
            self.editingMode = editingMode
            self.keyNames = keyNames
            self.logo = logo
            self.maxCompletions = maxCompletions
            self.maxWidth = maxWidth
            self.motion = motion
            self.notifications = notifications
            self.promptLights = promptLights
            self.spelling = spelling
            self.submitWhileRunning = submitWhileRunning
            self.tabStatus = tabStatus
            self.thinking = thinking
            self.tips = tips
            self.transcript = transcript
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case commands
            case diffTint = "diff_tint"
            case editingMode = "editing_mode"
            case keyNames = "key_names"
            case logo
            case maxCompletions = "max_completions"
            case maxWidth = "max_width"
            case motion
            case notifications
            case promptLights = "prompt_lights"
            case spelling
            case submitWhileRunning = "submit_while_running"
            case tabStatus = "tab_status"
            case thinking
            case tips
            case transcript
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            commands = try box.decode(Servo.CommandLevel.self, forKey: .commands)
            diffTint = try box.decodeIfPresent(Swift.Bool.self, forKey: .diffTint) ?? true
            editingMode = try box.decode(Servo.EditingMode.self, forKey: .editingMode)
            keyNames = try box.decodeIfPresent(Servo.KeyNames.self, forKey: .keyNames) ?? Servo.KeyNames.auto
            logo = try box.decodeIfPresent(Servo.Logo.self, forKey: .logo) ?? Servo.Logo.moving
            maxCompletions = try box.decodeIfPresent(Swift.Int.self, forKey: .maxCompletions) ?? 8
            maxWidth = try box.decodeIfPresent(Swift.Int.self, forKey: .maxWidth)
            motion = try box.decodeIfPresent(Swift.Bool.self, forKey: .motion) ?? true
            notifications = try box.decodeIfPresent(Servo.Notifications.self, forKey: .notifications)
            promptLights = try box.decodeIfPresent(Servo.PromptLights.self, forKey: .promptLights) ?? Servo.PromptLights.monotone
            spelling = try box.decodeIfPresent(Swift.Bool.self, forKey: .spelling) ?? true
            submitWhileRunning = try box.decode(Servo.SubmitWhileRunning.self, forKey: .submitWhileRunning)
            tabStatus = try box.decodeIfPresent(Swift.Bool.self, forKey: .tabStatus) ?? true
            thinking = try box.decodeIfPresent(Servo.ThinkingVerbosity.self, forKey: .thinking) ?? Servo.ThinkingVerbosity.line
            tips = try box.decodeIfPresent(Swift.Bool.self, forKey: .tips) ?? true
            transcript = try box.decode(Servo.TranscriptVerbosity.self, forKey: .transcript)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(commands, forKey: .commands)
            if diffTint != true { try box.encode(diffTint, forKey: .diffTint) }
            try box.encode(editingMode, forKey: .editingMode)
            if keyNames != Servo.KeyNames.auto { try box.encode(keyNames, forKey: .keyNames) }
            if logo != Servo.Logo.moving { try box.encode(logo, forKey: .logo) }
            if maxCompletions != 8 { try box.encode(maxCompletions, forKey: .maxCompletions) }
            try box.encodeIfPresent(maxWidth, forKey: .maxWidth)
            if motion != true { try box.encode(motion, forKey: .motion) }
            try box.encodeIfPresent(notifications, forKey: .notifications)
            if promptLights != Servo.PromptLights.monotone { try box.encode(promptLights, forKey: .promptLights) }
            if spelling != true { try box.encode(spelling, forKey: .spelling) }
            try box.encode(submitWhileRunning, forKey: .submitWhileRunning)
            if tabStatus != true { try box.encode(tabStatus, forKey: .tabStatus) }
            if thinking != Servo.ThinkingVerbosity.line { try box.encode(thinking, forKey: .thinking) }
            if tips != true { try box.encode(tips, forKey: .tips) }
            try box.encode(transcript, forKey: .transcript)
        }
    }

    /// Read what a text comes to that is being typed in answer to an `AskOnPage`.
    public struct PreviewAnswer: Codable, Hashable, Sendable {
        public var pageId: Swift.UInt64
        public var text: Swift.String

        public init(
            pageId: Swift.UInt64,
            text: Swift.String
        ) {
            self.pageId = pageId
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case pageId = "page_id"
            case text
        }
    }

    /// Show text in the conversation, for the slash command that is running.
    public struct Print: Codable, Hashable, Sendable {
        /// What kind of note it is, for one that is styled apart.
        public var notice: Swift.String?
        /// Markdown, or a plain line when `notice` is set.
        public var text: Swift.String

        public init(
            notice: Swift.String? = nil,
            text: Swift.String
        ) {
            self.notice = notice
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case notice
            case text
        }
    }

    /// What went wrong, and what to do about it.
    public struct Problem: Codable, Hashable, Sendable {
        public var hint: Swift.String?
        public var message: Swift.String

        public init(
            hint: Swift.String? = nil,
            message: Swift.String
        ) {
            self.hint = hint
            self.message = message
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case hint
            case message
        }
    }

    /// Show what the slash command that is running is busy with.
    ///
    /// The line stands until a `Print` with the same `notice` or a warning takes its
    /// place, and no longer than the command: the answer to `RunSlash` ends it.
    public struct Progress: Codable, Hashable, Sendable {
        public var notice: Swift.String
        public var text: Swift.String

        public init(
            notice: Swift.String,
            text: Swift.String
        ) {
            self.notice = notice
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case notice
            case text
        }
    }

    /// The mode a project asks for, and where.
    public struct ProjectMode: Codable, Hashable, Sendable {
        /// The project's file that asks for it.
        public var file: Swift.String
        public var mode: Servo.PermissionMode

        public init(
            file: Swift.String,
            mode: Servo.PermissionMode
        ) {
            self.file = file
            self.mode = mode
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case file
            case mode
        }
    }

    /// Where a prompt adornment sits around the input field.
    ///
    /// The two rows adjacent to the prompt are the slots: above it and below it,
    /// each with a left edge and a right edge. A frontend draws every adornment for
    /// its slot, separated by at least one cell. Within a slot, lower
    /// `order` draws to the left of higher orders, and a
    /// right-edge group is aligned against its edge. A frontend may shed right-edge
    /// adornments on a narrow terminal.
    public enum PromptAdornmentSlot: RawRepresentable, Codable, Hashable, Sendable {
        /// Above the prompt, against the left edge, after any activity readout.
        case aboveLeft
        /// Above the prompt, against the right edge, before the total clock.
        case aboveRight
        /// Below the prompt, against the left edge.
        case belowLeft
        /// Below the prompt, against the right edge.
        case belowRight
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "above-left": self = .aboveLeft
            case "above-right": self = .aboveRight
            case "below-left": self = .belowLeft
            case "below-right": self = .belowRight
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .aboveLeft: "above-left"
            case .aboveRight: "above-right"
            case .belowLeft: "below-left"
            case .belowRight: "below-right"
            case .newer(let word): word
            }
        }
    }

    /// One styled span of a prompt adornment.
    ///
    /// Text is a single line of printable characters. A surface may flatten control
    /// characters to spaces so an adornment cannot draw outside the row it was given.
    public struct PromptAdornmentSpan: Codable, Hashable, Sendable {
        /// Whether it begins one of several things that the adornment lists. A surface that
        /// lacks the room for all of them can leave out the last ones and say how many.
        public var item: Swift.Bool
        /// The `https` address it leads to, for a surface that can open one.
        public var link: Swift.String?
        /// The semantic palette role it is drawn in.
        public var role: Servo.Role
        /// What the span says.
        public var text: Swift.String
        /// Whether it is the sign of something that goes on. A surface that has one draws its
        /// own turning sign in place of the text.
        public var turning: Swift.Bool

        public init(
            item: Swift.Bool = false,
            link: Swift.String? = nil,
            role: Servo.Role,
            text: Swift.String,
            turning: Swift.Bool = false
        ) {
            self.item = item
            self.link = link
            self.role = role
            self.text = text
            self.turning = turning
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case item
            case link
            case role
            case text
            case turning
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            item = try box.decodeIfPresent(Swift.Bool.self, forKey: .item) ?? false
            link = try box.decodeIfPresent(Swift.String.self, forKey: .link)
            role = try box.decode(Servo.Role.self, forKey: .role)
            text = try box.decode(Swift.String.self, forKey: .text)
            turning = try box.decodeIfPresent(Swift.Bool.self, forKey: .turning) ?? false
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if item != false { try box.encode(item, forKey: .item) }
            try box.encodeIfPresent(link, forKey: .link)
            try box.encode(role, forKey: .role)
            try box.encode(text, forKey: .text)
            if turning != false { try box.encode(turning, forKey: .turning) }
        }
    }

    /// What a system prompt was put together from.
    public struct PromptLayout: Codable, Hashable, Sendable {
        /// The directory the prompt names as the one to work in.
        public var cwd: Swift.String
        /// What the model can be told a change of.
        public var parts: [Servo.PromptPart]
        /// Where each contribution's block stands in the text.
        public var sections: [Servo.PromptSection]

        public init(
            cwd: Swift.String,
            parts: [Servo.PromptPart],
            sections: [Servo.PromptSection]
        ) {
            self.cwd = cwd
            self.parts = parts
            self.sections = sections
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case cwd
            case parts
            case sections
        }
    }

    /// The lights that go around the border of the terminal's prompt.
    public enum PromptLights: RawRepresentable, Codable, Hashable, Sendable {
        /// A plain border.
        case none
        /// Two lights of one color, with a trail of the same while a turn runs.
        case monotone
        /// The same lights, with a trail in the colors of the rainbow.
        case rainbow
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "none": self = .none
            case "monotone": self = .monotone
            case "rainbow": self = .rainbow
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .none: "none"
            case .monotone: "monotone"
            case .rainbow: "rainbow"
            case .newer(let word): word
            }
        }
    }

    /// One thing a system prompt says, by the hash of how it says it.
    public struct PromptPart: Codable, Hashable, Sendable {
        /// The contribution it is in, such as `skills.index`.
        public var block: Swift.String
        /// The first 16 hex digits of the text's sha256, or `entries` for a block whose
        /// text is told apart by its entries. Absent when it is no longer there.
        public var hash: Swift.String?
        /// What it is, such as `skill`. Absent for the block itself.
        public var kind: Swift.String?
        /// What tells it from the others of its kind. For a block, how its text begins.
        public var name: Swift.String

        public init(
            block: Swift.String,
            hash: Swift.String? = nil,
            kind: Swift.String? = nil,
            name: Swift.String
        ) {
            self.block = block
            self.hash = hash
            self.kind = kind
            self.name = name
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case block
            case hash
            case kind
            case name
        }
    }

    /// A session's system prompt and what it costs, for `SessionHandle::system_prompt`.
    ///
    /// The struct is `#[non_exhaustive]` so that a field added later does not stop a
    /// frontend from compiling; the session builds one from `Default` and fills it.
    public struct PromptReport: Codable, Hashable, Sendable {
        /// What the base contribution is held to.
        public var baseBudgetTokens: Swift.UInt64
        /// The estimated size of the base contribution.
        public var baseTokens: Swift.UInt64
        /// One entry per contribution in the order they render. `core.index` is the
        /// command index the model reads, and `core.base` is the part every session pays.
        /// A secret redacted from the prompt does not change what these measured.
        public var contributions: [Servo.PromptSize]
        /// The definitions `tools` measures, as the model is sent them.
        public var definitions: [Servo.ToolDefinition]
        /// Where each contribution's block stands in `Self::text`, in the order they
        /// stand, without the blank lines that join them. Empty when a redaction
        /// straddled two blocks, which leaves no range to trust, and for an agent that
        /// sends its parent's prompt as it was.
        public var sections: [Servo.PromptSection]
        /// The `budgets.system_prompt_warn_limit` the prompt is measured against.
        public var systemPromptWarnLimit: Swift.UInt64
        /// The exact text sent as the system message, after redaction.
        public var text: Swift.String
        /// One entry per tool definition sent beside the prompt. Empty for a session
        /// that was started without tools.
        public var tools: [Servo.PromptSize]
        /// The estimated size of the whole prompt, tools not included.
        public var totalTokens: Swift.UInt64
        /// What a person is told when the prompt is over that limit, and `None` when it
        /// is not.
        public var warning: Swift.String?
        /// How to resolve `Self::warning`, and `None` when there is no warning.
        public var warningHint: Swift.String?

        public init(
            baseBudgetTokens: Swift.UInt64,
            baseTokens: Swift.UInt64,
            contributions: [Servo.PromptSize],
            definitions: [Servo.ToolDefinition] = [],
            sections: [Servo.PromptSection] = [],
            systemPromptWarnLimit: Swift.UInt64,
            text: Swift.String,
            tools: [Servo.PromptSize],
            totalTokens: Swift.UInt64,
            warning: Swift.String? = nil,
            warningHint: Swift.String? = nil
        ) {
            self.baseBudgetTokens = baseBudgetTokens
            self.baseTokens = baseTokens
            self.contributions = contributions
            self.definitions = definitions
            self.sections = sections
            self.systemPromptWarnLimit = systemPromptWarnLimit
            self.text = text
            self.tools = tools
            self.totalTokens = totalTokens
            self.warning = warning
            self.warningHint = warningHint
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case baseBudgetTokens = "base_budget_tokens"
            case baseTokens = "base_tokens"
            case contributions
            case definitions
            case sections
            case systemPromptWarnLimit = "system_prompt_warn_limit"
            case text
            case tools
            case totalTokens = "total_tokens"
            case warning
            case warningHint = "warning_hint"
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            baseBudgetTokens = try box.decode(Swift.UInt64.self, forKey: .baseBudgetTokens)
            baseTokens = try box.decode(Swift.UInt64.self, forKey: .baseTokens)
            contributions = try box.decode([Servo.PromptSize].self, forKey: .contributions)
            definitions = try box.decodeIfPresent([Servo.ToolDefinition].self, forKey: .definitions) ?? []
            sections = try box.decodeIfPresent([Servo.PromptSection].self, forKey: .sections) ?? []
            systemPromptWarnLimit = try box.decode(Swift.UInt64.self, forKey: .systemPromptWarnLimit)
            text = try box.decode(Swift.String.self, forKey: .text)
            tools = try box.decode([Servo.PromptSize].self, forKey: .tools)
            totalTokens = try box.decode(Swift.UInt64.self, forKey: .totalTokens)
            warning = try box.decodeIfPresent(Swift.String.self, forKey: .warning)
            warningHint = try box.decodeIfPresent(Swift.String.self, forKey: .warningHint)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(baseBudgetTokens, forKey: .baseBudgetTokens)
            try box.encode(baseTokens, forKey: .baseTokens)
            try box.encode(contributions, forKey: .contributions)
            if definitions != [] { try box.encode(definitions, forKey: .definitions) }
            if sections != [] { try box.encode(sections, forKey: .sections) }
            try box.encode(systemPromptWarnLimit, forKey: .systemPromptWarnLimit)
            try box.encode(text, forKey: .text)
            try box.encode(tools, forKey: .tools)
            try box.encode(totalTokens, forKey: .totalTokens)
            try box.encodeIfPresent(warning, forKey: .warning)
            try box.encodeIfPresent(warningHint, forKey: .warningHint)
        }
    }

    /// Where one contribution's block stands in a system prompt.
    ///
    /// Built with `PromptSection::new`: the struct is `#[non_exhaustive]` so that a
    /// field added later does not stop a frontend from compiling.
    public struct PromptSection: Codable, Hashable, Sendable {
        /// The byte after the block's last.
        public var end: Swift.Int
        /// The contribution id, such as `core.base`. One that rendered two blocks is
        /// named by two sections.
        public var id: Swift.String
        /// The byte of the text the block begins at.
        public var start: Swift.Int

        public init(
            end: Swift.Int,
            id: Swift.String,
            start: Swift.Int
        ) {
            self.end = end
            self.id = id
            self.start = start
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case end
            case id
            case start
        }
    }

    /// What one named part of the prompt, or of the tool schema, costs.
    ///
    /// Built with `PromptSize::new`: the struct is `#[non_exhaustive]` so that a field
    /// added later does not stop a frontend from compiling.
    public struct PromptSize: Codable, Hashable, Sendable {
        /// Bytes of rendered text, or of the tool's JSON.
        public var bytes: Swift.Int
        /// What the part is: a contribution id such as `core.base`, or a tool's name.
        public var id: Swift.String
        /// The estimated tokens for those bytes. An estimate, not a tokenizer's count.
        public var tokens: Swift.UInt64

        public init(
            bytes: Swift.Int,
            id: Swift.String,
            tokens: Swift.UInt64
        ) {
            self.bytes = bytes
            self.id = id
            self.tokens = tokens
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case bytes
            case id
            case tokens
        }
    }

    /// What plugins draw around the prompt field.
    public struct PromptState: Codable, Hashable, Sendable {
        /// The adornments that have something to draw, in registration order. Whatever
        /// moves in one is the client's to animate.
        public var adornments: [Servo.Adornment]
        /// The first status a plugin has to show.
        public var status: Swift.String?

        public init(
            adornments: [Servo.Adornment] = [],
            status: Swift.String? = nil
        ) {
            self.adornments = adornments
            self.status = status
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case adornments
            case status
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            adornments = try box.decodeIfPresent([Servo.Adornment].self, forKey: .adornments) ?? []
            status = try box.decodeIfPresent(Swift.String.self, forKey: .status)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if adornments != [] { try box.encode(adornments, forKey: .adornments) }
            try box.encodeIfPresent(status, forKey: .status)
        }
    }

    public struct Prompts: Codable, Hashable, Sendable {
        /// At most 1,000, the newest last.
        public var prompts: [Swift.String]

        public init(
            prompts: [Swift.String]
        ) {
            self.prompts = prompts
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case prompts
        }
    }

    /// A provider that was added.
    public struct ProviderAdded: Codable, Hashable, Sendable {
        public var name: Swift.String
        /// The config file that names it now.
        public var path: Swift.String

        public init(
            name: Swift.String,
            path: Swift.String
        ) {
            self.name = name
            self.path = path
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case name
            case path
        }
    }

    /// What a provider that answered said.
    public struct ProviderChecked: Codable, Hashable, Sendable {
        /// Its models, newest first, or none when it has no list.
        public var models: [Servo.OfferedModel]
        /// What the person has to know, such as that the key was not checked.
        public var note: Swift.String?

        public init(
            models: [Servo.OfferedModel],
            note: Swift.String? = nil
        ) {
            self.models = models
            self.note = note
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case models
            case note
        }
    }

    /// A provider that can be set up.
    public struct ProviderChoice: Codable, Hashable, Sendable {
        /// The API to ask it over, for one that is not built in.
        public var api: Swift.String?
        /// Where it is, or empty when that has to be asked. It can hold blanks to fill in,
        /// such as `https://${ACCOUNT}.example.com`.
        public var baseUrl: Swift.String
        /// The variables its key is usually in.
        public var keyEnv: [Swift.String]
        /// Those of them that are set.
        public var keyEnvSet: [Swift.String]
        /// It is a server on this machine, which needs no key.
        public var local: Swift.Bool
        /// What the config would call it, which is a name that is free.
        public var name: Swift.String
        /// The built-in provider it is, if it is one.
        public var preset: Swift.String?
        /// It answered just now.
        public var running: Swift.Bool
        /// It is reached through a program that is signed in on its own, so it is asked for
        /// no key.
        public var signsIn: Swift.Bool
        /// What it calls itself.
        public var title: Swift.String
        /// It comes from the public catalog, so nobody has tried it with Servo.
        public var untested: Swift.Bool

        public init(
            api: Swift.String? = nil,
            baseUrl: Swift.String,
            keyEnv: [Swift.String] = [],
            keyEnvSet: [Swift.String] = [],
            local: Swift.Bool = false,
            name: Swift.String,
            preset: Swift.String? = nil,
            running: Swift.Bool = false,
            signsIn: Swift.Bool = false,
            title: Swift.String,
            untested: Swift.Bool = false
        ) {
            self.api = api
            self.baseUrl = baseUrl
            self.keyEnv = keyEnv
            self.keyEnvSet = keyEnvSet
            self.local = local
            self.name = name
            self.preset = preset
            self.running = running
            self.signsIn = signsIn
            self.title = title
            self.untested = untested
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case api
            case baseUrl = "base_url"
            case keyEnv = "key_env"
            case keyEnvSet = "key_env_set"
            case local
            case name
            case preset
            case running
            case signsIn = "signs_in"
            case title
            case untested
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            api = try box.decodeIfPresent(Swift.String.self, forKey: .api)
            baseUrl = try box.decode(Swift.String.self, forKey: .baseUrl)
            keyEnv = try box.decodeIfPresent([Swift.String].self, forKey: .keyEnv) ?? []
            keyEnvSet = try box.decodeIfPresent([Swift.String].self, forKey: .keyEnvSet) ?? []
            local = try box.decodeIfPresent(Swift.Bool.self, forKey: .local) ?? false
            name = try box.decode(Swift.String.self, forKey: .name)
            preset = try box.decodeIfPresent(Swift.String.self, forKey: .preset)
            running = try box.decodeIfPresent(Swift.Bool.self, forKey: .running) ?? false
            signsIn = try box.decodeIfPresent(Swift.Bool.self, forKey: .signsIn) ?? false
            title = try box.decode(Swift.String.self, forKey: .title)
            untested = try box.decodeIfPresent(Swift.Bool.self, forKey: .untested) ?? false
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(api, forKey: .api)
            try box.encode(baseUrl, forKey: .baseUrl)
            if keyEnv != [] { try box.encode(keyEnv, forKey: .keyEnv) }
            if keyEnvSet != [] { try box.encode(keyEnvSet, forKey: .keyEnvSet) }
            if local != false { try box.encode(local, forKey: .local) }
            try box.encode(name, forKey: .name)
            try box.encodeIfPresent(preset, forKey: .preset)
            if running != false { try box.encode(running, forKey: .running) }
            if signsIn != false { try box.encode(signsIn, forKey: .signsIn) }
            try box.encode(title, forKey: .title)
            if untested != false { try box.encode(untested, forKey: .untested) }
        }
    }

    /// What can be set up, and how.
    public struct ProviderChoices: Codable, Hashable, Sendable {
        /// Whether a key that is typed can be stored. Without it a key has to be in a
        /// variable.
        public var keepsKeys: Swift.Bool
        public var providers: [Servo.ProviderChoice]

        public init(
            keepsKeys: Swift.Bool,
            providers: [Servo.ProviderChoice]
        ) {
            self.keepsKeys = keepsKeys
            self.providers = providers
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case keepsKeys = "keeps_keys"
            case providers
        }
    }

    /// The configured providers.
    public struct ProviderList: Codable, Hashable, Sendable {
        /// Whether no session can start before a provider is set up, because no model is
        /// configured that a new one would ask.
        public var needsSetup: Swift.Bool
        public var providers: [Servo.ConfiguredProvider]

        public init(
            needsSetup: Swift.Bool,
            providers: [Servo.ConfiguredProvider]
        ) {
            self.needsSetup = needsSetup
            self.providers = providers
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case needsSetup = "needs_setup"
            case providers
        }
    }

    /// One provider and what it offers.
    public struct ProviderOffers: Codable, Hashable, Sendable {
        /// What a person calls it, when something says so.
        public var displayName: Swift.String?
        /// When it last listed its models, in seconds since 1970.
        public var listedAt: Swift.UInt64?
        /// Its models, newest first where that is known.
        public var models: [Servo.OfferedModel]
        /// What the config calls it.
        public var name: Swift.String
        public var state: Servo.OffersState

        public init(
            displayName: Swift.String? = nil,
            listedAt: Swift.UInt64? = nil,
            models: [Servo.OfferedModel],
            name: Swift.String,
            state: Servo.OffersState
        ) {
            self.displayName = displayName
            self.listedAt = listedAt
            self.models = models
            self.name = name
            self.state = state
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case displayName = "display_name"
            case listedAt = "listed_at"
            case models
            case name
            case state
        }
    }

    /// Provider-owned metadata attached to one message block.
    ///
    /// The harness never interprets it: a provider stores whatever its dialect
    /// needs to carry a block back on a later request, such as a thinking
    /// signature or an encrypted reasoning item, and returns it unchanged. It is
    /// part of the log because a resumed session must be able to replay the same
    /// bytes the live one sent.
    public typealias ProviderOpaque = JSONValue

    /// A provider that was removed.
    public struct ProviderRemoved: Codable, Hashable, Sendable {
        public var path: Swift.String
        /// The stored key that went with it, by name.
        public var secret: Swift.String?

        public init(
            path: Swift.String,
            secret: Swift.String? = nil
        ) {
            self.path = path
            self.secret = secret
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case path
            case secret
        }
    }

    /// A provider to check, and then to add.
    public struct ProviderSetup: Codable, Hashable, Sendable {
        /// The API, for one that is not built in.
        public var api: Swift.String?
        /// Where it is, when that is not what its preset says.
        public var baseUrl: Swift.String?
        /// The effort that model is asked for, when it is not left to the model.
        public var defaultEffort: Swift.String?
        /// The model that new sessions start on from now on.
        public var defaultModel: Swift.String?
        public var key: Servo.SetupKey?
        /// What the config calls it.
        public var name: Swift.String
        /// The permission mode that new sessions start in from now on.
        public var permissions: Servo.PermissionMode?
        public var preset: Swift.String?
        /// The model of it that reviews commands from now on.
        public var reviewer: Swift.String?

        public init(
            api: Swift.String? = nil,
            baseUrl: Swift.String? = nil,
            defaultEffort: Swift.String? = nil,
            defaultModel: Swift.String? = nil,
            key: Servo.SetupKey? = nil,
            name: Swift.String,
            permissions: Servo.PermissionMode? = nil,
            preset: Swift.String? = nil,
            reviewer: Swift.String? = nil
        ) {
            self.api = api
            self.baseUrl = baseUrl
            self.defaultEffort = defaultEffort
            self.defaultModel = defaultModel
            self.key = key
            self.name = name
            self.permissions = permissions
            self.preset = preset
            self.reviewer = reviewer
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case api
            case baseUrl = "base_url"
            case defaultEffort = "default_effort"
            case defaultModel = "default_model"
            case key
            case name
            case permissions
            case preset
            case reviewer
        }
    }

    /// A provider that answered.
    public struct ProviderTested: Codable, Hashable, Sendable {
        /// What it answered, and what is known of the models that the config names, in Markdown.
        public var markdown: Swift.String

        public init(
            markdown: Swift.String
        ) {
            self.markdown = markdown
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case markdown
        }
    }

    public enum PullState: RawRepresentable, Codable, Hashable, Sendable {
        case draft
        case open
        case merged
        case closed
        /// One that this build does not know.
        case other
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "draft": self = .draft
            case "open": self = .open
            case "merged": self = .merged
            case "closed": self = .closed
            case "other": self = .other
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .draft: "draft"
            case .open: "open"
            case .merged: "merged"
            case .closed: "closed"
            case .other: "other"
            case .newer(let word): word
            }
        }
    }

    /// What a `BlockKind::Question` asks the owner. What they answered is not in the log.
    public struct QuestionBlock: Codable, Hashable, Sendable {
        /// What each choice does, in the order of the choices. Empty when they say it themselves.
        public var about: [Swift.String]
        public var allowBlank: Swift.Bool
        public var callId: Servo.CallId
        public var choices: [Swift.String]
        /// The choice that is selected first, counted from 0.
        public var first: Swift.Int
        public var multiple: Swift.Bool
        /// Whether the choices are all there is to answer, so that no field offers more.
        public var onlyChoices: Swift.Bool
        /// Absent while it waits.
        public var outcome: Servo.QuestionOutcome?
        /// Whether the owner may answer in their own words instead of with a choice.
        public var ownWords: Swift.Bool
        /// What has to be read before it can be answered. The last of `choices` then changes
        /// nothing.
        public var page: Servo.QuestionPage?
        public var question: Swift.String
        public var questionId: Servo.QuestionId
        public var title: Swift.String?
        /// One line on what is not as usual about it, which stands out.
        public var warning: Swift.String?
        /// The workflow that the title begins with, as it is written there.
        public var workflow: Swift.String?

        public init(
            about: [Swift.String] = [],
            allowBlank: Swift.Bool = false,
            callId: Servo.CallId,
            choices: [Swift.String] = [],
            first: Swift.Int = 0,
            multiple: Swift.Bool = false,
            onlyChoices: Swift.Bool = false,
            outcome: Servo.QuestionOutcome? = nil,
            ownWords: Swift.Bool = false,
            page: Servo.QuestionPage? = nil,
            question: Swift.String,
            questionId: Servo.QuestionId,
            title: Swift.String? = nil,
            warning: Swift.String? = nil,
            workflow: Swift.String? = nil
        ) {
            self.about = about
            self.allowBlank = allowBlank
            self.callId = callId
            self.choices = choices
            self.first = first
            self.multiple = multiple
            self.onlyChoices = onlyChoices
            self.outcome = outcome
            self.ownWords = ownWords
            self.page = page
            self.question = question
            self.questionId = questionId
            self.title = title
            self.warning = warning
            self.workflow = workflow
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case about
            case allowBlank = "allow_blank"
            case callId = "call_id"
            case choices
            case first
            case multiple
            case onlyChoices = "only_choices"
            case outcome
            case ownWords = "own_words"
            case page
            case question
            case questionId = "question_id"
            case title
            case warning
            case workflow
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            about = try box.decodeIfPresent([Swift.String].self, forKey: .about) ?? []
            allowBlank = try box.decodeIfPresent(Swift.Bool.self, forKey: .allowBlank) ?? false
            callId = try box.decode(Servo.CallId.self, forKey: .callId)
            choices = try box.decodeIfPresent([Swift.String].self, forKey: .choices) ?? []
            first = try box.decodeIfPresent(Swift.Int.self, forKey: .first) ?? 0
            multiple = try box.decodeIfPresent(Swift.Bool.self, forKey: .multiple) ?? false
            onlyChoices = try box.decodeIfPresent(Swift.Bool.self, forKey: .onlyChoices) ?? false
            outcome = try box.decodeIfPresent(Servo.QuestionOutcome.self, forKey: .outcome)
            ownWords = try box.decodeIfPresent(Swift.Bool.self, forKey: .ownWords) ?? false
            page = try box.decodeIfPresent(Servo.QuestionPage.self, forKey: .page)
            question = try box.decode(Swift.String.self, forKey: .question)
            questionId = try box.decode(Servo.QuestionId.self, forKey: .questionId)
            title = try box.decodeIfPresent(Swift.String.self, forKey: .title)
            warning = try box.decodeIfPresent(Swift.String.self, forKey: .warning)
            workflow = try box.decodeIfPresent(Swift.String.self, forKey: .workflow)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if about != [] { try box.encode(about, forKey: .about) }
            if allowBlank != false { try box.encode(allowBlank, forKey: .allowBlank) }
            try box.encode(callId, forKey: .callId)
            if choices != [] { try box.encode(choices, forKey: .choices) }
            if first != 0 { try box.encode(first, forKey: .first) }
            if multiple != false { try box.encode(multiple, forKey: .multiple) }
            if onlyChoices != false { try box.encode(onlyChoices, forKey: .onlyChoices) }
            try box.encodeIfPresent(outcome, forKey: .outcome)
            if ownWords != false { try box.encode(ownWords, forKey: .ownWords) }
            try box.encodeIfPresent(page, forKey: .page)
            try box.encode(question, forKey: .question)
            try box.encode(questionId, forKey: .questionId)
            try box.encodeIfPresent(title, forKey: .title)
            try box.encodeIfPresent(warning, forKey: .warning)
            try box.encodeIfPresent(workflow, forKey: .workflow)
        }
    }

    /// Identifies one question from the model, separate from an approval.
    public struct QuestionId: RawRepresentable, Codable, Hashable, Sendable {
        public var rawValue: Swift.String

        public init(rawValue: Swift.String) {
            self.rawValue = rawValue
        }
    }

    /// What a `QuestionSection` says.
    public enum QuestionLine: Codable, Hashable, Sendable {
        /// One thing and what it is.
        case field(Field)
        /// Text exactly as it is, of any number of lines.
        case text(Text)
        /// Words of Servo's own about the rest.
        case note(Note)
        /// A line that a change adds.
        case added(Added)
        /// A line that a change takes away.
        case removed(Removed)
        /// Something that this version does not know.
        case unknown
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        /// One thing and what it is.
        public struct Field: Codable, Hashable, Sendable {
            public var name: Swift.String
            public var value: Swift.String
            /// Whether it deserves a second look.
            public var warns: Swift.Bool

            public init(
                name: Swift.String,
                value: Swift.String,
                warns: Swift.Bool = false
            ) {
                self.name = name
                self.value = value
                self.warns = warns
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case name
                case value
                case warns
            }

            public init(from decoder: any Decoder) throws {
                let box = try decoder.container(keyedBy: CodingKeys.self)
                name = try box.decode(Swift.String.self, forKey: .name)
                value = try box.decode(Swift.String.self, forKey: .value)
                warns = try box.decodeIfPresent(Swift.Bool.self, forKey: .warns) ?? false
            }

            public func encode(to encoder: any Encoder) throws {
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(name, forKey: .name)
                try box.encode(value, forKey: .value)
                if warns != false { try box.encode(warns, forKey: .warns) }
            }
        }

        /// Text exactly as it is, of any number of lines.
        public struct Text: Codable, Hashable, Sendable {
            /// The language that it is code in, such as `python`, for a surface that colors code.
            public var language: Swift.String?
            public var text: Swift.String

            public init(
                language: Swift.String? = nil,
                text: Swift.String
            ) {
                self.language = language
                self.text = text
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case language
                case text
            }
        }

        /// Words of Servo's own about the rest.
        public struct Note: Codable, Hashable, Sendable {
            public var text: Swift.String

            public init(
                text: Swift.String
            ) {
                self.text = text
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case text
            }
        }

        /// A line that a change adds.
        public struct Added: Codable, Hashable, Sendable {
            public var text: Swift.String

            public init(
                text: Swift.String
            ) {
                self.text = text
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case text
            }
        }

        /// A line that a change takes away.
        public struct Removed: Codable, Hashable, Sendable {
            public var text: Swift.String

            public init(
                text: Swift.String
            ) {
                self.text = text
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case text
            }
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case type
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            switch try box.decode(Swift.String.self, forKey: .type) {
            case "field": self = .field(try Field(from: decoder))
            case "text": self = .text(try Text(from: decoder))
            case "note": self = .note(try Note(from: decoder))
            case "added": self = .added(try Added(from: decoder))
            case "removed": self = .removed(try Removed(from: decoder))
            case "unknown": self = .unknown
            default: self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .field(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("field", forKey: .type)
                try it.encode(to: encoder)
            case .text(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("text", forKey: .type)
                try it.encode(to: encoder)
            case .note(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("note", forKey: .type)
                try it.encode(to: encoder)
            case .added(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("added", forKey: .type)
                try it.encode(to: encoder)
            case .removed(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("removed", forKey: .type)
                try it.encode(to: encoder)
            case .unknown:
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("unknown", forKey: .type)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// How the owner answered a question.
    public enum QuestionOutcome: RawRepresentable, Codable, Hashable, Sendable {
        /// The owner supplied an answer. The answer itself is command output, not
        /// part of this record.
        case answered
        /// The owner declined to answer.
        case declined
        /// The turn, call, or surface ended before an answer was resolved.
        case cancelled
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "answered": self = .answered
            case "declined": self = .declined
            case "cancelled": self = .cancelled
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .answered: "answered"
            case .declined: "declined"
            case .cancelled: "cancelled"
            case .newer(let word): word
            }
        }
    }

    /// The page of a question whose choices are only taken once it was read.
    ///
    /// The last choice is the one that changes nothing. It is selected when the page opens, and
    /// it can be taken at once. A surface takes the others only after the end of the page was on
    /// screen.
    public struct QuestionPage: Codable, Hashable, Sendable {
        /// What it is about, on one line.
        public var about: Swift.String
        /// The way to it, such as `Proposed automation` and then its name.
        public var path: [Swift.String]
        public var sections: [Servo.QuestionSection]

        public init(
            about: Swift.String,
            path: [Swift.String],
            sections: [Servo.QuestionSection]
        ) {
            self.about = about
            self.path = path
            self.sections = sections
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case about
            case path
            case sections
        }
    }

    /// The owner's reply to a pending question.
    ///
    /// Cancellation and unavailability are errors to the waiting command, not an
    /// owner reply.
    public enum QuestionReply: Codable, Hashable, Sendable {
        /// The owner's non-blank free-form answer, preserved exactly.
        case answered(Swift.String)
        /// The owner's chosen offered choices and optional non-blank free-form
        /// context. Choices are distinct and in the order submitted. With no choice, the
        /// context is the whole answer, which only a question that takes
        /// `own_words` accepts.
        case answeredChoices(AnsweredChoices)
        /// The owner declined to answer.
        case declined
        /// This surface has no way to put the question to a person. It is not a no: the model is
        /// told that it can ask in its reply instead.
        case unavailable
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        /// The owner's chosen offered choices and optional non-blank free-form
        /// context. Choices are distinct and in the order submitted. With no choice, the
        /// context is the whole answer, which only a question that takes
        /// `own_words` accepts.
        public struct AnsweredChoices: Codable, Hashable, Sendable {
            public var choices: [Swift.String]
            public var context: Swift.String?

            public init(
                choices: [Swift.String],
                context: Swift.String? = nil
            ) {
                self.choices = choices
                self.context = context
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case choices
                case context
            }
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case answered
            case answeredChoices = "answered_choices"
        }

        public init(from decoder: any Decoder) throws {
            let whole = try decoder.singleValueContainer()
            if let word = try? whole.decode(Swift.String.self) {
                switch word {
                case "declined": self = .declined
                case "unavailable": self = .unavailable
                default: self = .newer(.string(word))
                }
                return
            }
            let box = try decoder.container(keyedBy: CodingKeys.self)
            if box.contains(.answered) {
                self = .answered(try box.decode(Swift.String.self, forKey: .answered))
            } else if box.contains(.answeredChoices) {
                self = .answeredChoices(try box.decode(AnsweredChoices.self, forKey: .answeredChoices))
            } else {
                self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .answered(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(it, forKey: .answered)
            case .answeredChoices(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(it, forKey: .answeredChoices)
            case .declined:
                var box = encoder.singleValueContainer()
                try box.encode("declined")
            case .unavailable:
                var box = encoder.singleValueContainer()
                try box.encode("unavailable")
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// A part of a `QuestionPage` under a title of its own.
    public struct QuestionSection: Codable, Hashable, Sendable {
        public var lines: [Servo.QuestionLine]
        public var title: Swift.String

        public init(
            lines: [Servo.QuestionLine],
            title: Swift.String
        ) {
            self.lines = lines
            self.title = title
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case lines
            case title
        }
    }

    /// Names one queued message, so it can be taken back.
    public struct QueueId: RawRepresentable, Codable, Hashable, Sendable {
        public var rawValue: Swift.String

        public init(rawValue: Swift.String) {
            self.rawValue = rawValue
        }
    }

    /// A file attached to a message that waits, told without its bytes.
    public struct QueuedFile: Codable, Hashable, Sendable {
        /// How large it is. 0 when the session no longer has it.
        public var bytes: Swift.UInt64
        /// Its media type, such as `image/png`.
        public var kind: Swift.String
        public var name: Swift.String
        /// The hash of its bytes in lower-case hex, by which a surface knows a file it sent.
        public var sha256: Swift.String

        public init(
            bytes: Swift.UInt64 = 0,
            kind: Swift.String = "",
            name: Swift.String,
            sha256: Swift.String = ""
        ) {
            self.bytes = bytes
            self.kind = kind
            self.name = name
            self.sha256 = sha256
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case bytes
            case kind
            case name
            case sha256
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            bytes = try box.decodeIfPresent(Swift.UInt64.self, forKey: .bytes) ?? 0
            kind = try box.decodeIfPresent(Swift.String.self, forKey: .kind) ?? ""
            name = try box.decode(Swift.String.self, forKey: .name)
            sha256 = try box.decodeIfPresent(Swift.String.self, forKey: .sha256) ?? ""
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if bytes != 0 { try box.encode(bytes, forKey: .bytes) }
            if kind != "" { try box.encode(kind, forKey: .kind) }
            try box.encode(name, forKey: .name)
            if sha256 != "" { try box.encode(sha256, forKey: .sha256) }
        }
    }

    /// One message that waits for the session to read it.
    public struct QueuedInput: Codable, Hashable, Sendable {
        /// The names of the files attached to it.
        public var attachments: [Swift.String]
        /// Which lines of files go with it.
        public var excerpts: [Servo.NamedFile]
        /// Where in `text` are the names that are read when it is sent, in bytes.
        public var expand: [Servo.Range_of_uint]
        /// The same files in the same order, with what each one is.
        public var files: [Servo.QueuedFile]
        public var id: Servo.QueueId
        /// Whether it was steered into the running turn, which reads it at its next
        /// round.
        public var steering: Swift.Bool
        /// What it says, redacted. Taking it back gives the text as it was typed. One that came
        /// from somewhere else says where first, and cannot be taken back.
        public var text: Swift.String
        /// The turn that will read it: one of its own, or the running turn when it was
        /// steered.
        public var turnId: Servo.TurnId

        public init(
            attachments: [Swift.String] = [],
            excerpts: [Servo.NamedFile] = [],
            expand: [Servo.Range_of_uint] = [],
            files: [Servo.QueuedFile] = [],
            id: Servo.QueueId,
            steering: Swift.Bool = false,
            text: Swift.String,
            turnId: Servo.TurnId
        ) {
            self.attachments = attachments
            self.excerpts = excerpts
            self.expand = expand
            self.files = files
            self.id = id
            self.steering = steering
            self.text = text
            self.turnId = turnId
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case attachments
            case excerpts
            case expand
            case files
            case id
            case steering
            case text
            case turnId = "turn_id"
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            attachments = try box.decodeIfPresent([Swift.String].self, forKey: .attachments) ?? []
            excerpts = try box.decodeIfPresent([Servo.NamedFile].self, forKey: .excerpts) ?? []
            expand = try box.decodeIfPresent([Servo.Range_of_uint].self, forKey: .expand) ?? []
            files = try box.decodeIfPresent([Servo.QueuedFile].self, forKey: .files) ?? []
            id = try box.decode(Servo.QueueId.self, forKey: .id)
            steering = try box.decodeIfPresent(Swift.Bool.self, forKey: .steering) ?? false
            text = try box.decode(Swift.String.self, forKey: .text)
            turnId = try box.decode(Servo.TurnId.self, forKey: .turnId)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if attachments != [] { try box.encode(attachments, forKey: .attachments) }
            if excerpts != [] { try box.encode(excerpts, forKey: .excerpts) }
            if expand != [] { try box.encode(expand, forKey: .expand) }
            if files != [] { try box.encode(files, forKey: .files) }
            try box.encode(id, forKey: .id)
            if steering != false { try box.encode(steering, forKey: .steering) }
            try box.encode(text, forKey: .text)
            try box.encode(turnId, forKey: .turnId)
        }
    }

    public struct Range_of_uint: Codable, Hashable, Sendable {
        public var end: Swift.Int
        public var start: Swift.Int

        public init(
            end: Swift.Int,
            start: Swift.Int
        ) {
            self.end = end
            self.start = start
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case end
            case start
        }
    }

    /// Read one of the `DefinedAgents`, to change it.
    public struct ReadAgent: Codable, Hashable, Sendable {
        /// As it was listed with.
        public var cwd: Swift.String?
        public var path: Swift.String

        public init(
            cwd: Swift.String? = nil,
            path: Swift.String
        ) {
            self.cwd = cwd
            self.path = path
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case cwd
            case path
        }
    }

    /// Read how much of a conversation the owner wants apps to show.
    public struct ReadAppSettings: Codable, Hashable, Sendable {

        public init() {}
    }

    /// Read a file that was sent with a message, as
    /// `SessionDriver::read_blob` does, a part of at most
    /// 2 MiB at a time.
    public struct ReadBlob: Codable, Hashable, Sendable {
        public var blob: Servo.BlobRef
        /// Where to start, in bytes.
        public var offset: Swift.UInt64

        public init(
            blob: Servo.BlobRef,
            offset: Swift.UInt64 = 0
        ) {
            self.blob = blob
            self.offset = offset
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case blob
            case offset
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            blob = try box.decode(Servo.BlobRef.self, forKey: .blob)
            offset = try box.decodeIfPresent(Swift.UInt64.self, forKey: .offset) ?? 0
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(blob, forKey: .blob)
            if offset != 0 { try box.encode(offset, forKey: .offset) }
        }
    }

    /// Which blocks to read, as it is asked for: the newest, or those beside the one block that is
    /// named.
    public struct ReadBlocks: Codable, Hashable, Sendable {
        public var after: Servo.BlockId?
        /// The `seq` of an event will do here as well.
        public var around: Servo.BlockId?
        public var before: Servo.BlockId?
        /// About how many, or `VIEW_LIMIT`.
        public var limit: Swift.Int?

        public init(
            after: Servo.BlockId? = nil,
            around: Servo.BlockId? = nil,
            before: Servo.BlockId? = nil,
            limit: Swift.Int? = nil
        ) {
            self.after = after
            self.around = around
            self.before = before
            self.limit = limit
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case after
            case around
            case before
            case limit
        }
    }

    /// Read what a card about a session says beyond its row. It starts no host and does not mark
    /// the session as seen.
    public struct ReadCard: Codable, Hashable, Sendable {
        public var id: Servo.SessionId

        public init(
            id: Servo.SessionId
        ) {
            self.id = id
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case id
        }
    }

    /// Read which states of the files can be compared now.
    public struct ReadChangeViews: Codable, Hashable, Sendable {

        public init() {}
    }

    /// What changed in each release up to this one.
    public struct ReadChangelog: Codable, Hashable, Sendable {

        public init() {}
    }

    /// Read which files differ in one view, as they are now.
    public struct ReadChanges: Codable, Hashable, Sendable {
        public var view: Servo.ChangeView

        public init(
            view: Servo.ChangeView
        ) {
            self.view = view
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case view
        }
    }

    /// Read how full the session's context is.
    public struct ReadContextUse: Codable, Hashable, Sendable {

        public init() {}
    }

    /// Read what a screen shows about the session, by the source's name.
    public enum ReadData: Codable, Hashable, Sendable {
        /// The system prompt, its parts, and the tool definitions.
        case prompt
        /// The request a `model.request` event recorded, encoded again and compared.
        case request(Request)
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        /// The request a `model.request` event recorded, encoded again and compared.
        public struct Request: Codable, Hashable, Sendable {
            /// The event's `seq`.
            public var seq: Swift.UInt64

            public init(
                seq: Swift.UInt64
            ) {
                self.seq = seq
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case seq
            }
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case source
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            switch try box.decode(Swift.String.self, forKey: .source) {
            case "prompt": self = .prompt
            case "request": self = .request(try Request(from: decoder))
            default: self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .prompt:
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("prompt", forKey: .source)
            case .request(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("request", forKey: .source)
                try it.encode(to: encoder)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// Ask what deleting a session with its agents would remove, and what stays. It changes
    /// nothing. One that runs cannot be deleted.
    public struct ReadDeletion: Codable, Hashable, Sendable {
        public var id: Servo.SessionId

        public init(
            id: Servo.SessionId
        ) {
            self.id = id
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case id
        }
    }

    /// Read what opening a row of a page shows.
    public struct ReadDetail: Codable, Hashable, Sendable {
        public var pageId: Swift.UInt64
        /// The row, counted from zero.
        public var row: Swift.Int
        /// Which of the things behind a row of a browser. A table has only one.
        public var sheet: Servo.Sheet?

        public init(
            pageId: Swift.UInt64,
            row: Swift.Int,
            sheet: Servo.Sheet? = nil
        ) {
            self.pageId = pageId
            self.row = row
            self.sheet = sheet
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case pageId = "page_id"
            case row
            case sheet
        }
    }

    /// Read a file of a project.
    public struct ReadFile: Codable, Hashable, Sendable {
        /// As `ListFiles::path`.
        public var path: Swift.String
        /// As `ListFiles::root`.
        public var root: Swift.String

        public init(
            path: Swift.String,
            root: Swift.String
        ) {
            self.path = path
            self.root = root
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case path
            case root
        }
    }

    /// Read how one file differs, as it was when the set it is from was made.
    public struct ReadFileChanges: Codable, Hashable, Sendable {
        /// What `ReadChanges` answered, with no other file in it.
        public var set: Servo.ChangeSet

        public init(
            set: Servo.ChangeSet
        ) {
            self.set = set
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case set
        }
    }

    /// Ask what is new in a fork that has a worktree of its own.
    public struct ReadForkChanges: Codable, Hashable, Sendable {
        public var id: Servo.SessionId

        public init(
            id: Servo.SessionId
        ) {
            self.id = id
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case id
        }
    }

    /// Read how one of the files of a fork differs.
    public struct ReadForkFile: Codable, Hashable, Sendable {
        public var id: Servo.SessionId
        /// The `path` of the file, as the changes have it.
        public var path: Swift.String
        /// What the changes were `seen` as. When they are others now, it is refused.
        public var seen: Swift.String

        public init(
            id: Servo.SessionId,
            path: Swift.String,
            seen: Swift.String
        ) {
            self.id = id
            self.path = path
            self.seen = seen
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case id
            case path
            case seen
        }
    }

    /// Ask whose login Servo reads GitHub with.
    public struct ReadGitHub: Codable, Hashable, Sendable {

        public init() {}
    }

    /// Read the models the session could ask, as
    /// `SessionDriver::models` does.
    public struct ReadModels: Codable, Hashable, Sendable {
        /// Whether to ask every provider again.
        public var refresh: Swift.Bool

        public init(
            refresh: Swift.Bool = false
        ) {
            self.refresh = refresh
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case refresh
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            refresh = try box.decodeIfPresent(Swift.Bool.self, forKey: .refresh) ?? false
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if refresh != false { try box.encode(refresh, forKey: .refresh) }
        }
    }

    /// Read what a command printed, from the file that all of it was saved in, as
    /// `SessionDriver::read_output` does.
    ///
    /// For a command of which a surface has only the beginning and the end. The answer goes up
    /// to the end of a line where it can, so `OutputPart::next` says where to go on.
    public struct ReadOutput: Codable, Hashable, Sendable {
        /// The most bytes to read. There is a default and a most of 256 KiB.
        public var limit: Swift.Int?
        /// Where to start, in bytes.
        public var offset: Swift.UInt64
        /// The event that the command ended with:
        /// `CommandOutput::saved`.
        public var seq: Swift.UInt64

        public init(
            limit: Swift.Int? = nil,
            offset: Swift.UInt64 = 0,
            seq: Swift.UInt64
        ) {
            self.limit = limit
            self.offset = offset
            self.seq = seq
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case limit
            case offset
            case seq
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            limit = try box.decodeIfPresent(Swift.Int.self, forKey: .limit)
            offset = try box.decodeIfPresent(Swift.UInt64.self, forKey: .offset) ?? 0
            seq = try box.decode(Swift.UInt64.self, forKey: .seq)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(limit, forKey: .limit)
            if offset != 0 { try box.encode(offset, forKey: .offset) }
            try box.encode(seq, forKey: .seq)
        }
    }

    /// Read what is behind a row.
    public struct ReadRecords: Codable, Hashable, Sendable {
        public var inspect: Swift.String
        /// Counted from zero.
        public var row: Swift.Int
        public var sheet: Servo.Sheet

        public init(
            inspect: Swift.String,
            row: Swift.Int,
            sheet: Servo.Sheet
        ) {
            self.inspect = inspect
            self.row = row
            self.sheet = sheet
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case inspect
            case row
            case sheet
        }
    }

    /// Read the conversation of a session from its log, as [blocks](crate::view). Nothing is started
    /// or run for it, so the folder of the session needs no trust.
    public struct ReadSession: Codable, Hashable, Sendable {
        public var after: Servo.BlockId?
        /// The `seq` of an event will do here as well.
        public var around: Servo.BlockId?
        public var before: Servo.BlockId?
        public var id: Servo.SessionId
        /// About how many, or `VIEW_LIMIT`.
        public var limit: Swift.Int?

        public init(
            after: Servo.BlockId? = nil,
            around: Servo.BlockId? = nil,
            before: Servo.BlockId? = nil,
            id: Servo.SessionId,
            limit: Swift.Int? = nil
        ) {
            self.after = after
            self.around = around
            self.before = before
            self.id = id
            self.limit = limit
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case after
            case around
            case before
            case id
            case limit
        }
    }

    /// Read what the session and everything below it spent.
    public struct ReadSpending: Codable, Hashable, Sendable {

        public init() {}
    }

    /// Read the sums of what the session and everything below it spent.
    public struct ReadSpendingTotals: Codable, Hashable, Sendable {

        public init() {}
    }

    /// What the stored sessions take on the disk.
    public struct ReadStorage: Codable, Hashable, Sendable {

        public init() {}
    }

    /// Add up what the stored sessions used, by day and model. It reads every log, which can
    /// take seconds.
    public struct ReadUsage: Codable, Hashable, Sendable {
        /// Only the sessions of the project that this folder is in.
        public var cwd: Swift.String?

        public init(
            cwd: Swift.String? = nil
        ) {
            self.cwd = cwd
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case cwd
        }
    }

    /// Ask whether a recording could start.
    public struct ReadVoice: Codable, Hashable, Sendable {

        public init() {}
    }

    /// What opening a session did with a process group a dead process left behind.
    public enum ReapOutcome: RawRepresentable, Codable, Hashable, Sendable {
        /// The group was proven to be the one the record named, and was killed.
        case stopped
        /// The recorded group could not be confirmed stopped, so it may still be
        /// running. Nothing was signalled, and the record is kept for a later
        /// attempt. This does not establish that a process is running.
        case unverified
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "stopped": self = .stopped
            case "unverified": self = .unverified
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .stopped: "stopped"
            case .unverified: "unverified"
            case .newer(let word): word
            }
        }
    }

    /// One thought, as one block of an assistant message.
    public struct ReasoningBlock: Codable, Hashable, Sendable {
        /// Provider metadata for this thought, such as a signature or an
        /// encrypted reasoning item.
        public var opaque: Servo.ProviderOpaque?
        public var text: Swift.String

        public init(
            opaque: Servo.ProviderOpaque? = nil,
            text: Swift.String
        ) {
            self.opaque = opaque
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case opaque
            case text
        }
    }

    /// The shape in which a request echoes a model's earlier reasoning back to it.
    public enum ReasoningEcho: RawRepresentable, Codable, Hashable, Sendable {
        /// Neither config nor the catalog names a shape, so only what arrived as
        /// `reasoning_content` goes back, under that name, which is what the encoder
        /// has always sent. A thought marked with another
        /// `ReasoningField` is not echoed: an endpoint that was never sent it may
        /// reject a request that carries it.
        case undeclared
        /// A plain `reasoning_content` string on the assistant message, whichever
        /// field the thought arrived in.
        case reasoningContent
        /// A plain `reasoning` string.
        case reasoning
        /// The verbatim `reasoning_details` entries.
        case reasoningDetails
        /// Nothing: the endpoint ignores or rejects an echo.
        case none
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "undeclared": self = .undeclared
            case "reasoning_content": self = .reasoningContent
            case "reasoning": self = .reasoning
            case "reasoning_details": self = .reasoningDetails
            case "none": self = .none
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .undeclared: "undeclared"
            case .reasoningContent: "reasoning_content"
            case .reasoning: "reasoning"
            case .reasoningDetails: "reasoning_details"
            case .none: "none"
            case .newer(let word): word
            }
        }
    }

    /// How hard a model should think before answering, when its endpoint offers a
    /// control for it.
    ///
    /// Levels are provider-defined tokens (`low`, `high`, ...): the config decides
    /// which ones a model supports and whether one is its default, so a new level
    /// never requires a harness change. The value is a single token so it can be
    /// written in config, on the command line, and on the wire without quoting.
    public struct ReasoningEffort: RawRepresentable, Codable, Hashable, Sendable {
        public var rawValue: Swift.String

        public init(rawValue: Swift.String) {
            self.rawValue = rawValue
        }
    }

    /// Where a reply's reasoning text arrived, recorded only when that was not a
    /// `reasoning_content` field. A log written before this existed holds only
    /// `reasoning_content` text, so absent means exactly that.
    public enum ReasoningField: RawRepresentable, Codable, Hashable, Sendable {
        /// The `reasoning` field of Chat Completions.
        case reasoning
        /// The form an API other than Chat Completions has for its model's thinking.
        /// It has no place in a request to an endpoint that names no shape for it.
        case native
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "reasoning": self = .reasoning
            case "native": self = .native
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .reasoning: "reasoning"
            case .native: "native"
            case .newer(let word): word
            }
        }
    }

    /// The reasoning effort a session is asking for and what its model supports.
    public struct ReasoningInfo: Codable, Hashable, Sendable {
        /// The effort the next request carries, when one is in force.
        public var effort: Swift.String?
        /// Who listed `supported`, in words such as `your config`. Absent when nothing
        /// lists levels for the model, so that any is sent; with a source, an empty
        /// `supported` is a model that has none.
        public var source: Swift.String?
        /// The levels the model offers, as its source lists them.
        public var supported: [Swift.String]

        public init(
            effort: Swift.String? = nil,
            source: Swift.String? = nil,
            supported: [Swift.String]
        ) {
            self.effort = effort
            self.source = source
            self.supported = supported
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case effort
            case source
            case supported
        }
    }

    public struct RecordsOpened: Codable, Hashable, Sendable {
        /// A row for each step of the session and of its agents.
        public var browser: Servo.Browser
        /// The handle that the other calls name it by.
        public var inspect: Swift.String

        public init(
            browser: Servo.Browser,
            inspect: Swift.String
        ) {
            self.browser = browser
            self.inspect = inspect
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case browser
            case inspect
        }
    }

    /// Let go of an uploaded file that no message will name. One the host no longer holds
    /// changes nothing.
    public struct ReleaseAttachment: Codable, Hashable, Sendable {
        public var attachmentId: Servo.AttachmentId

        public init(
            attachmentId: Servo.AttachmentId
        ) {
            self.attachmentId = attachmentId
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case attachmentId = "attachment_id"
        }
    }

    public struct ReleaseNote: Codable, Hashable, Sendable {
        /// Whether something that worked before does not any more.
        public var breaking: Swift.Bool
        /// What it is called, as Markdown. One without a headline says its first words.
        public var headline: Swift.String
        /// The heading that it stands under, such as `Added`.
        public var kind: Swift.String
        /// What it says under the headline, as Markdown.
        public var text: Swift.String

        public init(
            breaking: Swift.Bool = false,
            headline: Swift.String,
            kind: Swift.String,
            text: Swift.String = ""
        ) {
            self.breaking = breaking
            self.headline = headline
            self.kind = kind
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case breaking
            case headline
            case kind
            case text
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            breaking = try box.decodeIfPresent(Swift.Bool.self, forKey: .breaking) ?? false
            headline = try box.decode(Swift.String.self, forKey: .headline)
            kind = try box.decode(Swift.String.self, forKey: .kind)
            text = try box.decodeIfPresent(Swift.String.self, forKey: .text) ?? ""
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if breaking != false { try box.encode(breaking, forKey: .breaking) }
            try box.encode(headline, forKey: .headline)
            try box.encode(kind, forKey: .kind)
            if text != "" { try box.encode(text, forKey: .text) }
        }
    }

    public struct ReleaseNotes: Codable, Hashable, Sendable {
        /// As `YYYY-MM-DD`.
        public var date: Swift.String
        public var entries: [Servo.ReleaseNote]
        public var version: Swift.String

        public init(
            date: Swift.String,
            entries: [Servo.ReleaseNote],
            version: Swift.String
        ) {
            self.date = date
            self.entries = entries
            self.version = version
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case date
            case entries
            case version
        }
    }

    /// Load config and plugins again.
    public struct Reload: Codable, Hashable, Sendable {

        public init() {}
    }

    /// What an explicit session reload refreshed, as data.
    ///
    /// The live slash commands, prompt adornments, and statuses a reload rebuilt are
    /// objects, so they are read from the session's
    /// `SessionSurfaces` instead.
    public struct ReloadReport: Codable, Hashable, Sendable {
        /// The `warnings` to show even where the rest are not: how commands are
        /// confined changed, a setting is ignored, or the reasoning effort was
        /// cleared.
        public var attention: [Servo.Warning]
        /// The enabled plugins after reload.
        public var plugins: [Servo.PluginRef]
        /// The names of the rebuilt slash commands.
        public var slashCommands: [Swift.String]
        /// The new rendered prompt blob reference.
        public var systemPromptBlob: Servo.BlobRef
        /// The new rendered prompt hash.
        public var systemPromptSha256: Servo.Sha256Hex
        /// What a person should be told about the reloaded session, one line each:
        /// what startup would have warned about, and what the reload changed under
        /// them. A warning never stops a reload.
        public var warnings: [Servo.Warning]

        public init(
            attention: [Servo.Warning] = [],
            plugins: [Servo.PluginRef],
            slashCommands: [Swift.String],
            systemPromptBlob: Servo.BlobRef,
            systemPromptSha256: Servo.Sha256Hex,
            warnings: [Servo.Warning]
        ) {
            self.attention = attention
            self.plugins = plugins
            self.slashCommands = slashCommands
            self.systemPromptBlob = systemPromptBlob
            self.systemPromptSha256 = systemPromptSha256
            self.warnings = warnings
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case attention
            case plugins
            case slashCommands = "slash_commands"
            case systemPromptBlob = "system_prompt_blob"
            case systemPromptSha256 = "system_prompt_sha256"
            case warnings
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            attention = try box.decodeIfPresent([Servo.Warning].self, forKey: .attention) ?? []
            plugins = try box.decode([Servo.PluginRef].self, forKey: .plugins)
            slashCommands = try box.decode([Swift.String].self, forKey: .slashCommands)
            systemPromptBlob = try box.decode(Servo.BlobRef.self, forKey: .systemPromptBlob)
            systemPromptSha256 = try box.decode(Servo.Sha256Hex.self, forKey: .systemPromptSha256)
            warnings = try box.decode([Servo.Warning].self, forKey: .warnings)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if attention != [] { try box.encode(attention, forKey: .attention) }
            try box.encode(plugins, forKey: .plugins)
            try box.encode(slashCommands, forKey: .slashCommands)
            try box.encode(systemPromptBlob, forKey: .systemPromptBlob)
            try box.encode(systemPromptSha256, forKey: .systemPromptSha256)
            try box.encode(warnings, forKey: .warnings)
        }
    }

    /// Take a provider out of the owner's config, and its stored key with it. One that a model in
    /// the config needs is refused.
    public struct RemoveProvider: Codable, Hashable, Sendable {
        public var name: Swift.String

        public init(
            name: Swift.String
        ) {
            self.name = name
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case name
        }
    }

    /// Delete everything that was downloaded for it.
    public struct RemoveVoice: Codable, Hashable, Sendable {

        public init() {}
    }

    /// Give a session a name, also while it runs.
    public struct RenameSession: Codable, Hashable, Sendable {
        public var id: Servo.SessionId
        public var name: Swift.String

        public init(
            id: Servo.SessionId,
            name: Swift.String
        ) {
            self.id = id
            self.name = name
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case id
            case name
        }
    }

    /// The words of a `BlockKind::Reply`.
    public struct ReplyBlock: Codable, Hashable, Sendable {
        /// How it ended when that was not the ordinary way: `interrupted`, or what the provider
        /// says, such as `length`.
        public var cut: Swift.String?
        public var markdown: Swift.String

        public init(
            cut: Swift.String? = nil,
            markdown: Swift.String
        ) {
            self.cut = cut
            self.markdown = markdown
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case cut
            case markdown
        }
    }

    /// One agent named by a message that carried its answer.
    public struct ReportedAgent: Codable, Hashable, Sendable {
        /// Its session. Absent for an agent that failed before it had one.
        public var childId: Servo.SessionId?
        /// The agent's id in the session that started it.
        public var id: Swift.String
        /// The turn that ended. Absent when none ran.
        public var turn: Servo.TurnId?
        /// The name of the workflow, when this is a run of one and not an agent. Then `id` is
        /// the number of the run among the session's jobs.
        public var workflow: Swift.String?

        public init(
            childId: Servo.SessionId? = nil,
            id: Swift.String,
            turn: Servo.TurnId? = nil,
            workflow: Swift.String? = nil
        ) {
            self.childId = childId
            self.id = id
            self.turn = turn
            self.workflow = workflow
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case childId = "child_id"
            case id
            case turn
            case workflow
        }
    }

    /// Identifies one attempt to call the model. A retry gets a new `req_id`.
    public struct ReqId: RawRepresentable, Codable, Hashable, Sendable {
        public var rawValue: Swift.String

        public init(rawValue: Swift.String) {
            self.rawValue = rawValue
        }
    }

    /// Go on with the newest turn, which failed, as a turn of its own and without a new message.
    /// It asks the model that is chosen now, with what the log has. Refused as `busy` while a turn
    /// runs, and as `not_available` when the newest turn did not fail.
    public struct RetryTurn: Codable, Hashable, Sendable {

        public init() {}
    }

    /// How a reviewer answered one question about a line.
    public struct ReviewAnswer: Codable, Hashable, Sendable {
        /// Names the question, such as `harm.rewrites_history`.
        public var id: Swift.String
        /// How likely a yes is, from 0 to 1, when the model says.
        public var probability: Swift.Double?
        public var yes: Swift.Bool

        public init(
            id: Swift.String,
            probability: Swift.Double? = nil,
            yes: Swift.Bool
        ) {
            self.id = id
            self.probability = probability
            self.yes = yes
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case id
            case probability
            case yes
        }
    }

    /// How much a reviewer is shown.
    public enum ReviewContext: RawRepresentable, Codable, Hashable, Sendable {
        /// The line, what the owner typed, and facts about the project.
        case minimal
        /// The earlier commands of the session as well.
        case commands
        /// The text of a script that the line runs as well.
        case scripts
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "minimal": self = .minimal
            case "commands": self = .commands
            case "scripts": self = .scripts
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .minimal: "minimal"
            case .commands: "commands"
            case .scripts: "scripts"
            case .newer(let word): word
            }
        }
    }

    /// What came of a review.
    public enum ReviewResult: RawRepresentable, Codable, Hashable, Sendable {
        /// The line may run.
        case allow
        /// The line is held back.
        case flag
        /// There was no answer to act on.
        case failed
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "allow": self = .allow
            case "flag": self = .flag
            case "failed": self = .failed
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .allow: "allow"
            case .flag: "flag"
            case .failed: "failed"
            case .newer(let word): word
            }
        }
    }

    /// One review that was made.
    public struct ReviewedLine: Codable, Hashable, Sendable {
        public var answers: [Servo.ReviewAnswer]
        /// When it was made, in milliseconds since 1970. Absent when that is not known.
        public var atUnixMs: Swift.UInt64?
        public var line: Swift.String
        /// Why it was flagged, or what went wrong.
        public var reason: Swift.String?
        public var result: Servo.ReviewResult
        /// The glob an entry for its command would have. Absent for a line of several
        /// commands, and for one that no glob names.
        public var suggested: Swift.String?

        public init(
            answers: [Servo.ReviewAnswer] = [],
            atUnixMs: Swift.UInt64? = nil,
            line: Swift.String,
            reason: Swift.String? = nil,
            result: Servo.ReviewResult,
            suggested: Swift.String? = nil
        ) {
            self.answers = answers
            self.atUnixMs = atUnixMs
            self.line = line
            self.reason = reason
            self.result = result
            self.suggested = suggested
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case answers
            case atUnixMs = "at_unix_ms"
            case line
            case reason
            case result
            case suggested
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            answers = try box.decodeIfPresent([Servo.ReviewAnswer].self, forKey: .answers) ?? []
            atUnixMs = try box.decodeIfPresent(Swift.UInt64.self, forKey: .atUnixMs)
            line = try box.decode(Swift.String.self, forKey: .line)
            reason = try box.decodeIfPresent(Swift.String.self, forKey: .reason)
            result = try box.decode(Servo.ReviewResult.self, forKey: .result)
            suggested = try box.decodeIfPresent(Swift.String.self, forKey: .suggested)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if answers != [] { try box.encode(answers, forKey: .answers) }
            try box.encodeIfPresent(atUnixMs, forKey: .atUnixMs)
            try box.encode(line, forKey: .line)
            try box.encodeIfPresent(reason, forKey: .reason)
            try box.encode(result, forKey: .result)
            try box.encodeIfPresent(suggested, forKey: .suggested)
        }
    }

    /// A model that could review commands, and who is sent them when it does.
    public struct ReviewerChoice: Codable, Hashable, Sendable {
        /// It is made for decisions: it answers with probabilities and writes no reasons.
        public var decides: Swift.Bool
        /// It is the one that reviews while the config names no reviewer.
        public var fallback: Swift.Bool
        /// The probability from which a decision model's answer counts as a yes, written as a
        /// number.
        public var flagAbove: Swift.String?
        /// As `provider/model`.
        public var model: Swift.String
        /// Those of them who are sent none today.
        public var newTo: [Swift.String]
        public var price: Servo.OfferedPrice?
        /// What its provider calls itself.
        public var provider: Swift.String
        /// Who is sent the commands, in the order they go through. Nobody when it runs on this
        /// machine.
        public var receives: [Swift.String]
        /// The provider to add before it can be asked.
        public var setup: Servo.ProviderChoice?
        /// What to call it.
        public var title: Swift.String

        public init(
            decides: Swift.Bool = false,
            fallback: Swift.Bool = false,
            flagAbove: Swift.String? = nil,
            model: Swift.String,
            newTo: [Swift.String] = [],
            price: Servo.OfferedPrice? = nil,
            provider: Swift.String,
            receives: [Swift.String] = [],
            setup: Servo.ProviderChoice? = nil,
            title: Swift.String
        ) {
            self.decides = decides
            self.fallback = fallback
            self.flagAbove = flagAbove
            self.model = model
            self.newTo = newTo
            self.price = price
            self.provider = provider
            self.receives = receives
            self.setup = setup
            self.title = title
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case decides
            case fallback
            case flagAbove = "flag_above"
            case model
            case newTo = "new_to"
            case price
            case provider
            case receives
            case setup
            case title
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            decides = try box.decodeIfPresent(Swift.Bool.self, forKey: .decides) ?? false
            fallback = try box.decodeIfPresent(Swift.Bool.self, forKey: .fallback) ?? false
            flagAbove = try box.decodeIfPresent(Swift.String.self, forKey: .flagAbove)
            model = try box.decode(Swift.String.self, forKey: .model)
            newTo = try box.decodeIfPresent([Swift.String].self, forKey: .newTo) ?? []
            price = try box.decodeIfPresent(Servo.OfferedPrice.self, forKey: .price)
            provider = try box.decode(Swift.String.self, forKey: .provider)
            receives = try box.decodeIfPresent([Swift.String].self, forKey: .receives) ?? []
            setup = try box.decodeIfPresent(Servo.ProviderChoice.self, forKey: .setup)
            title = try box.decode(Swift.String.self, forKey: .title)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if decides != false { try box.encode(decides, forKey: .decides) }
            if fallback != false { try box.encode(fallback, forKey: .fallback) }
            try box.encodeIfPresent(flagAbove, forKey: .flagAbove)
            try box.encode(model, forKey: .model)
            if newTo != [] { try box.encode(newTo, forKey: .newTo) }
            try box.encodeIfPresent(price, forKey: .price)
            try box.encode(provider, forKey: .provider)
            if receives != [] { try box.encode(receives, forKey: .receives) }
            try box.encodeIfPresent(setup, forKey: .setup)
            try box.encode(title, forKey: .title)
        }
    }

    /// The models that could review commands.
    public struct ReviewerChoices: Codable, Hashable, Sendable {
        public var choices: [Servo.ReviewerChoice]
        /// The same as `ProviderChoices::keeps_keys`.
        public var keepsKeys: Swift.Bool
        /// Whether a sandbox confines commands here, without which edits are reviewed too.
        public var sandboxed: Swift.Bool

        public init(
            choices: [Servo.ReviewerChoice],
            keepsKeys: Swift.Bool,
            sandboxed: Swift.Bool
        ) {
            self.choices = choices
            self.keepsKeys = keepsKeys
            self.sandboxed = sandboxed
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case choices
            case keepsKeys = "keeps_keys"
            case sandboxed
        }
    }

    /// The model that reviews commands, and what it goes by.
    public struct ReviewerReport: Codable, Hashable, Sendable {
        public var allow: [Servo.PolicyEntry]
        /// The setting that chose it, such as `model.permissions`.
        public var chosenBy: Swift.String
        public var context: Servo.ReviewContext
        public var flag: [Servo.PolicyEntry]
        /// The probability from which a decision model's answer counts as a yes, written
        /// as a number. Absent for an ordinary model.
        public var flagAbove: Swift.String?
        /// The config sets that number. Otherwise it is an estimate that nobody measured.
        public var flagAboveSet: Swift.Bool
        /// As `provider/model`.
        public var model: Swift.String
        /// Why it cannot be used.
        public var problem: Swift.String?
        /// The last reviews, newest last.
        public var reviews: [Servo.ReviewedLine]

        public init(
            allow: [Servo.PolicyEntry] = [],
            chosenBy: Swift.String,
            context: Servo.ReviewContext,
            flag: [Servo.PolicyEntry] = [],
            flagAbove: Swift.String? = nil,
            flagAboveSet: Swift.Bool = false,
            model: Swift.String,
            problem: Swift.String? = nil,
            reviews: [Servo.ReviewedLine] = []
        ) {
            self.allow = allow
            self.chosenBy = chosenBy
            self.context = context
            self.flag = flag
            self.flagAbove = flagAbove
            self.flagAboveSet = flagAboveSet
            self.model = model
            self.problem = problem
            self.reviews = reviews
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case allow
            case chosenBy = "chosen_by"
            case context
            case flag
            case flagAbove = "flag_above"
            case flagAboveSet = "flag_above_set"
            case model
            case problem
            case reviews
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            allow = try box.decodeIfPresent([Servo.PolicyEntry].self, forKey: .allow) ?? []
            chosenBy = try box.decode(Swift.String.self, forKey: .chosenBy)
            context = try box.decode(Servo.ReviewContext.self, forKey: .context)
            flag = try box.decodeIfPresent([Servo.PolicyEntry].self, forKey: .flag) ?? []
            flagAbove = try box.decodeIfPresent(Swift.String.self, forKey: .flagAbove)
            flagAboveSet = try box.decodeIfPresent(Swift.Bool.self, forKey: .flagAboveSet) ?? false
            model = try box.decode(Swift.String.self, forKey: .model)
            problem = try box.decodeIfPresent(Swift.String.self, forKey: .problem)
            reviews = try box.decodeIfPresent([Servo.ReviewedLine].self, forKey: .reviews) ?? []
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if allow != [] { try box.encode(allow, forKey: .allow) }
            try box.encode(chosenBy, forKey: .chosenBy)
            try box.encode(context, forKey: .context)
            if flag != [] { try box.encode(flag, forKey: .flag) }
            try box.encodeIfPresent(flagAbove, forKey: .flagAbove)
            if flagAboveSet != false { try box.encode(flagAboveSet, forKey: .flagAboveSet) }
            try box.encode(model, forKey: .model)
            try box.encodeIfPresent(problem, forKey: .problem)
            if reviews != [] { try box.encode(reviews, forKey: .reviews) }
        }
    }

    /// A job a colour does on the surface.
    ///
    /// The list is closed on purpose. A new hue means a new job, and a new job means
    /// a decision, not a call site that wanted one more shade of grey.
    public enum Role: RawRepresentable, Codable, Hashable, Sendable {
        /// What the model said, and what you typed.
        case prose
        /// Metadata: a state word, the command under a `$`, a verb in a hint.
        case dim
        /// Metadata fainter than `Role::Dim`: a separator, a count.
        case faint
        /// The accent: `$`, the spinner, inline code.
        case accent
        /// Your own words: the `◆` in front of a turn.
        case user
        /// Work that is waiting: the queued `◆` and the heading over it.
        case queued
        /// The act: the `→` that steers.
        case steer
        /// A failure: the `!` of a problem that stopped what was asked.
        case alert
        /// A warning: a stopped tool, a retry, a `!` the surface carried on past.
        case warn
        /// A heading in a reply.
        case heading
        /// A key in a binding or a shortcut: the keys, without the `+` between them.
        case key
        /// Text held as a paste rather than typed in.
        case paste
        /// What somebody else does or decides: the name of an agent and the mark of its work,
        /// the reviewer, and on a page what another level sets.
        case agent
        /// Everything that is a workflow: its name, and the mark of each line about it.
        case workflow
        /// What is open on GitHub: the number of an issue or a pull request.
        case githubOpen
        /// What is merged on GitHub, or closed because it is done.
        case githubMerged
        /// A pull request that was closed on GitHub and not merged.
        case githubClosed
        /// The field in shell mode, and the control that runs a `!` command.
        case shell
        /// The band behind a turn. A fill, with no ink of its own.
        case band
        /// The row the completion list has under its cursor. A fill.
        case selected
        /// The page the whole surface is drawn on. A fill, and the only role a theme
        /// may leave without a tone: then the terminal's own background shows.
        case page
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "prose": self = .prose
            case "dim": self = .dim
            case "faint": self = .faint
            case "accent": self = .accent
            case "user": self = .user
            case "queued": self = .queued
            case "steer": self = .steer
            case "alert": self = .alert
            case "warn": self = .warn
            case "heading": self = .heading
            case "key": self = .key
            case "paste": self = .paste
            case "agent": self = .agent
            case "workflow": self = .workflow
            case "github_open": self = .githubOpen
            case "github_merged": self = .githubMerged
            case "github_closed": self = .githubClosed
            case "shell": self = .shell
            case "band": self = .band
            case "selected": self = .selected
            case "page": self = .page
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .prose: "prose"
            case .dim: "dim"
            case .faint: "faint"
            case .accent: "accent"
            case .user: "user"
            case .queued: "queued"
            case .steer: "steer"
            case .alert: "alert"
            case .warn: "warn"
            case .heading: "heading"
            case .key: "key"
            case .paste: "paste"
            case .agent: "agent"
            case .workflow: "workflow"
            case .githubOpen: "github_open"
            case .githubMerged: "github_merged"
            case .githubClosed: "github_closed"
            case .shell: "shell"
            case .band: "band"
            case .selected: "selected"
            case .page: "page"
            case .newer(let word): word
            }
        }
    }

    /// What a router did with a reply.
    public struct Routed: Codable, Hashable, Sendable {
        /// The ids of the models it used, each once, in the order they were first used.
        public var models: [Swift.String]
        /// What a person calls the router, such as `Fusion`.
        public var router: Swift.String

        public init(
            models: [Swift.String],
            router: Swift.String
        ) {
            self.models = models
            self.router = router
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case models
            case router
        }
    }

    /// The `error` half of a `Response`.
    public struct RpcError: Codable, Hashable, Sendable {
        /// One of `Refusal::code`.
        public var code: Swift.Int
        /// What a session said went wrong, when the failure is a session's own.
        public var data: Servo.ErrorEnvelope?
        /// One line for the shim's stderr.
        public var message: Swift.String

        public init(
            code: Swift.Int,
            data: Servo.ErrorEnvelope? = nil,
            message: Swift.String
        ) {
            self.code = code
            self.data = data
            self.message = message
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case code
            case data
            case message
        }
    }

    /// Check the install, the config, the credentials, and what else Servo needs.
    public struct RunDoctor: Codable, Hashable, Sendable {
        /// The folder to check it for. Left out, the home folder.
        public var cwd: Swift.String?

        public init(
            cwd: Swift.String? = nil
        ) {
            self.cwd = cwd
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case cwd
        }
    }

    /// Run a command for the person, outside any turn.
    public struct RunShell: Codable, Hashable, Sendable {
        public var command: Swift.String

        public init(
            command: Swift.String
        ) {
            self.command = command
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case command
        }
    }

    /// Run a slash command for the person at this client. Its answer comes when the
    /// command has ended; what it shows comes before that, as `ui.*`.
    public struct RunSlash: Codable, Hashable, Sendable {
        public var args: Swift.String
        /// The name or an alias, without the slash.
        public var name: Swift.String

        public init(
            args: Swift.String = "",
            name: Swift.String
        ) {
            self.args = args
            self.name = name
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case args
            case name
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            args = try box.decodeIfPresent(Swift.String.self, forKey: .args) ?? ""
            name = try box.decode(Swift.String.self, forKey: .name)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if args != "" { try box.encode(args, forKey: .args) }
            try box.encode(name, forKey: .name)
        }
    }

    /// Whether a running session is at work.
    public enum RunState: RawRepresentable, Codable, Hashable, Sendable {
        case working
        case idle
        /// Something waits for the owner's answer.
        case needsYou
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "working": self = .working
            case "idle": self = .idle
            case "needs_you": self = .needsYou
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .working: "working"
            case .idle: "idle"
            case .needsYou: "needs_you"
            case .newer(let word): word
            }
        }
    }

    /// Which ends of a run the owner is told of.
    public enum RunTells: RawRepresentable, Codable, Hashable, Sendable {
        case never
        /// Each of them.
        case always
        /// The ones that did not go well.
        case problems
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "never": self = .never
            case "always": self = .always
            case "problems": self = .problems
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .never: "never"
            case .always: "always"
            case .problems: "problems"
            case .newer(let word): word
            }
        }
    }

    /// What a run holds its session to until it ends. After that the session has what its
    /// config says again.
    public struct RunTerms: Codable, Hashable, Sendable {
        /// How requests to go past the sandbox are answered, when whoever started the run
        /// said so.
        public var approve: Servo.ApprovalPolicy?
        /// How long a question waits before it is refused, also while somebody is there.
        public var askTimeoutMs: Swift.UInt64?
        /// The automation whose run it is, when one started it.
        public var automation: Servo.AutomationRun?
        /// What started the run, in the words of whoever did.
        public var from: Swift.String?
        /// What the session and everything below it may spend.
        public var limits: Servo.SpendLimits?
        /// How long the run may work, without the time in which a question of it
        /// waits for the owner. After a crash it starts over with the session.
        public var maxActiveMs: Swift.UInt64?
        /// How long the run may take, counted from when it began.
        public var maxTimeMs: Swift.UInt64?
        /// What becomes of a question. Absent when whoever started the run did not say.
        public var onAsk: Servo.OnAsk?
        /// The JSON Schema the answer has to fit.
        public var outputSchema: [Swift.String: JSONValue]?
        /// The mode of the run, in a session that has one of its own: the stricter of the two
        /// holds. What the owner allowed in the session before the run does not count in it, and
        /// neither does what they said there.
        public var permissions: Servo.PermissionMode?
        /// Which ends the owner is told of. Absent for what their config says.
        public var tells: Servo.RunTells?

        public init(
            approve: Servo.ApprovalPolicy? = nil,
            askTimeoutMs: Swift.UInt64? = nil,
            automation: Servo.AutomationRun? = nil,
            from: Swift.String? = nil,
            limits: Servo.SpendLimits? = nil,
            maxActiveMs: Swift.UInt64? = nil,
            maxTimeMs: Swift.UInt64? = nil,
            onAsk: Servo.OnAsk? = nil,
            outputSchema: [Swift.String: JSONValue]? = nil,
            permissions: Servo.PermissionMode? = nil,
            tells: Servo.RunTells? = nil
        ) {
            self.approve = approve
            self.askTimeoutMs = askTimeoutMs
            self.automation = automation
            self.from = from
            self.limits = limits
            self.maxActiveMs = maxActiveMs
            self.maxTimeMs = maxTimeMs
            self.onAsk = onAsk
            self.outputSchema = outputSchema
            self.permissions = permissions
            self.tells = tells
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case approve
            case askTimeoutMs = "ask_timeout_ms"
            case automation
            case from
            case limits
            case maxActiveMs = "max_active_ms"
            case maxTimeMs = "max_time_ms"
            case onAsk = "on_ask"
            case outputSchema = "output_schema"
            case permissions
            case tells
        }
    }

    /// The work a host has under way.
    public struct Running: Codable, Hashable, Sendable {
        /// How many agents work or wait for a slot.
        public var agents: Swift.Int
        /// How many background jobs are running.
        public var jobs: Swift.Int
        /// How many messages wait to be read.
        public var queued: Swift.Int
        /// How many slash commands are running, for whichever client.
        public var slash: Swift.Int
        /// Whether a turn or a person's command is running.
        public var turn: Swift.Bool

        public init(
            agents: Swift.Int = 0,
            jobs: Swift.Int,
            queued: Swift.Int,
            slash: Swift.Int = 0,
            turn: Swift.Bool
        ) {
            self.agents = agents
            self.jobs = jobs
            self.queued = queued
            self.slash = slash
            self.turn = turn
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case agents
            case jobs
            case queued
            case slash
            case turn
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            agents = try box.decodeIfPresent(Swift.Int.self, forKey: .agents) ?? 0
            jobs = try box.decode(Swift.Int.self, forKey: .jobs)
            queued = try box.decode(Swift.Int.self, forKey: .queued)
            slash = try box.decodeIfPresent(Swift.Int.self, forKey: .slash) ?? 0
            turn = try box.decode(Swift.Bool.self, forKey: .turn)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if agents != 0 { try box.encode(agents, forKey: .agents) }
            try box.encode(jobs, forKey: .jobs)
            try box.encode(queued, forKey: .queued)
            if slash != 0 { try box.encode(slash, forKey: .slash) }
            try box.encode(turn, forKey: .turn)
        }
    }

    /// A session that runs.
    public struct RunningRow: Codable, Hashable, Sendable {
        /// Whether it is a chat, which belongs to no project.
        public var chat: Swift.Bool
        /// The folder it works in.
        public var cwd: Swift.String
        public var id: Servo.SessionId
        /// As `SessionRow::root`.
        public var root: Swift.String?
        public var running: Servo.Now
        public var title: Swift.String?

        public init(
            chat: Swift.Bool = false,
            cwd: Swift.String,
            id: Servo.SessionId,
            root: Swift.String? = nil,
            running: Servo.Now,
            title: Swift.String? = nil
        ) {
            self.chat = chat
            self.cwd = cwd
            self.id = id
            self.root = root
            self.running = running
            self.title = title
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case chat
            case cwd
            case id
            case root
            case running
            case title
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            chat = try box.decodeIfPresent(Swift.Bool.self, forKey: .chat) ?? false
            cwd = try box.decode(Swift.String.self, forKey: .cwd)
            id = try box.decode(Servo.SessionId.self, forKey: .id)
            root = try box.decodeIfPresent(Swift.String.self, forKey: .root)
            running = try box.decode(Servo.Now.self, forKey: .running)
            title = try box.decodeIfPresent(Swift.String.self, forKey: .title)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if chat != false { try box.encode(chat, forKey: .chat) }
            try box.encode(cwd, forKey: .cwd)
            try box.encode(id, forKey: .id)
            try box.encodeIfPresent(root, forKey: .root)
            try box.encode(running, forKey: .running)
            try box.encodeIfPresent(title, forKey: .title)
        }
    }

    /// The sessions that run. One that nobody has written in yet is not among them.
    public struct RunningSessions: Codable, Hashable, Sendable {
        public var sessions: [Servo.RunningRow]

        public init(
            sessions: [Servo.RunningRow]
        ) {
            self.sessions = sessions
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case sessions
        }
    }

    /// The run that a session has going.
    public struct RunningWorkflow: Codable, Hashable, Sendable {
        /// Absent before the first step.
        public var at: Servo.WorkflowAt?
        public var name: Swift.String

        public init(
            at: Servo.WorkflowAt? = nil,
            name: Swift.String
        ) {
            self.at = at
            self.name = name
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case at
            case name
        }
    }

    /// What a `BlockKind::Sandbox` asks about.
    public struct SandboxBlock: Codable, Hashable, Sendable {
        /// Absent while it waits, and when it was dropped with its turn.
        public var answer: Servo.ApprovalDecision?
        public var approvalId: Servo.ApprovalId
        public var by: Servo.ApprovalBy?
        public var callId: Servo.CallId
        public var detail: Servo.Escalation

        public init(
            answer: Servo.ApprovalDecision? = nil,
            approvalId: Servo.ApprovalId,
            by: Servo.ApprovalBy? = nil,
            callId: Servo.CallId,
            detail: Servo.Escalation
        ) {
            self.answer = answer
            self.approvalId = approvalId
            self.by = by
            self.callId = callId
            self.detail = detail
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case answer
            case approvalId = "approval_id"
            case by
            case callId = "call_id"
            case detail
        }
    }

    /// What one executor enforces, for status, the prompt, and diagnostics.
    public struct SandboxPosture: Codable, Hashable, Sendable {
        /// Whether the executor can start commands on this machine.
        public var available: Swift.Bool
        /// The loopback egress broker's address, when allowlist mode is active.
        public var egressBroker: Swift.String?
        /// Always zero.
        public var escalationGrants: Swift.Int
        /// The selected executor id.
        public var executor: Swift.String
        /// Hosted plugin commands run outside this executor's containment.
        public var hostedBoundaryOutsideContainment: Swift.Bool
        /// Whether it can keep a session, or an agent, from writing to the project.
        public var keepsReadOnly: Swift.Bool
        /// The effective network policy.
        public var network: Servo.NetworkPolicy
        /// Read-denied paths, as shown to a person.
        public var protectedPaths: [Swift.String]
        /// Whether commands are confined at all.
        public var sandboxed: Swift.Bool
        /// One line describing the confinement.
        public var summary: Swift.String
        /// The workspace root, when a session context is known.
        public var workspace: Swift.String?
        /// Writable directories, as shown to a person.
        public var writablePaths: [Swift.String]

        public init(
            available: Swift.Bool,
            egressBroker: Swift.String? = nil,
            escalationGrants: Swift.Int = 0,
            executor: Swift.String,
            hostedBoundaryOutsideContainment: Swift.Bool = false,
            keepsReadOnly: Swift.Bool = false,
            network: Servo.NetworkPolicy,
            protectedPaths: [Swift.String] = [],
            sandboxed: Swift.Bool,
            summary: Swift.String,
            workspace: Swift.String? = nil,
            writablePaths: [Swift.String] = []
        ) {
            self.available = available
            self.egressBroker = egressBroker
            self.escalationGrants = escalationGrants
            self.executor = executor
            self.hostedBoundaryOutsideContainment = hostedBoundaryOutsideContainment
            self.keepsReadOnly = keepsReadOnly
            self.network = network
            self.protectedPaths = protectedPaths
            self.sandboxed = sandboxed
            self.summary = summary
            self.workspace = workspace
            self.writablePaths = writablePaths
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case available
            case egressBroker = "egress_broker"
            case escalationGrants = "escalation_grants"
            case executor
            case hostedBoundaryOutsideContainment = "hosted_boundary_outside_containment"
            case keepsReadOnly = "keeps_read_only"
            case network
            case protectedPaths = "protected_paths"
            case sandboxed
            case summary
            case workspace
            case writablePaths = "writable_paths"
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            available = try box.decode(Swift.Bool.self, forKey: .available)
            egressBroker = try box.decodeIfPresent(Swift.String.self, forKey: .egressBroker)
            escalationGrants = try box.decodeIfPresent(Swift.Int.self, forKey: .escalationGrants) ?? 0
            executor = try box.decode(Swift.String.self, forKey: .executor)
            hostedBoundaryOutsideContainment = try box.decodeIfPresent(Swift.Bool.self, forKey: .hostedBoundaryOutsideContainment) ?? false
            keepsReadOnly = try box.decodeIfPresent(Swift.Bool.self, forKey: .keepsReadOnly) ?? false
            network = try box.decode(Servo.NetworkPolicy.self, forKey: .network)
            protectedPaths = try box.decodeIfPresent([Swift.String].self, forKey: .protectedPaths) ?? []
            sandboxed = try box.decode(Swift.Bool.self, forKey: .sandboxed)
            summary = try box.decode(Swift.String.self, forKey: .summary)
            workspace = try box.decodeIfPresent(Swift.String.self, forKey: .workspace)
            writablePaths = try box.decodeIfPresent([Swift.String].self, forKey: .writablePaths) ?? []
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(available, forKey: .available)
            try box.encodeIfPresent(egressBroker, forKey: .egressBroker)
            if escalationGrants != 0 { try box.encode(escalationGrants, forKey: .escalationGrants) }
            try box.encode(executor, forKey: .executor)
            if hostedBoundaryOutsideContainment != false { try box.encode(hostedBoundaryOutsideContainment, forKey: .hostedBoundaryOutsideContainment) }
            if keepsReadOnly != false { try box.encode(keepsReadOnly, forKey: .keepsReadOnly) }
            try box.encode(network, forKey: .network)
            if protectedPaths != [] { try box.encode(protectedPaths, forKey: .protectedPaths) }
            try box.encode(sandboxed, forKey: .sandboxed)
            try box.encode(summary, forKey: .summary)
            try box.encodeIfPresent(workspace, forKey: .workspace)
            if writablePaths != [] { try box.encode(writablePaths, forKey: .writablePaths) }
        }
    }

    /// Say something on a page that is `ShowPage::open`.
    public struct SayOnPage: Codable, Hashable, Sendable {
        public var pageId: Swift.UInt64
        public var text: Swift.String

        public init(
            pageId: Swift.UInt64,
            text: Swift.String
        ) {
            self.pageId = pageId
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case pageId = "page_id"
            case text
        }
    }

    /// Look for sessions by what was said in them. Another search ends this one, so an app can ask
    /// at each key.
    public struct SearchSessions: Codable, Hashable, Sendable {
        /// How many sessions to find at most, which is 50 when it is left out.
        public var limit: Swift.Int?
        /// Only the sessions of the project that this folder is in.
        public var project: Swift.String?
        /// Only what was said on this day of UTC or later, as `YYYY-MM-DD`.
        public var since: Swift.String?
        /// The words that a message has to hold, all of them, in any order and in any case.
        /// Quotes keep words together.
        public var text: Swift.String

        public init(
            limit: Swift.Int? = nil,
            project: Swift.String? = nil,
            since: Swift.String? = nil,
            text: Swift.String
        ) {
            self.limit = limit
            self.project = project
            self.since = since
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case limit
            case project
            case since
            case text
        }
    }

    /// Remember that the owner has seen what the work in a session came to.
    public struct SeeSession: Codable, Hashable, Sendable {
        public var id: Servo.SessionId

        public init(
            id: Servo.SessionId
        ) {
            self.id = id
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case id
        }
    }

    /// Send a message as a turn of its own.
    public struct SendInput: Codable, Hashable, Sendable {
        /// Files uploaded with `Attach`. They go with the message, also when it is refused: one
        /// that is sent again needs them uploaded again.
        public var attachments: [Servo.AttachmentId]
        /// What is read right after it, as words that are not its sender's: see
        /// `Input::beside`.
        public var beside: [Servo.OutsideText]
        /// Lines of files that the person selected: see
        /// `Input::excerpts`. An agent takes none.
        public var excerpts: [Servo.Excerpt]
        /// Where in `text` the person typed the name of a file or a skill, in bytes: see
        /// `Input::expand`. A client that has no person at it sends
        /// none.
        public var expand: [Servo.Range_of_uint]
        /// Where the text came from, when it is not the sender's own: see
        /// `Input::from`.
        public var from: Swift.String?
        /// Whether it goes ahead of the messages that already wait, as in
        /// `Input::front`: a person who edits the one that is next
        /// gets it back where it was. An agent reads its messages in the order they come,
        /// and takes no notice of it.
        public var front: Swift.Bool
        /// A name of the client's own for this message: see
        /// `Input::send_id`. A client that heard no answer sends the
        /// same message again with the same name, and it is sent once.
        public var sendId: Servo.QueueId?
        /// What the session is held to for a run that begins with this message: see
        /// `Input::terms`. Refused as `busy` while anything is at work.
        public var terms: Servo.RunTerms?
        public var text: Swift.String
        /// The line as the person typed it, when `text` is not that: see
        /// `Input::typed`.
        public var typed: Swift.String?

        public init(
            attachments: [Servo.AttachmentId] = [],
            beside: [Servo.OutsideText] = [],
            excerpts: [Servo.Excerpt] = [],
            expand: [Servo.Range_of_uint] = [],
            from: Swift.String? = nil,
            front: Swift.Bool = false,
            sendId: Servo.QueueId? = nil,
            terms: Servo.RunTerms? = nil,
            text: Swift.String,
            typed: Swift.String? = nil
        ) {
            self.attachments = attachments
            self.beside = beside
            self.excerpts = excerpts
            self.expand = expand
            self.from = from
            self.front = front
            self.sendId = sendId
            self.terms = terms
            self.text = text
            self.typed = typed
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case attachments
            case beside
            case excerpts
            case expand
            case from
            case front
            case sendId = "send_id"
            case terms
            case text
            case typed
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            attachments = try box.decodeIfPresent([Servo.AttachmentId].self, forKey: .attachments) ?? []
            beside = try box.decodeIfPresent([Servo.OutsideText].self, forKey: .beside) ?? []
            excerpts = try box.decodeIfPresent([Servo.Excerpt].self, forKey: .excerpts) ?? []
            expand = try box.decodeIfPresent([Servo.Range_of_uint].self, forKey: .expand) ?? []
            from = try box.decodeIfPresent(Swift.String.self, forKey: .from)
            front = try box.decodeIfPresent(Swift.Bool.self, forKey: .front) ?? false
            sendId = try box.decodeIfPresent(Servo.QueueId.self, forKey: .sendId)
            terms = try box.decodeIfPresent(Servo.RunTerms.self, forKey: .terms)
            text = try box.decode(Swift.String.self, forKey: .text)
            typed = try box.decodeIfPresent(Swift.String.self, forKey: .typed)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if attachments != [] { try box.encode(attachments, forKey: .attachments) }
            if beside != [] { try box.encode(beside, forKey: .beside) }
            if excerpts != [] { try box.encode(excerpts, forKey: .excerpts) }
            if expand != [] { try box.encode(expand, forKey: .expand) }
            try box.encodeIfPresent(from, forKey: .from)
            if front != false { try box.encode(front, forKey: .front) }
            try box.encodeIfPresent(sendId, forKey: .sendId)
            try box.encodeIfPresent(terms, forKey: .terms)
            try box.encode(text, forKey: .text)
            try box.encodeIfPresent(typed, forKey: .typed)
        }
    }

    /// Send a message that was not sent when the session was last open.
    public struct SendUnsent: Codable, Hashable, Sendable {
        public var queueId: Servo.QueueId

        public init(
            queueId: Servo.QueueId
        ) {
            self.queueId = queueId
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case queueId = "queue_id"
        }
    }

    /// The turn a message will be read in.
    public struct Sent: Codable, Hashable, Sendable {
        public var turnId: Servo.TurnId

        public init(
            turnId: Servo.TurnId
        ) {
            self.turnId = turnId
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case turnId = "turn_id"
        }
    }

    /// The first and the last event that a block was made from.
    public struct Seqs: Codable, Hashable, Sendable {
        public var first: Swift.UInt64
        public var last: Swift.UInt64

        public init(
            first: Swift.UInt64,
            last: Swift.UInt64
        ) {
            self.first = first
            self.last = last
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case first
            case last
        }
    }

    /// What the endpoint says served a reply, which can differ from what was asked
    /// for: a gateway may route a request to another model, and a dated snapshot
    /// answers to an alias.
    public struct ServedBy: Codable, Hashable, Sendable {
        public var model: Swift.String?
        /// The models that a router chose for the reply, when a router is what was asked. It is
        /// apart from `model` because none of them is a surprise.
        public var routed: Servo.Routed?
        public var serviceTier: Swift.String?
        public var systemFingerprint: Swift.String?

        public init(
            model: Swift.String? = nil,
            routed: Servo.Routed? = nil,
            serviceTier: Swift.String? = nil,
            systemFingerprint: Swift.String? = nil
        ) {
            self.model = model
            self.routed = routed
            self.serviceTier = serviceTier
            self.systemFingerprint = systemFingerprint
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case model
            case routed
            case serviceTier = "service_tier"
            case systemFingerprint = "system_fingerprint"
        }
    }

    /// What came of one `GivenServer`.
    public struct ServerOutcome: Codable, Hashable, Sendable {
        /// The command it is, or nothing for one that is left out.
        public var command: Swift.String?
        /// Its program or the address of its host, or why it is left out.
        public var detail: Swift.String
        /// What the client calls it.
        public var name: Swift.String

        public init(
            command: Swift.String? = nil,
            detail: Swift.String,
            name: Swift.String
        ) {
            self.command = command
            self.detail = detail
            self.name = name
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case command
            case detail
            case name
        }
    }

    /// What came of `GiveServers`.
    public struct ServersGiven: Codable, Hashable, Sendable {
        /// What came of each, in the order they were given. The project's own servers that wait for
        /// an approval come after them.
        public var servers: [Servo.ServerOutcome]
        /// Whether the turn that runs has to end first. Nothing is known of them until then.
        public var waits: Swift.Bool

        public init(
            servers: [Servo.ServerOutcome],
            waits: Swift.Bool
        ) {
            self.servers = servers
            self.waits = waits
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case servers
            case waits
        }
    }

    /// A command that Servo itself has, which a command of the model ran.
    public struct ServoCommand: Codable, Hashable, Sendable {
        /// Its first word, such as `start`, or the tool of the MCP server.
        public var action: Swift.String?
        /// Its name, such as `job`. That of an MCP server starts with `mcp-`.
        public var name: Swift.String

        public init(
            action: Swift.String? = nil,
            name: Swift.String
        ) {
            self.action = action
            self.name = name
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case action
            case name
        }
    }

    /// What a card about a session says beyond its row. What is not known is left out.
    public struct SessionCard: Codable, Hashable, Sendable {
        /// How its files differ from when it began. Only a session that runs knows that.
        public var changes: Servo.CardChanges?
        /// How full its context is, in percent.
        public var context: Swift.Int?
        /// What the session and its agents cost, in trillionths of a US dollar.
        public var cost: Swift.UInt64?
        /// Left out for the model's own default.
        public var effort: Servo.ReasoningEffort?
        /// How many of its background jobs run.
        public var jobs: Swift.Int
        /// As `provider/model`.
        public var model: Swift.String
        public var text: Servo.CardText?

        public init(
            changes: Servo.CardChanges? = nil,
            context: Swift.Int? = nil,
            cost: Swift.UInt64? = nil,
            effort: Servo.ReasoningEffort? = nil,
            jobs: Swift.Int,
            model: Swift.String,
            text: Servo.CardText? = nil
        ) {
            self.changes = changes
            self.context = context
            self.cost = cost
            self.effort = effort
            self.jobs = jobs
            self.model = model
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case changes
            case context
            case cost
            case effort
            case jobs
            case model
            case text
        }
    }

    /// An open session is over, or its host is gone. Its handle is good for nothing after.
    public struct SessionEnded: Codable, Hashable, Sendable {
        public var handle: Swift.String
        public var how: Servo.Ending
        /// What went wrong, when something did and is known.
        public var problem: Servo.Warning?

        public init(
            handle: Swift.String,
            how: Servo.Ending,
            problem: Servo.Warning? = nil
        ) {
            self.handle = handle
            self.how = how
            self.problem = problem
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case handle
            case how
            case problem
        }
    }

    public struct SessionExported: Codable, Hashable, Sendable {
        public var bytes: Swift.UInt64
        public var path: Swift.String

        public init(
            bytes: Swift.UInt64,
            path: Swift.String
        ) {
            self.bytes = bytes
            self.path = path
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case bytes
            case path
        }
    }

    /// Identifies a session; also its directory name.
    public struct SessionId: RawRepresentable, Codable, Hashable, Sendable {
        public var rawValue: Swift.String

        public init(rawValue: Swift.String) {
            self.rawValue = rawValue
        }
    }

    /// One page of the stored sessions.
    public struct SessionList: Codable, Hashable, Sendable {
        /// Whether others come after these.
        public var more: Swift.Bool
        public var sessions: [Servo.SessionRow]
        /// What there is to say of sessions that could not be read.
        public var warnings: [Servo.Warning]

        public init(
            more: Swift.Bool,
            sessions: [Servo.SessionRow],
            warnings: [Servo.Warning] = []
        ) {
            self.more = more
            self.sessions = sessions
            self.warnings = warnings
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case more
            case sessions
            case warnings
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            more = try box.decode(Swift.Bool.self, forKey: .more)
            sessions = try box.decode([Servo.SessionRow].self, forKey: .sessions)
            warnings = try box.decodeIfPresent([Servo.Warning].self, forKey: .warnings) ?? []
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(more, forKey: .more)
            try box.encode(sessions, forKey: .sessions)
            if warnings != [] { try box.encode(warnings, forKey: .warnings) }
        }
    }

    /// An open session goes on in another folder: a new one that got a worktree for its first
    /// message, as another session, or a chat that was made a project, under the same `id`. The
    /// handle is now that one's, and the app joins it anew.
    public struct SessionMoved: Codable, Hashable, Sendable {
        /// Nothing for a folder whose name is not UTF-8.
        public var cwd: Swift.String?
        public var handle: Swift.String
        public var id: Servo.SessionId

        public init(
            cwd: Swift.String? = nil,
            handle: Swift.String,
            id: Servo.SessionId
        ) {
            self.cwd = cwd
            self.handle = handle
            self.id = id
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case cwd
            case handle
            case id
        }
    }

    public struct SessionRenamed: Codable, Hashable, Sendable {
        /// The name as it is kept.
        public var title: Swift.String

        public init(
            title: Swift.String
        ) {
            self.title = title
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case title
        }
    }

    /// A stored session.
    public struct SessionRow: Codable, Hashable, Sendable {
        /// The encoder serving `provider`.
        public var api: Swift.String
        public var archived: Swift.Bool
        /// The branch that its folder is on now.
        public var branch: Swift.String?
        /// Whether it is a chat, which belongs to no project. One that was moved is none.
        public var chat: Swift.Bool
        /// RFC 3339 UTC with millisecond precision, like every timestamp servo writes.
        public var createdAt: Swift.String
        /// The directory the session was started in; `session resume` with no id
        /// picks the newest session a person started with this cwd.
        public var cwd: Swift.String
        /// How many spawns separate a session a plugin started from one a person did:
        /// `0` for a session someone started, `1` for its children, and so on. This is
        /// what a spawn's `max_depth` is checked against, so a resumed child cannot
        /// start deeper than the process it runs in would allow. Absent in a meta
        /// written before child sessions existed, and read as `0`.
        public var depth: Swift.Int
        /// What its work came to while nobody looked, until the owner has seen it.
        public var ended: Servo.LastEvent?
        /// Set for a session copied from another one at a finished turn.
        public var forkedFrom: Servo.ForkedFrom?
        public var id: Servo.SessionId
        /// Whether the owner keeps its files from every cleanup.
        public var kept: Swift.Bool
        public var model: Swift.String
        /// Set for a session a plugin spawned under another one.
        public var parentId: Servo.SessionId?
        /// Whether lists show it first.
        public var pinned: Swift.Bool
        public var provider: Swift.String
        /// The project it is part of: the main checkout of its repository, or its folder.
        public var root: Swift.String?
        /// What it does, when it runs.
        public var running: Servo.Now?
        public var servoVersion: Swift.String
        /// Where it was started. Absent for a session from before this was recorded, and for an
        /// agent's.
        public var source: Servo.SessionSource?
        public var status: Servo.SessionStatus
        /// The first line of the first user message, shortened for a listing. Absent
        /// until the session has been given something to do.
        public var title: Swift.String?
        public var updatedAt: Swift.String

        public init(
            api: Swift.String,
            archived: Swift.Bool = false,
            branch: Swift.String? = nil,
            chat: Swift.Bool = false,
            createdAt: Swift.String,
            cwd: Swift.String,
            depth: Swift.Int = 0,
            ended: Servo.LastEvent? = nil,
            forkedFrom: Servo.ForkedFrom? = nil,
            id: Servo.SessionId,
            kept: Swift.Bool = false,
            model: Swift.String,
            parentId: Servo.SessionId? = nil,
            pinned: Swift.Bool = false,
            provider: Swift.String,
            root: Swift.String? = nil,
            running: Servo.Now? = nil,
            servoVersion: Swift.String,
            source: Servo.SessionSource? = nil,
            status: Servo.SessionStatus,
            title: Swift.String? = nil,
            updatedAt: Swift.String
        ) {
            self.api = api
            self.archived = archived
            self.branch = branch
            self.chat = chat
            self.createdAt = createdAt
            self.cwd = cwd
            self.depth = depth
            self.ended = ended
            self.forkedFrom = forkedFrom
            self.id = id
            self.kept = kept
            self.model = model
            self.parentId = parentId
            self.pinned = pinned
            self.provider = provider
            self.root = root
            self.running = running
            self.servoVersion = servoVersion
            self.source = source
            self.status = status
            self.title = title
            self.updatedAt = updatedAt
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case api
            case archived
            case branch
            case chat
            case createdAt = "created_at"
            case cwd
            case depth
            case ended
            case forkedFrom = "forked_from"
            case id
            case kept
            case model
            case parentId = "parent_id"
            case pinned
            case provider
            case root
            case running
            case servoVersion = "servo_version"
            case source
            case status
            case title
            case updatedAt = "updated_at"
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            api = try box.decode(Swift.String.self, forKey: .api)
            archived = try box.decodeIfPresent(Swift.Bool.self, forKey: .archived) ?? false
            branch = try box.decodeIfPresent(Swift.String.self, forKey: .branch)
            chat = try box.decodeIfPresent(Swift.Bool.self, forKey: .chat) ?? false
            createdAt = try box.decode(Swift.String.self, forKey: .createdAt)
            cwd = try box.decode(Swift.String.self, forKey: .cwd)
            depth = try box.decodeIfPresent(Swift.Int.self, forKey: .depth) ?? 0
            ended = try box.decodeIfPresent(Servo.LastEvent.self, forKey: .ended)
            forkedFrom = try box.decodeIfPresent(Servo.ForkedFrom.self, forKey: .forkedFrom)
            id = try box.decode(Servo.SessionId.self, forKey: .id)
            kept = try box.decodeIfPresent(Swift.Bool.self, forKey: .kept) ?? false
            model = try box.decode(Swift.String.self, forKey: .model)
            parentId = try box.decodeIfPresent(Servo.SessionId.self, forKey: .parentId)
            pinned = try box.decodeIfPresent(Swift.Bool.self, forKey: .pinned) ?? false
            provider = try box.decode(Swift.String.self, forKey: .provider)
            root = try box.decodeIfPresent(Swift.String.self, forKey: .root)
            running = try box.decodeIfPresent(Servo.Now.self, forKey: .running)
            servoVersion = try box.decode(Swift.String.self, forKey: .servoVersion)
            source = try box.decodeIfPresent(Servo.SessionSource.self, forKey: .source)
            status = try box.decode(Servo.SessionStatus.self, forKey: .status)
            title = try box.decodeIfPresent(Swift.String.self, forKey: .title)
            updatedAt = try box.decode(Swift.String.self, forKey: .updatedAt)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(api, forKey: .api)
            if archived != false { try box.encode(archived, forKey: .archived) }
            try box.encodeIfPresent(branch, forKey: .branch)
            if chat != false { try box.encode(chat, forKey: .chat) }
            try box.encode(createdAt, forKey: .createdAt)
            try box.encode(cwd, forKey: .cwd)
            if depth != 0 { try box.encode(depth, forKey: .depth) }
            try box.encodeIfPresent(ended, forKey: .ended)
            try box.encodeIfPresent(forkedFrom, forKey: .forkedFrom)
            try box.encode(id, forKey: .id)
            if kept != false { try box.encode(kept, forKey: .kept) }
            try box.encode(model, forKey: .model)
            try box.encodeIfPresent(parentId, forKey: .parentId)
            if pinned != false { try box.encode(pinned, forKey: .pinned) }
            try box.encode(provider, forKey: .provider)
            try box.encodeIfPresent(root, forKey: .root)
            try box.encodeIfPresent(running, forKey: .running)
            try box.encode(servoVersion, forKey: .servoVersion)
            try box.encodeIfPresent(source, forKey: .source)
            try box.encode(status, forKey: .status)
            try box.encodeIfPresent(title, forKey: .title)
            try box.encode(updatedAt, forKey: .updatedAt)
        }
    }

    /// Where a session was started.
    public enum SessionSource: RawRepresentable, Codable, Hashable, Sendable {
        case terminal
        case automation
        /// An app, over `servo rpc`.
        case app
        /// `servo run`.
        case run
        /// One that this version does not know.
        case unknown
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "terminal": self = .terminal
            case "automation": self = .automation
            case "app": self = .app
            case "run": self = .run
            case "unknown": self = .unknown
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .terminal: "terminal"
            case .automation: "automation"
            case .app: "app"
            case .run: "run"
            case .unknown: "unknown"
            case .newer(let word): word
            }
        }
    }

    /// Which session this is, and where it works.
    public struct SessionState: Codable, Hashable, Sendable {
        /// The branch checked out in `cwd`.
        public var branch: Swift.String?
        public var cwd: Swift.String?
        public var id: Servo.SessionId
        /// The paths that a file a person attaches may not be read from. Nothing when the host
        /// cannot say, and then only files inside `cwd` may be.
        public var readDenied: [Swift.String]?
        public var title: Swift.String?

        public init(
            branch: Swift.String? = nil,
            cwd: Swift.String? = nil,
            id: Servo.SessionId,
            readDenied: [Swift.String]? = nil,
            title: Swift.String? = nil
        ) {
            self.branch = branch
            self.cwd = cwd
            self.id = id
            self.readDenied = readDenied
            self.title = title
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case branch
            case cwd
            case id
            case readDenied = "read_denied"
            case title
        }
    }

    /// Where a session stands, as far as its last turn says.
    ///
    /// This is a convenience for a listing, not a lock: a process that dies mid-turn
    /// leaves `active` behind, and opening the session is what corrects it.
    public enum SessionStatus: RawRepresentable, Codable, Hashable, Sendable {
        /// A turn is in flight.
        case active
        /// The last turn finished.
        case idle
        /// The last turn was interrupted.
        case interrupted
        /// The last turn ended in a model or store failure.
        case error
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "active": self = .active
            case "idle": self = .idle
            case "interrupted": self = .interrupted
            case "error": self = .error
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .active: "active"
            case .idle: "idle"
            case .interrupted: "interrupted"
            case .error: "error"
            case .newer(let word): word
            }
        }
    }

    /// What changed among the sessions that run, after `WatchSessions`.
    public struct SessionsChanged: Codable, Hashable, Sendable {
        /// Each that is new or does something else, as it is now.
        public var changed: [Servo.RunningRow]
        /// Those that run no longer.
        public var removed: [Servo.SessionId]

        public init(
            changed: [Servo.RunningRow],
            removed: [Servo.SessionId]
        ) {
            self.changed = changed
            self.removed = removed
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case changed
            case removed
        }
    }

    /// Change one thing about the session.
    public enum Set: Codable, Hashable, Sendable {
        /// The model the next turns ask, as `provider/model`.
        case model(Swift.String)
        /// The effort the next turns ask for; `None` is the model's own default.
        case effort(Swift.String?)
        /// What a listing calls the session.
        case name(Swift.String)
        /// What happens to the commands no entry decides, from the next one on.
        case mode(Servo.PermissionMode)
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        private enum CodingKeys: Swift.String, CodingKey {
            case model
            case effort
            case name
            case mode
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            if box.contains(.model) {
                self = .model(try box.decode(Swift.String.self, forKey: .model))
            } else if box.contains(.effort) {
                self = .effort(try box.decodeIfPresent(Swift.String.self, forKey: .effort))
            } else if box.contains(.name) {
                self = .name(try box.decode(Swift.String.self, forKey: .name))
            } else if box.contains(.mode) {
                self = .mode(try box.decode(Servo.PermissionMode.self, forKey: .mode))
            } else {
                self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .model(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(it, forKey: .model)
            case .effort(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(it, forKey: .effort)
            case .name(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(it, forKey: .name)
            case .mode(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(it, forKey: .mode)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// Set what this session and its agents may cost in all, in place of
    /// `budgeting.limits.cost`. The log keeps it for a resume, and `ReadSpendingTotals` says
    /// what it is.
    public struct SetBudget: Codable, Hashable, Sendable {
        /// US dollars, above zero. Absent or `null` for no limit.
        public var cost: Swift.Double?

        public init(
            cost: Swift.Double? = nil
        ) {
            self.cost = cost
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case cost
        }
    }

    /// Have new sessions start on a model, in the owner's config.
    public struct SetDefaultModel: Codable, Hashable, Sendable {
        /// The effort it is asked for. Without one that is left to the model.
        public var effort: Swift.String?
        /// As `provider/model`.
        public var model: Swift.String

        public init(
            effort: Swift.String? = nil,
            model: Swift.String
        ) {
            self.effort = effort
            self.model = model
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case effort
            case model
        }
    }

    /// Give a configured provider another key, once the provider has taken it. Nothing is written
    /// when it refuses the key or does not answer.
    public struct SetProviderKey: Codable, Hashable, Sendable {
        public var key: Servo.SetupKey
        /// What the config calls the provider.
        public var name: Swift.String

        public init(
            key: Servo.SetupKey,
            name: Swift.String
        ) {
            self.key = key
            self.name = name
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case key
            case name
        }
    }

    /// Set one key of the owner's config, or of a trusted project's. Nothing is written when
    /// the result would not be read.
    public struct SetSetting: Codable, Hashable, Sendable {
        /// A folder of the project, for `ConfigScope::Project`.
        public var cwd: Swift.String?
        /// As `ConfigSetting::key` has it, or one below that.
        public var key: Swift.String
        public var scope: Servo.ConfigScope
        public var value: JSONValue

        public init(
            cwd: Swift.String? = nil,
            key: Swift.String,
            scope: Servo.ConfigScope = Servo.ConfigScope.user,
            value: JSONValue
        ) {
            self.cwd = cwd
            self.key = key
            self.scope = scope
            self.value = value
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case cwd
            case key
            case scope
            case value
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            cwd = try box.decodeIfPresent(Swift.String.self, forKey: .cwd)
            key = try box.decode(Swift.String.self, forKey: .key)
            scope = try box.decodeIfPresent(Servo.ConfigScope.self, forKey: .scope) ?? Servo.ConfigScope.user
            value = try box.decode(JSONValue.self, forKey: .value)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(cwd, forKey: .cwd)
            try box.encode(key, forKey: .key)
            if scope != Servo.ConfigScope.user { try box.encode(scope, forKey: .scope) }
            try box.encode(value, forKey: .value)
        }
    }

    /// Change what a project is called and how it is shown. What is left out stays as it is.
    public struct SetWorkspace: Codable, Hashable, Sendable {
        /// As for `icon`.
        public var color: Swift.String?
        /// Whether it and its sessions are left out of the lists, which ends when a session is
        /// started there.
        public var hidden: Swift.Bool?
        /// At most 40 letters, digits, `.`, and `-`. An empty one goes back to the default.
        public var icon: Swift.String?
        /// At most 80 characters. An empty one goes back to the name of the folder.
        public var name: Swift.String?
        /// As `Workspace::root` has it.
        public var root: Swift.String

        public init(
            color: Swift.String? = nil,
            hidden: Swift.Bool? = nil,
            icon: Swift.String? = nil,
            name: Swift.String? = nil,
            root: Swift.String
        ) {
            self.color = color
            self.hidden = hidden
            self.icon = icon
            self.name = name
            self.root = root
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case color
            case hidden
            case icon
            case name
            case root
        }
    }

    public struct Settings: Codable, Hashable, Sendable {
        public var settings: [Servo.ConfigSetting]
        /// What stopped the config of the folder from being read. The owner's own is what is
        /// listed then.
        public var warnings: [Servo.Warning]

        public init(
            settings: [Servo.ConfigSetting],
            warnings: [Servo.Warning] = []
        ) {
            self.settings = settings
            self.warnings = warnings
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case settings
            case warnings
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            settings = try box.decode([Servo.ConfigSetting].self, forKey: .settings)
            warnings = try box.decodeIfPresent([Servo.Warning].self, forKey: .warnings) ?? []
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(settings, forKey: .settings)
            if warnings != [] { try box.encode(warnings, forKey: .warnings) }
        }
    }

    /// Where the session goes on.
    public struct Settled: Codable, Hashable, Sendable {
        /// The session that took its place. Nothing when it stays.
        public var moved: Servo.Moved?
        /// What to tell the person: which worktree it got, or why it got none.
        public var note: Swift.String?

        public init(
            moved: Servo.Moved? = nil,
            note: Swift.String? = nil
        ) {
            self.moved = moved
            self.note = note
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case moved
            case note
        }
    }

    /// Where the key of a provider that is being set up comes from.
    public enum SetupKey: Codable, Hashable, Sendable {
        /// It needs none.
        case none
        /// The environment variable that holds it.
        case env(Swift.String)
        /// The key itself, which is stored in the keychain.
        case given(Swift.String)
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        private enum CodingKeys: Swift.String, CodingKey {
            case env
            case given
        }

        public init(from decoder: any Decoder) throws {
            let whole = try decoder.singleValueContainer()
            if let word = try? whole.decode(Swift.String.self) {
                switch word {
                case "none": self = .none
                default: self = .newer(.string(word))
                }
                return
            }
            let box = try decoder.container(keyedBy: CodingKeys.self)
            if box.contains(.env) {
                self = .env(try box.decode(Swift.String.self, forKey: .env))
            } else if box.contains(.given) {
                self = .given(try box.decode(Swift.String.self, forKey: .given))
            } else {
                self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .none:
                var box = encoder.singleValueContainer()
                try box.encode("none")
            case .env(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(it, forKey: .env)
            case .given(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(it, forKey: .given)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// Hex-encoded sha256. A stored hash must keep verifying, so this is only ever
    /// derived from the bytes themselves.
    public struct Sha256Hex: RawRepresentable, Codable, Hashable, Sendable {
        public var rawValue: Swift.String

        public init(rawValue: Swift.String) {
            self.rawValue = rawValue
        }
    }

    /// One of the things there is to read of a row.
    public enum Sheet: RawRepresentable, Codable, Hashable, Sendable {
        /// What it is, in words.
        case details
        /// The records it was read from, as `PagePart::Record`s.
        case records
        /// The request that went to the model for it.
        case request
        /// The body of that request, exactly as it was sent.
        case requestBody
        /// What a reviewer was sent about it.
        case review
        /// The same, exactly as it is kept.
        case reviewBody
        /// What has the whole page once the row is opened, when that is more than its details.
        case whole
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "details": self = .details
            case "records": self = .records
            case "request": self = .request
            case "request_body": self = .requestBody
            case "review": self = .review
            case "review_body": self = .reviewBody
            case "whole": self = .whole
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .details: "details"
            case .records: "records"
            case .request: "request"
            case .requestBody: "request_body"
            case .review: "review"
            case .reviewBody: "review_body"
            case .whole: "whole"
            case .newer(let word): word
            }
        }
    }

    /// The command that started, which its `shell.*` events name.
    public struct ShellStarted: Codable, Hashable, Sendable {
        public var shellId: Servo.CallId

        public init(
            shellId: Servo.CallId
        ) {
            self.shellId = shellId
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case shellId = "shell_id"
        }
    }

    /// Show the conversation of an agent, and answer once the person has gone back.
    public struct ShowAgent: Codable, Hashable, Sendable {
        /// The agent's own session.
        public var agent: Servo.SessionId

        public init(
            agent: Servo.SessionId
        ) {
            self.agent = agent
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case agent
        }
    }

    /// Show a page, and answer once the person has closed it.
    public struct ShowPage: Codable, Hashable, Sendable {
        public var content: Servo.ShownContent
        /// Whether the command goes on while the page is up, and takes an `ActOnPage`.
        public var open: Swift.Bool
        /// What `ReadDetail` names it by while it is open.
        public var pageId: Swift.UInt64
        public var title: Swift.String

        public init(
            content: Servo.ShownContent,
            open: Swift.Bool = false,
            pageId: Swift.UInt64,
            title: Swift.String
        ) {
            self.content = content
            self.open = open
            self.pageId = pageId
            self.title = title
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case content
            case open
            case pageId = "page_id"
            case title
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            content = try box.decode(Servo.ShownContent.self, forKey: .content)
            open = try box.decodeIfPresent(Swift.Bool.self, forKey: .open) ?? false
            pageId = try box.decode(Swift.UInt64.self, forKey: .pageId)
            title = try box.decode(Swift.String.self, forKey: .title)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(content, forKey: .content)
            if open != false { try box.encode(open, forKey: .open) }
            try box.encode(pageId, forKey: .pageId)
            try box.encode(title, forKey: .title)
        }
    }

    /// How a session is shown in an app.
    public enum Shown: RawRepresentable, Codable, Hashable, Sendable {
        /// Its owner is there.
        case surface
        /// Nobody is said to be there, as for an answer from a notification.
        case preview
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "surface": self = .surface
            case "preview": self = .preview
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .surface: "surface"
            case .preview: "preview"
            case .newer(let word): word
            }
        }
    }

    /// What a page holds, as `PageContent` does.
    public enum ShownContent: Codable, Hashable, Sendable {
        case text(Text)
        case parts(Parts)
        case table(Table)
        case browser(Browser)
        case diagram(Diagram)
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        public struct Text: Codable, Hashable, Sendable {
            public var text: Swift.String

            public init(
                text: Swift.String
            ) {
                self.text = text
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case text
            }
        }

        public struct Parts: Codable, Hashable, Sendable {
            public var parts: [Servo.PagePart]

            public init(
                parts: [Servo.PagePart]
            ) {
                self.parts = parts
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case parts
            }
        }

        public struct Table: Codable, Hashable, Sendable {
            public var columns: [Swift.String]
            public var rows: [Servo.ShownRow]

            public init(
                columns: [Swift.String],
                rows: [Servo.ShownRow]
            ) {
                self.columns = columns
                self.rows = rows
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case columns
                case rows
            }
        }

        public struct Browser: Codable, Hashable, Sendable {
            public var browser: Servo.Browser

            public init(
                browser: Servo.Browser
            ) {
                self.browser = browser
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case browser
            }
        }

        public struct Diagram: Codable, Hashable, Sendable {
            public var diagram: Servo.Diagram

            public init(
                diagram: Servo.Diagram
            ) {
                self.diagram = diagram
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case diagram
            }
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case type
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            switch try box.decode(Swift.String.self, forKey: .type) {
            case "text": self = .text(try Text(from: decoder))
            case "parts": self = .parts(try Parts(from: decoder))
            case "table": self = .table(try Table(from: decoder))
            case "browser": self = .browser(try Browser(from: decoder))
            case "diagram": self = .diagram(try Diagram(from: decoder))
            default: self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .text(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("text", forKey: .type)
                try it.encode(to: encoder)
            case .parts(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("parts", forKey: .type)
                try it.encode(to: encoder)
            case .table(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("table", forKey: .type)
                try it.encode(to: encoder)
            case .browser(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("browser", forKey: .type)
                try it.encode(to: encoder)
            case .diagram(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("diagram", forKey: .type)
                try it.encode(to: encoder)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// One row of a table page.
    public struct ShownRow: Codable, Hashable, Sendable {
        public var cells: [Swift.String]
        /// Whether `ReadDetail` has something for it.
        public var hasDetail: Swift.Bool

        public init(
            cells: [Swift.String],
            hasDetail: Swift.Bool = false
        ) {
            self.cells = cells
            self.hasDetail = hasDetail
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case cells
            case hasDetail = "has_detail"
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            cells = try box.decode([Swift.String].self, forKey: .cells)
            hasDetail = try box.decodeIfPresent(Swift.Bool.self, forKey: .hasDetail) ?? false
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(cells, forKey: .cells)
            if hasDetail != false { try box.encode(hasDetail, forKey: .hasDetail) }
        }
    }

    /// Begin to sign in. `GitHubSignedIn` says how it went. One that is under way ends without it.
    public struct SignInToGitHub: Codable, Hashable, Sendable {

        public init() {}
    }

    /// Forget Servo's sign-in on this computer. The owner withdraws it on GitHub.
    public struct SignOutOfGitHub: Codable, Hashable, Sendable {

        public init() {}
    }

    public struct SkillBlock: Codable, Hashable, Sendable {
        public var name: Swift.String

        public init(
            name: Swift.String
        ) {
            self.name = name
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case name
        }
    }

    /// A stored session that could not be read.
    public struct Skipped: Codable, Hashable, Sendable {
        public var id: Servo.SessionId
        public var why: Swift.String

        public init(
            id: Servo.SessionId,
            why: Swift.String
        ) {
            self.id = id
            self.why = why
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case id
            case why
        }
    }

    /// The answer to `RunSlash`.
    public struct SlashEnded: Codable, Hashable, Sendable {
        /// Whether it said that it did what was asked of it, which it says when nothing else
        /// shows that it did.
        public var done: Swift.Bool
        public var outcome: Servo.SlashOutcome

        public init(
            done: Swift.Bool = false,
            outcome: Servo.SlashOutcome
        ) {
            self.done = done
            self.outcome = outcome
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case done
            case outcome
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            done = try box.decodeIfPresent(Swift.Bool.self, forKey: .done) ?? false
            outcome = try box.decode(Servo.SlashOutcome.self, forKey: .outcome)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if done != false { try box.encode(done, forKey: .done) }
            try box.encode(outcome, forKey: .outcome)
        }
    }

    /// How a slash command ended, when it did not fail.
    public enum SlashOutcome: RawRepresentable, Codable, Hashable, Sendable {
        case done
        /// It was cancelled, and changed nothing.
        case cancelled
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "done": self = .done
            case "cancelled": self = .cancelled
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .done: "done"
            case .cancelled: "cancelled"
            case .newer(let word): word
            }
        }
    }

    /// One slash command, with what a surface needs before it runs it.
    public struct SlashState: Codable, Hashable, Sendable {
        /// What it does, for the line that says so while it runs. A host from before there was
        /// one says nothing.
        public var activity: Servo.CommandActivity?
        /// The other spellings it answers to.
        public var aliases: [Swift.String]
        /// Whether `CancelSlash` stops it.
        public var cancellable: Swift.Bool
        /// What it does in full, for `/help <name>`.
        public var details: Swift.String
        /// Whether the typed line is shown in the conversation.
        public var echoed: Swift.Bool
        /// The names of the inputs it takes as `name=value`.
        public var inputs: [Swift.String]
        /// What kind of command it is, when it is not an ordinary one.
        public var kind: Swift.String?
        /// The name, without the slash.
        public var name: Swift.String
        /// Whether it opens a page or a list, changes to another session, or acts on the terminal
        /// itself, so that a surface without these has no use for it.
        public var opens: Swift.Bool
        /// What it adds to `/help` besides itself.
        public var section: Servo.HelpSection?
        /// The subcommands it takes, each documented like a command of its own.
        public var subcommands: [Servo.CommandDoc]
        /// One line, for the listing.
        public var summary: Swift.String
        /// What it is for, which is where `/help` lists it.
        public var topic: Servo.HelpTopic?
        /// The arguments it takes, without the name: `[session-id]`.
        public var usage: Swift.String

        public init(
            activity: Servo.CommandActivity? = nil,
            aliases: [Swift.String] = [],
            cancellable: Swift.Bool,
            details: Swift.String = "",
            echoed: Swift.Bool,
            inputs: [Swift.String] = [],
            kind: Swift.String? = nil,
            name: Swift.String,
            opens: Swift.Bool = false,
            section: Servo.HelpSection? = nil,
            subcommands: [Servo.CommandDoc] = [],
            summary: Swift.String,
            topic: Servo.HelpTopic? = nil,
            usage: Swift.String = ""
        ) {
            self.activity = activity
            self.aliases = aliases
            self.cancellable = cancellable
            self.details = details
            self.echoed = echoed
            self.inputs = inputs
            self.kind = kind
            self.name = name
            self.opens = opens
            self.section = section
            self.subcommands = subcommands
            self.summary = summary
            self.topic = topic
            self.usage = usage
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case activity
            case aliases
            case cancellable
            case details
            case echoed
            case inputs
            case kind
            case name
            case opens
            case section
            case subcommands
            case summary
            case topic
            case usage
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            activity = try box.decodeIfPresent(Servo.CommandActivity.self, forKey: .activity)
            aliases = try box.decodeIfPresent([Swift.String].self, forKey: .aliases) ?? []
            cancellable = try box.decode(Swift.Bool.self, forKey: .cancellable)
            details = try box.decodeIfPresent(Swift.String.self, forKey: .details) ?? ""
            echoed = try box.decode(Swift.Bool.self, forKey: .echoed)
            inputs = try box.decodeIfPresent([Swift.String].self, forKey: .inputs) ?? []
            kind = try box.decodeIfPresent(Swift.String.self, forKey: .kind)
            name = try box.decode(Swift.String.self, forKey: .name)
            opens = try box.decodeIfPresent(Swift.Bool.self, forKey: .opens) ?? false
            section = try box.decodeIfPresent(Servo.HelpSection.self, forKey: .section)
            subcommands = try box.decodeIfPresent([Servo.CommandDoc].self, forKey: .subcommands) ?? []
            summary = try box.decode(Swift.String.self, forKey: .summary)
            topic = try box.decodeIfPresent(Servo.HelpTopic.self, forKey: .topic)
            usage = try box.decodeIfPresent(Swift.String.self, forKey: .usage) ?? ""
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(activity, forKey: .activity)
            if aliases != [] { try box.encode(aliases, forKey: .aliases) }
            try box.encode(cancellable, forKey: .cancellable)
            if details != "" { try box.encode(details, forKey: .details) }
            try box.encode(echoed, forKey: .echoed)
            if inputs != [] { try box.encode(inputs, forKey: .inputs) }
            try box.encodeIfPresent(kind, forKey: .kind)
            try box.encode(name, forKey: .name)
            if opens != false { try box.encode(opens, forKey: .opens) }
            try box.encodeIfPresent(section, forKey: .section)
            if subcommands != [] { try box.encode(subcommands, forKey: .subcommands) }
            try box.encode(summary, forKey: .summary)
            try box.encodeIfPresent(topic, forKey: .topic)
            if usage != "" { try box.encode(usage, forKey: .usage) }
        }
    }

    /// How much one session, with everything below it, may spend.
    public struct SpendLimits: Codable, Hashable, Sendable {
        /// Millionths of a US dollar.
        public var costMicros: Swift.UInt64?
        /// Model requests.
        public var requests: Swift.UInt64?
        /// Input and output tokens together.
        public var tokens: Swift.UInt64?

        public init(
            costMicros: Swift.UInt64? = nil,
            requests: Swift.UInt64? = nil,
            tokens: Swift.UInt64? = nil
        ) {
            self.costMicros = costMicros
            self.requests = requests
            self.tokens = tokens
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case costMicros = "cost_micros"
            case requests
            case tokens
        }
    }

    /// What requests cost, by what it went on.
    ///
    /// Every amount is in trillionths of a US dollar (`COST_UNITS_PER_USD`), which add up
    /// exactly.
    ///
    /// `COST_UNITS_PER_USD`: crate::COST_UNITS_PER_USD
    public struct SpendingCost: Codable, Hashable, Sendable {
        /// The input that the provider read from its cache.
        public var cacheReads: Swift.UInt64
        /// The input that the provider wrote into its cache.
        public var cacheWrites: Swift.UInt64
        /// What a provider that names its own charge took, without saying what it went on.
        public var charged: Swift.UInt64
        /// The input that no cache had part in.
        public var input: Swift.UInt64
        public var output: Swift.UInt64
        /// What the cached input would have cost at the plain input price, less what it did.
        /// Below zero where writing to the cache cost more than reading it saved.
        public var saved: Swift.Int

        public init(
            cacheReads: Swift.UInt64,
            cacheWrites: Swift.UInt64,
            charged: Swift.UInt64 = 0,
            input: Swift.UInt64,
            output: Swift.UInt64,
            saved: Swift.Int
        ) {
            self.cacheReads = cacheReads
            self.cacheWrites = cacheWrites
            self.charged = charged
            self.input = input
            self.output = output
            self.saved = saved
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case cacheReads = "cache_reads"
            case cacheWrites = "cache_writes"
            case charged
            case input
            case output
            case saved
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            cacheReads = try box.decode(Swift.UInt64.self, forKey: .cacheReads)
            cacheWrites = try box.decode(Swift.UInt64.self, forKey: .cacheWrites)
            charged = try box.decodeIfPresent(Swift.UInt64.self, forKey: .charged) ?? 0
            input = try box.decode(Swift.UInt64.self, forKey: .input)
            output = try box.decode(Swift.UInt64.self, forKey: .output)
            saved = try box.decode(Swift.Int.self, forKey: .saved)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(cacheReads, forKey: .cacheReads)
            try box.encode(cacheWrites, forKey: .cacheWrites)
            if charged != 0 { try box.encode(charged, forKey: .charged) }
            try box.encode(input, forKey: .input)
            try box.encode(output, forKey: .output)
            try box.encode(saved, forKey: .saved)
        }
    }

    /// What one session used of one model, for one message and one purpose.
    public struct SpendingEntry: Codable, Hashable, Sendable {
        /// Absent when the model has no known price. A price of zero is a known one.
        public var cost: Servo.SpendingCost?
        /// What of all this is an estimate.
        public var estimated: Servo.Estimated?
        /// The message of the person that the work was for, in the session the report is
        /// about. For an agent it is the one that the agent was working for. Absent for a
        /// request made before the first one.
        public var message: Servo.MsgId?
        /// As `provider/model`.
        public var model: Swift.String
        /// What a request beside the conversation was for, such as `review` or `compaction`.
        /// Absent for the conversation itself.
        public var purpose: Swift.String?
        /// How many were sent. The retries of one are not counted.
        public var requests: Swift.UInt64
        /// The session that asked.
        public var session: Servo.SessionId
        /// What they used together.
        public var usage: Servo.Usage

        public init(
            cost: Servo.SpendingCost? = nil,
            estimated: Servo.Estimated? = nil,
            message: Servo.MsgId? = nil,
            model: Swift.String,
            purpose: Swift.String? = nil,
            requests: Swift.UInt64,
            session: Servo.SessionId,
            usage: Servo.Usage
        ) {
            self.cost = cost
            self.estimated = estimated
            self.message = message
            self.model = model
            self.purpose = purpose
            self.requests = requests
            self.session = session
            self.usage = usage
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case cost
            case estimated
            case message
            case model
            case purpose
            case requests
            case session
            case usage
        }
    }

    /// One limit, and how much of it is used.
    public struct SpendingLimit: Codable, Hashable, Sendable {
        public var kind: Servo.SpendingLimitKind
        public var limit: Swift.UInt64
        /// The session it is on.
        public var session: Servo.SessionId
        /// In the unit of `kind`, as `limit` is. Absent when it is not known, as the cost is
        /// with a model that has no known price.
        public var used: Swift.UInt64?

        public init(
            kind: Servo.SpendingLimitKind,
            limit: Swift.UInt64,
            session: Servo.SessionId,
            used: Swift.UInt64? = nil
        ) {
            self.kind = kind
            self.limit = limit
            self.session = session
            self.used = used
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case kind
            case limit
            case session
            case used
        }
    }

    /// What a limit counts.
    public enum SpendingLimitKind: RawRepresentable, Codable, Hashable, Sendable {
        case requests
        /// Trillionths of a US dollar.
        case cost
        /// Input and output tokens together.
        case tokens
        /// The turns of the session alone. Every other kind counts what is below it too.
        case turns
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "requests": self = .requests
            case "cost": self = .cost
            case "tokens": self = .tokens
            case "turns": self = .turns
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .requests: "requests"
            case .cost: "cost"
            case .tokens: "tokens"
            case .turns: "turns"
            case .newer(let word): word
            }
        }
    }

    /// A message of the person's that the session worked for.
    public struct SpendingMessage: Codable, Hashable, Sendable {
        public var id: Servo.MsgId
        /// What they typed, or the beginning of it when it is long.
        public var text: Swift.String

        public init(
            id: Servo.MsgId,
            text: Swift.String
        ) {
            self.id = id
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case id
            case text
        }
    }

    /// What a session and everything below it spent so far.
    public struct SpendingReport: Codable, Hashable, Sendable {
        public var entries: [Servo.SpendingEntry]
        public var limits: [Servo.SpendingLimit]
        /// The messages that the entries name, in the order they were sent.
        public var messages: [Servo.SpendingMessage]
        /// The session the report is about, then each one below it after the one that started
        /// it.
        public var sessions: [Servo.SpendingSession]
        /// The models without a known price, as `provider/model`.
        public var unpricedModels: [Swift.String]
        /// The sessions whose logs could not be read, so what they used is not in here.
        public var unreadable: [Servo.SessionId]

        public init(
            entries: [Servo.SpendingEntry],
            limits: [Servo.SpendingLimit],
            messages: [Servo.SpendingMessage],
            sessions: [Servo.SpendingSession],
            unpricedModels: [Swift.String] = [],
            unreadable: [Servo.SessionId] = []
        ) {
            self.entries = entries
            self.limits = limits
            self.messages = messages
            self.sessions = sessions
            self.unpricedModels = unpricedModels
            self.unreadable = unreadable
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case entries
            case limits
            case messages
            case sessions
            case unpricedModels = "unpriced_models"
            case unreadable
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            entries = try box.decode([Servo.SpendingEntry].self, forKey: .entries)
            limits = try box.decode([Servo.SpendingLimit].self, forKey: .limits)
            messages = try box.decode([Servo.SpendingMessage].self, forKey: .messages)
            sessions = try box.decode([Servo.SpendingSession].self, forKey: .sessions)
            unpricedModels = try box.decodeIfPresent([Swift.String].self, forKey: .unpricedModels) ?? []
            unreadable = try box.decodeIfPresent([Servo.SessionId].self, forKey: .unreadable) ?? []
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(entries, forKey: .entries)
            try box.encode(limits, forKey: .limits)
            try box.encode(messages, forKey: .messages)
            try box.encode(sessions, forKey: .sessions)
            if unpricedModels != [] { try box.encode(unpricedModels, forKey: .unpricedModels) }
            if unreadable != [] { try box.encode(unreadable, forKey: .unreadable) }
        }
    }

    /// A session that the report counts.
    public struct SpendingSession: Codable, Hashable, Sendable {
        /// The session that started it. Absent for the one the report is about.
        public var above: Servo.SessionId?
        public var id: Servo.SessionId
        /// What listings call it. Empty for one that a plugin started without a name, and for
        /// the one the report is about.
        public var label: Swift.String
        /// What it was first told to do. Empty for the one the report is about.
        public var task: Swift.String

        public init(
            above: Servo.SessionId? = nil,
            id: Servo.SessionId,
            label: Swift.String = "",
            task: Swift.String = ""
        ) {
            self.above = above
            self.id = id
            self.label = label
            self.task = task
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case above
            case id
            case label
            case task
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            above = try box.decodeIfPresent(Servo.SessionId.self, forKey: .above)
            id = try box.decode(Servo.SessionId.self, forKey: .id)
            label = try box.decodeIfPresent(Swift.String.self, forKey: .label) ?? ""
            task = try box.decodeIfPresent(Swift.String.self, forKey: .task) ?? ""
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(above, forKey: .above)
            try box.encode(id, forKey: .id)
            if label != "" { try box.encode(label, forKey: .label) }
            if task != "" { try box.encode(task, forKey: .task) }
        }
    }

    /// The sums of a `SpendingReport`, which stay small in a long session. Amounts are in
    /// trillionths of a US dollar.
    public struct SpendingTotals: Codable, Hashable, Sendable {
        /// What the session and everything below it cost. Absent before the first request, with
        /// a model that has no known price, and when a log could not be read.
        public var cost: Swift.UInt64?
        /// The cost limit of the session itself.
        public var costLimit: Swift.UInt64?
        /// What each message of the person's cost, with everything the agents did for it. One
        /// whose cost is not known is left out, as all are when a log could not be read.
        public var messages: [Swift.String: Swift.UInt64]

        public init(
            cost: Swift.UInt64? = nil,
            costLimit: Swift.UInt64? = nil,
            messages: [Swift.String: Swift.UInt64] = [:]
        ) {
            self.cost = cost
            self.costLimit = costLimit
            self.messages = messages
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case cost
            case costLimit = "cost_limit"
            case messages
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            cost = try box.decodeIfPresent(Swift.UInt64.self, forKey: .cost)
            costLimit = try box.decodeIfPresent(Swift.UInt64.self, forKey: .costLimit)
            messages = try box.decodeIfPresent([Swift.String: Swift.UInt64].self, forKey: .messages) ?? [:]
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(cost, forKey: .cost)
            try box.encodeIfPresent(costLimit, forKey: .costLimit)
            if messages != [:] { try box.encode(messages, forKey: .messages) }
        }
    }

    /// What the session and everything below it spent.
    public struct Spent: Codable, Hashable, Sendable {
        /// Absent when no plugin keeps count.
        public var report: Servo.SpendingReport?

        public init(
            report: Servo.SpendingReport? = nil
        ) {
            self.report = report
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case report
        }
    }

    /// The sums of what the session and everything below it spent.
    public struct SpentTotals: Codable, Hashable, Sendable {
        /// Absent when no plugin keeps count.
        public var totals: Servo.SpendingTotals?

        public init(
            totals: Servo.SpendingTotals? = nil
        ) {
            self.totals = totals
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case totals
        }
    }

    /// A file the host holds for this client.
    public struct StagedFile: Codable, Hashable, Sendable {
        public var attachmentId: Servo.AttachmentId
        /// How large it is.
        public var bytes: Swift.UInt64
        /// Its media type, read from its first bytes.
        public var kind: Swift.String
        /// The name as the session keeps it.
        public var name: Swift.String
        /// The hash of its bytes, in lower-case hex.
        public var sha256: Swift.String

        public init(
            attachmentId: Servo.AttachmentId,
            bytes: Swift.UInt64 = 0,
            kind: Swift.String = "",
            name: Swift.String,
            sha256: Swift.String = ""
        ) {
            self.attachmentId = attachmentId
            self.bytes = bytes
            self.kind = kind
            self.name = name
            self.sha256 = sha256
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case attachmentId = "attachment_id"
            case bytes
            case kind
            case name
            case sha256
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            attachmentId = try box.decode(Servo.AttachmentId.self, forKey: .attachmentId)
            bytes = try box.decodeIfPresent(Swift.UInt64.self, forKey: .bytes) ?? 0
            kind = try box.decodeIfPresent(Swift.String.self, forKey: .kind) ?? ""
            name = try box.decode(Swift.String.self, forKey: .name)
            sha256 = try box.decodeIfPresent(Swift.String.self, forKey: .sha256) ?? ""
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(attachmentId, forKey: .attachmentId)
            if bytes != 0 { try box.encode(bytes, forKey: .bytes) }
            if kind != "" { try box.encode(kind, forKey: .kind) }
            try box.encode(name, forKey: .name)
            if sha256 != "" { try box.encode(sha256, forKey: .sha256) }
        }
    }

    /// How a session stands: whether its work is over, and whether anything is left in it.
    ///
    /// The default claims nothing, so a session that cannot say is never taken for one that
    /// is done.
    public struct Standing: Codable, Hashable, Sendable {
        /// Finished, and also no job and no command of the owner's at work.
        ///
        /// The session does not see the slash commands that a surface or its host runs, so
        /// whoever acts on this has to know about those.
        public var empty: Swift.Bool
        /// No turn runs, no message is queued, no agent works, no wake is armed, and
        /// every agent's result has been read. A question that waits belongs to a turn or an
        /// agent, so a session with one is not finished. A job on its own does not count.
        public var finished: Swift.Bool
        /// The session has recorded something the owner did: a message, a command, an agent
        /// they started, a name, a reload, or a choice of model or permissions.
        public var used: Swift.Bool

        public init(
            empty: Swift.Bool = false,
            finished: Swift.Bool = false,
            used: Swift.Bool = false
        ) {
            self.empty = empty
            self.finished = finished
            self.used = used
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case empty
            case finished
            case used
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            empty = try box.decodeIfPresent(Swift.Bool.self, forKey: .empty) ?? false
            finished = try box.decodeIfPresent(Swift.Bool.self, forKey: .finished) ?? false
            used = try box.decodeIfPresent(Swift.Bool.self, forKey: .used) ?? false
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if empty != false { try box.encode(empty, forKey: .empty) }
            if finished != false { try box.encode(finished, forKey: .finished) }
            if used != false { try box.encode(used, forKey: .used) }
        }
    }

    /// A session that is to be made.
    public struct StartSession: Codable, Hashable, Sendable {
        /// Whether it is a chat, which belongs to no project and takes no `cwd` and no worktree.
        public var chat: Swift.Bool
        /// The folder it works in. A chat has one of its own.
        public var cwd: Swift.String?
        public var effort: Servo.ReasoningEffort?
        public var mode: Servo.PermissionMode?
        public var model: Swift.String?
        public var worktree: Servo.WorktreeChoice

        public init(
            chat: Swift.Bool = false,
            cwd: Swift.String? = nil,
            effort: Servo.ReasoningEffort? = nil,
            mode: Servo.PermissionMode? = nil,
            model: Swift.String? = nil,
            worktree: Servo.WorktreeChoice = Servo.WorktreeChoice.auto
        ) {
            self.chat = chat
            self.cwd = cwd
            self.effort = effort
            self.mode = mode
            self.model = model
            self.worktree = worktree
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case chat
            case cwd
            case effort
            case mode
            case model
            case worktree
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            chat = try box.decodeIfPresent(Swift.Bool.self, forKey: .chat) ?? false
            cwd = try box.decodeIfPresent(Swift.String.self, forKey: .cwd)
            effort = try box.decodeIfPresent(Servo.ReasoningEffort.self, forKey: .effort)
            mode = try box.decodeIfPresent(Servo.PermissionMode.self, forKey: .mode)
            model = try box.decodeIfPresent(Swift.String.self, forKey: .model)
            worktree = try box.decodeIfPresent(Servo.WorktreeChoice.self, forKey: .worktree) ?? Servo.WorktreeChoice.auto
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if chat != false { try box.encode(chat, forKey: .chat) }
            try box.encodeIfPresent(cwd, forKey: .cwd)
            try box.encodeIfPresent(effort, forKey: .effort)
            try box.encodeIfPresent(mode, forKey: .mode)
            try box.encodeIfPresent(model, forKey: .model)
            if worktree != Servo.WorktreeChoice.auto { try box.encode(worktree, forKey: .worktree) }
        }
    }

    /// Listen, because a person asked for it with a click or a key.
    public struct StartVoice: Codable, Hashable, Sendable {

        public init() {}
    }

    /// What a surface shows around the conversation.
    ///
    /// The first one holds every group but `agents`, which follows as soon as they were
    /// read. After that a group is sent whole when anything in it changed, and a group that
    /// is absent has not changed.
    public struct State: Codable, Hashable, Sendable {
        public var activity: Servo.ActivityState?
        public var agents: Servo.AgentsState?
        /// The slash commands `RunSlash` can run.
        public var commands: [Servo.SlashState]?
        public var display: Servo.Presentation?
        public var `guard`: Servo.GuardState?
        /// The ids of the background jobs that are running.
        public var jobs: [Swift.String]?
        public var model: Servo.ModelState?
        /// What decides the session's commands. Absent for a host that cannot say.
        public var permissions: Servo.PermissionReport?
        public var prompt: Servo.PromptState?
        public var session: Servo.SessionState?
        /// How many clients are a person's screen, this one included if it is.
        public var surfaces: Swift.Int?

        public init(
            activity: Servo.ActivityState? = nil,
            agents: Servo.AgentsState? = nil,
            commands: [Servo.SlashState]? = nil,
            display: Servo.Presentation? = nil,
            `guard`: Servo.GuardState? = nil,
            jobs: [Swift.String]? = nil,
            model: Servo.ModelState? = nil,
            permissions: Servo.PermissionReport? = nil,
            prompt: Servo.PromptState? = nil,
            session: Servo.SessionState? = nil,
            surfaces: Swift.Int? = nil
        ) {
            self.activity = activity
            self.agents = agents
            self.commands = commands
            self.display = display
            self.guard = `guard`
            self.jobs = jobs
            self.model = model
            self.permissions = permissions
            self.prompt = prompt
            self.session = session
            self.surfaces = surfaces
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case activity
            case agents
            case commands
            case display
            case `guard`
            case jobs
            case model
            case permissions
            case prompt
            case session
            case surfaces
        }
    }

    /// Something that is still there once a session is deleted.
    public struct Stays: Codable, Hashable, Sendable {
        /// Where it is, when it is a folder.
        public var place: Swift.String?
        /// What it is and why it stays, such as "Its worktree, with uncommitted work".
        public var what: Swift.String

        public init(
            place: Swift.String? = nil,
            what: Swift.String
        ) {
            self.place = place
            self.what = what
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case place
            case what
        }
    }

    /// Send a message into the turn that is running, or as a turn of its own when none
    /// can read it.
    public struct SteerInput: Codable, Hashable, Sendable {
        /// As for `SendInput::attachments`.
        public var attachments: [Servo.AttachmentId]
        /// As for `SendInput::excerpts`.
        public var excerpts: [Servo.Excerpt]
        /// As for `SendInput::expand`.
        public var expand: [Servo.Range_of_uint]
        /// As for `SendInput::from`.
        public var from: Swift.String?
        /// As for `SendInput::send_id`.
        public var sendId: Servo.QueueId?
        public var text: Swift.String
        /// As for `SendInput::typed`.
        public var typed: Swift.String?

        public init(
            attachments: [Servo.AttachmentId] = [],
            excerpts: [Servo.Excerpt] = [],
            expand: [Servo.Range_of_uint] = [],
            from: Swift.String? = nil,
            sendId: Servo.QueueId? = nil,
            text: Swift.String,
            typed: Swift.String? = nil
        ) {
            self.attachments = attachments
            self.excerpts = excerpts
            self.expand = expand
            self.from = from
            self.sendId = sendId
            self.text = text
            self.typed = typed
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case attachments
            case excerpts
            case expand
            case from
            case sendId = "send_id"
            case text
            case typed
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            attachments = try box.decodeIfPresent([Servo.AttachmentId].self, forKey: .attachments) ?? []
            excerpts = try box.decodeIfPresent([Servo.Excerpt].self, forKey: .excerpts) ?? []
            expand = try box.decodeIfPresent([Servo.Range_of_uint].self, forKey: .expand) ?? []
            from = try box.decodeIfPresent(Swift.String.self, forKey: .from)
            sendId = try box.decodeIfPresent(Servo.QueueId.self, forKey: .sendId)
            text = try box.decode(Swift.String.self, forKey: .text)
            typed = try box.decodeIfPresent(Swift.String.self, forKey: .typed)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if attachments != [] { try box.encode(attachments, forKey: .attachments) }
            if excerpts != [] { try box.encode(excerpts, forKey: .excerpts) }
            if expand != [] { try box.encode(expand, forKey: .expand) }
            try box.encodeIfPresent(from, forKey: .from)
            try box.encodeIfPresent(sendId, forKey: .sendId)
            try box.encode(text, forKey: .text)
            try box.encodeIfPresent(typed, forKey: .typed)
        }
    }

    /// Where a steered message went, and the turn that reads it.
    public struct Steered: Codable, Hashable, Sendable {
        public var delivery: Servo.DeliveryKind
        public var turnId: Servo.TurnId

        public init(
            delivery: Servo.DeliveryKind,
            turnId: Servo.TurnId
        ) {
            self.delivery = delivery
            self.turnId = turnId
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case delivery
            case turnId = "turn_id"
        }
    }

    /// What a stop was for, which is what a host decides by: `servo run` maps it to an
    /// exit code. An open string like `ErrorKind`, so a new kind does not break a
    /// stored log or a host that has not heard of it.
    public struct StopKind: RawRepresentable, Codable, Hashable, Sendable {
        public var rawValue: Swift.String

        public init(rawValue: Swift.String) {
            self.rawValue = rawValue
        }
    }

    /// End a session that runs, whether or not this app has it open.
    public struct StopSession: Codable, Hashable, Sendable {
        public var id: Servo.SessionId

        public init(
            id: Servo.SessionId
        ) {
            self.id = id
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case id
        }
    }

    /// Stop listening. The last words still settle before `VoiceEnded`.
    public struct StopVoice: Codable, Hashable, Sendable {

        public init() {}
    }

    public struct StoppedBy: Codable, Hashable, Sendable {
        /// How a person can go on, in the plugin's own words.
        public var hint: Swift.String?
        /// What the stop was for, when whoever made it said.
        public var kind: Servo.StopKind?
        public var plugin: Swift.String
        public var reason: Swift.String

        public init(
            hint: Swift.String? = nil,
            kind: Servo.StopKind? = nil,
            plugin: Swift.String,
            reason: Swift.String
        ) {
            self.hint = hint
            self.kind = kind
            self.plugin = plugin
            self.reason = reason
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case hint
            case kind
            case plugin
            case reason
        }
    }

    /// One row of a `StorageReport`.
    public struct StoragePart: Codable, Hashable, Sendable {
        /// The space it takes, or `None` when that could not be read.
        public var bytes: Swift.UInt64?
        /// What it is called.
        public var name: Swift.String
        /// What there is to say about it, such as how many sessions have some. Often empty.
        public var note: Swift.String

        public init(
            bytes: Swift.UInt64? = nil,
            name: Swift.String,
            note: Swift.String
        ) {
            self.bytes = bytes
            self.name = name
            self.note = note
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case bytes
            case name
            case note
        }
    }

    /// What stored sessions take on disk.
    public struct StorageReport: Codable, Hashable, Sendable {
        /// The largest sessions, the largest first.
        public var largest: [Servo.StoredSize]
        /// The most they may take, when there is a limit.
        public var limit: Swift.UInt64?
        /// The memory that the running parts of the host use now, which is not on the disk.
        public var memory: [Servo.StoragePart]
        /// What the next cleanup removes, or why it removes nothing, in a sentence.
        public var next: Swift.String
        /// What the host keeps that the limit does not count.
        public var outside: [Servo.StoragePart]
        /// What the total is made of, in the order to show it.
        public var parts: [Servo.StoragePart]
        /// The bytes all stored sessions take.
        public var total: Swift.UInt64

        public init(
            largest: [Servo.StoredSize] = [],
            limit: Swift.UInt64? = nil,
            memory: [Servo.StoragePart] = [],
            next: Swift.String,
            outside: [Servo.StoragePart] = [],
            parts: [Servo.StoragePart] = [],
            total: Swift.UInt64
        ) {
            self.largest = largest
            self.limit = limit
            self.memory = memory
            self.next = next
            self.outside = outside
            self.parts = parts
            self.total = total
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case largest
            case limit
            case memory
            case next
            case outside
            case parts
            case total
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            largest = try box.decodeIfPresent([Servo.StoredSize].self, forKey: .largest) ?? []
            limit = try box.decodeIfPresent(Swift.UInt64.self, forKey: .limit)
            memory = try box.decodeIfPresent([Servo.StoragePart].self, forKey: .memory) ?? []
            next = try box.decode(Swift.String.self, forKey: .next)
            outside = try box.decodeIfPresent([Servo.StoragePart].self, forKey: .outside) ?? []
            parts = try box.decodeIfPresent([Servo.StoragePart].self, forKey: .parts) ?? []
            total = try box.decode(Swift.UInt64.self, forKey: .total)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if largest != [] { try box.encode(largest, forKey: .largest) }
            try box.encodeIfPresent(limit, forKey: .limit)
            if memory != [] { try box.encode(memory, forKey: .memory) }
            try box.encode(next, forKey: .next)
            if outside != [] { try box.encode(outside, forKey: .outside) }
            if parts != [] { try box.encode(parts, forKey: .parts) }
            try box.encode(total, forKey: .total)
        }
    }

    /// Why something of a session stays.
    public struct StoredProblem: Codable, Hashable, Sendable {
        public var id: Servo.SessionId
        /// What went wrong, or the work that it holds.
        public var why: Swift.String

        public init(
            id: Servo.SessionId,
            why: Swift.String
        ) {
            self.id = id
            self.why = why
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case id
            case why
        }
    }

    /// A request read back from the log.
    public struct StoredRequest: Codable, Hashable, Sendable {
        /// The body, absent when it could not be verified.
        public var body: Swift.String?
        /// What to do about that.
        public var hint: Swift.String?
        /// Why it could not be verified.
        public var reason: Swift.String?
        /// The `seq` of its `model.request` event.
        public var seq: Swift.UInt64
        /// Whether `body` is, byte for byte, what was sent.
        public var verified: Swift.Bool

        public init(
            body: Swift.String? = nil,
            hint: Swift.String? = nil,
            reason: Swift.String? = nil,
            seq: Swift.UInt64,
            verified: Swift.Bool
        ) {
            self.body = body
            self.hint = hint
            self.reason = reason
            self.seq = seq
            self.verified = verified
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case body
            case hint
            case reason
            case seq
            case verified
        }
    }

    /// Which stored session a command asks for.
    public struct StoredSession: Codable, Hashable, Sendable {
        /// Its id, or a prefix long enough to name it alone, resolved where the
        /// surface runs.
        public var id: Swift.String

        public init(
            id: Swift.String
        ) {
            self.id = id
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case id
        }
    }

    /// What one session takes, with its agents.
    public struct StoredSize: Codable, Hashable, Sendable {
        /// All it takes.
        public var bytes: Swift.UInt64
        /// The session.
        public var id: Servo.SessionId
        /// Whether the person keeps it.
        public var kept: Swift.Bool
        /// When it was last used, as RFC 3339.
        public var lastUsed: Swift.String
        /// The part of that which trimming it would remove, were it neither open nor kept.
        public var removable: Swift.UInt64
        /// What it is called, when it has a title.
        public var title: Swift.String?

        public init(
            bytes: Swift.UInt64,
            id: Servo.SessionId,
            kept: Swift.Bool,
            lastUsed: Swift.String,
            removable: Swift.UInt64,
            title: Swift.String? = nil
        ) {
            self.bytes = bytes
            self.id = id
            self.kept = kept
            self.lastUsed = lastUsed
            self.removable = removable
            self.title = title
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case bytes
            case id
            case kept
            case lastUsed = "last_used"
            case removable
            case title
        }
    }

    /// One item from a `SessionHandle`'s event stream.
    public enum StreamItem: Codable, Hashable, Sendable {
        /// A committed or transient event, in the order the session wrote it.
        case event(Event)
        /// The reader fell behind and this many transient events were dropped.
        ///
        /// Only events that are not in the log can be dropped: a committed event a
        /// subscriber missed is replayed from the log rather than skipped, so a
        /// frontend that reconnects with `subscribe` and
        /// a `since` loses nothing it could have recorded.
        case lagged(Lagged)
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        /// A committed or transient event, in the order the session wrote it.
        public struct Event: Codable, Hashable, Sendable {
            /// The event itself. Boxed because an event is mostly payload: a stream
            /// carries hundreds of them and they are read one at a time.
            public var event: Servo.Event
            /// When the session handed this to the stream, in microseconds since the
            /// Unix epoch, or `None` for one read back out of the log.
            ///
            /// A surface measures arrival to render from this, so an event that
            /// waited in a queue is timed with the wait in it. An event replayed from
            /// the log never waited anywhere, and a surface that timed one as if it
            /// had would report a number about the replay rather than the session.
            /// The wall clock can step backwards, so a reader treats a wait that
            /// comes out negative as zero.
            public var queuedAtUnixUs: Swift.UInt64?

            public init(
                event: Servo.Event,
                queuedAtUnixUs: Swift.UInt64? = nil
            ) {
                self.event = event
                self.queuedAtUnixUs = queuedAtUnixUs
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case event
                case queuedAtUnixUs = "queued_at_unix_us"
            }
        }

        /// The reader fell behind and this many transient events were dropped.
        ///
        /// Only events that are not in the log can be dropped: a committed event a
        /// subscriber missed is replayed from the log rather than skipped, so a
        /// frontend that reconnects with `subscribe` and
        /// a `since` loses nothing it could have recorded.
        public struct Lagged: Codable, Hashable, Sendable {
            /// How many events never reached the reader.
            public var dropped: Swift.UInt64

            public init(
                dropped: Swift.UInt64
            ) {
                self.dropped = dropped
            }

            private enum CodingKeys: Swift.String, CodingKey {
                case dropped
            }
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case type
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            switch try box.decode(Swift.String.self, forKey: .type) {
            case "event": self = .event(try Event(from: decoder))
            case "lagged": self = .lagged(try Lagged(from: decoder))
            default: self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .event(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("event", forKey: .type)
                try it.encode(to: encoder)
            case .lagged(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("lagged", forKey: .type)
                try it.encode(to: encoder)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// The parameters of `METHOD_UI_SUBMIT`.
    public struct SubmitParams: Codable, Hashable, Sendable {
        /// The line that the conversation shows for it, in place of the command's own.
        public var line: Swift.String?
        public var sessionId: Servo.SessionId
        public var text: Swift.String

        public init(
            line: Swift.String? = nil,
            sessionId: Servo.SessionId,
            text: Swift.String
        ) {
            self.line = line
            self.sessionId = sessionId
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case line
            case sessionId = "session_id"
            case text
        }
    }

    /// What a line sent while a turn is running does: join that turn, or wait for the
    /// next one.
    ///
    /// The surface's one setting for it. `Steer` is the default because a person who
    /// types over a running turn is usually correcting it, and the words are worth
    /// more to the model before the turn is over than after.
    public enum SubmitWhileRunning: RawRepresentable, Codable, Hashable, Sendable {
        /// Deliver it to the running turn (`SessionHandle::steer`).
        case steer
        /// Hold it for the next turn (`SessionHandle::send`).
        case queue
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "steer": self = .steer
            case "queue": self = .queue
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .steer: "steer"
            case .queue: "queue"
            case .newer(let word): word
            }
        }
    }

    /// The variables that commands need to reach where the person is: their SSH agent and their
    /// screen. There are no others, and `{:?}` shows only which of them are set.
    public struct SurfaceEnv: Codable, Hashable, Sendable {
        public var dISPLAY: Swift.String?
        public var sSHAUTHSOCK: Swift.String?
        public var sSHCONNECTION: Swift.String?
        public var wAYLANDDISPLAY: Swift.String?
        public var xAUTHORITY: Swift.String?

        public init(
            dISPLAY: Swift.String? = nil,
            sSHAUTHSOCK: Swift.String? = nil,
            sSHCONNECTION: Swift.String? = nil,
            wAYLANDDISPLAY: Swift.String? = nil,
            xAUTHORITY: Swift.String? = nil
        ) {
            self.dISPLAY = dISPLAY
            self.sSHAUTHSOCK = sSHAUTHSOCK
            self.sSHCONNECTION = sSHCONNECTION
            self.wAYLANDDISPLAY = wAYLANDDISPLAY
            self.xAUTHORITY = xAUTHORITY
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case dISPLAY = "DISPLAY"
            case sSHAUTHSOCK = "SSH_AUTH_SOCK"
            case sSHCONNECTION = "SSH_CONNECTION"
            case wAYLANDDISPLAY = "WAYLAND_DISPLAY"
            case xAUTHORITY = "XAUTHORITY"
        }
    }

    /// The session a slash command asks the surface to show next.
    ///
    /// It names the session rather than carrying one, so a command asks the same way
    /// whether the sessions are opened in its own process or by another.
    public enum SwitchTo: Codable, Hashable, Sendable {
        /// A session that is already stored.
        case stored(Servo.StoredSession)
        /// A session that does not exist yet.
        case new(Servo.NewSession)
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        private enum CodingKeys: Swift.String, CodingKey {
            case type
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            switch try box.decode(Swift.String.self, forKey: .type) {
            case "stored": self = .stored(try Servo.StoredSession(from: decoder))
            case "new": self = .new(try Servo.NewSession(from: decoder))
            default: self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .stored(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("stored", forKey: .type)
                try it.encode(to: encoder)
            case .new(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("new", forKey: .type)
                try it.encode(to: encoder)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// The session `FrontendServices::switch_to` opened.
    public struct Switched: Codable, Hashable, Sendable {
        /// Where it works, when the session says.
        public var cwd: Swift.String?
        public var id: Servo.SessionId

        public init(
            cwd: Swift.String? = nil,
            id: Servo.SessionId
        ) {
            self.cwd = cwd
            self.id = id
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case cwd
            case id
        }
    }

    /// The role an endpoint gives the instructions at the head of a request.
    public enum SystemRole: RawRepresentable, Codable, Hashable, Sendable {
        /// The role every OpenAI-compatible endpoint accepts.
        case system
        /// The role newer OpenAI models want in its place.
        case developer
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "system": self = .system
            case "developer": self = .developer
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .system: "system"
            case .developer: "developer"
            case .newer(let word): word
            }
        }
    }

    /// Bring what is new in a fork into the files of the checkout it was forked from.
    public struct TakeFork: Codable, Hashable, Sendable {
        public var id: Servo.SessionId
        /// What the person was shown it as. When it is something else now, nothing is taken.
        public var seen: Swift.String

        public init(
            id: Servo.SessionId,
            seen: Swift.String
        ) {
            self.id = id
            self.seen = seen
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case id
            case seen
        }
    }

    /// Take back a message nobody has read yet.
    public struct TakeQueued: Codable, Hashable, Sendable {
        public var queueId: Servo.QueueId

        public init(
            queueId: Servo.QueueId
        ) {
            self.queueId = queueId
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case queueId = "queue_id"
        }
    }

    /// A message that was taken back, as it was typed.
    public struct Taken: Codable, Hashable, Sendable {
        /// Its files, held for this client so that sending it again uploads nothing.
        public var attachments: [Servo.StagedFile]
        /// The lines of files that went with it.
        public var excerpts: [Servo.Excerpt]
        /// Where in `text` its names are, as they were sent.
        public var expand: [Servo.Range_of_uint]
        public var text: Swift.String

        public init(
            attachments: [Servo.StagedFile] = [],
            excerpts: [Servo.Excerpt] = [],
            expand: [Servo.Range_of_uint] = [],
            text: Swift.String
        ) {
            self.attachments = attachments
            self.excerpts = excerpts
            self.expand = expand
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case attachments
            case excerpts
            case expand
            case text
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            attachments = try box.decodeIfPresent([Servo.StagedFile].self, forKey: .attachments) ?? []
            excerpts = try box.decodeIfPresent([Servo.Excerpt].self, forKey: .excerpts) ?? []
            expand = try box.decodeIfPresent([Servo.Range_of_uint].self, forKey: .expand) ?? []
            text = try box.decode(Swift.String.self, forKey: .text)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if attachments != [] { try box.encode(attachments, forKey: .attachments) }
            if excerpts != [] { try box.encode(excerpts, forKey: .excerpts) }
            if expand != [] { try box.encode(expand, forKey: .expand) }
            try box.encode(text, forKey: .text)
        }
    }

    /// Ask a configured provider for its models, for free.
    public struct TestProvider: Codable, Hashable, Sendable {
        public var name: Swift.String

        public init(
            name: Swift.String
        ) {
            self.name = name
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case name
        }
    }

    /// Answer text, as one block of an assistant message.
    public struct TextBlock: Codable, Hashable, Sendable {
        /// Provider metadata for this text, returned untouched.
        public var opaque: Servo.ProviderOpaque?
        public var text: Swift.String

        public init(
            opaque: Servo.ProviderOpaque? = nil,
            text: Swift.String
        ) {
            self.opaque = opaque
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case opaque
            case text
        }
    }

    /// How much of a thought the terminal surface shows while the model has it.
    public enum ThinkingVerbosity: RawRepresentable, Codable, Hashable, Sendable {
        /// The start of its newest line, on one row.
        case line
        /// All of it as it arrives, in a block of limited height.
        case block
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "line": self = .line
            case "block": self = .block
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .line: "line"
            case .block: "block"
            case .newer(let word): word
            }
        }
    }

    public struct ThoughtBlock: Codable, Hashable, Sendable {
        public var markdown: Swift.String
        public var tokens: Swift.UInt64?
        /// How long the model thought. Of several thoughts in one reply, the first has the time
        /// of all.
        public var tookMs: Swift.UInt64?

        public init(
            markdown: Swift.String,
            tokens: Swift.UInt64? = nil,
            tookMs: Swift.UInt64? = nil
        ) {
            self.markdown = markdown
            self.tokens = tokens
            self.tookMs = tookMs
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case markdown
            case tokens
            case tookMs = "took_ms"
        }
    }

    /// A tool call the assistant made, with its arguments unparsed on purpose: a
    /// parse failure is reported back to the model instead of failing the turn.
    public struct ToolCall: Codable, Hashable, Sendable {
        public var argumentsRaw: Swift.String
        public var callId: Servo.CallId
        public var name: Swift.String
        /// Provider metadata attached to this call, returned untouched.
        public var opaque: Servo.ProviderOpaque?

        public init(
            argumentsRaw: Swift.String,
            callId: Servo.CallId,
            name: Swift.String,
            opaque: Servo.ProviderOpaque? = nil
        ) {
            self.argumentsRaw = argumentsRaw
            self.callId = callId
            self.name = name
            self.opaque = opaque
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case argumentsRaw = "arguments_raw"
            case callId = "call_id"
            case name
            case opaque
        }
    }

    /// One fragment of a streamed tool call. Providers send the name and arguments
    /// as deltas, so every field but the index is optional.
    public struct ToolCallDelta: Codable, Hashable, Sendable {
        public var arguments: Swift.String?
        public var id: Servo.CallId?
        public var index: Swift.Int
        public var name: Swift.String?

        public init(
            arguments: Swift.String? = nil,
            id: Servo.CallId? = nil,
            index: Swift.Int,
            name: Swift.String? = nil
        ) {
            self.arguments = arguments
            self.id = id
            self.index = index
            self.name = name
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case arguments
            case id
            case index
            case name
        }
    }

    /// A tool offered to the model, in the shape the Chat Completions wire uses.
    public struct ToolDefinition: Codable, Hashable, Sendable {
        public var function: Servo.FunctionDefinition
        public var type: Servo.ToolKind

        public init(
            function: Servo.FunctionDefinition,
            type: Servo.ToolKind
        ) {
            self.function = function
            self.type = type
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case function
            case type
        }
    }

    public enum ToolKind: RawRepresentable, Codable, Hashable, Sendable {
        case function
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "function": self = .function
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .function: "function"
            case .newer(let word): word
            }
        }
    }

    /// How much of a session's working the terminal surface shows.
    ///
    /// `Full` draws every block on its own. `Condensed` folds contiguous pure
    /// thinking and running commands into one summary row, leaving the newest
    /// action on screen until the next one arrives.
    public enum TranscriptVerbosity: RawRepresentable, Codable, Hashable, Sendable {
        /// Every block is drawn on its own, as it always has been.
        case full
        /// Contiguous thinking and command work folds into a summary row.
        case condensed
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "full": self = .full
            case "condensed": self = .condensed
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .full: "full"
            case .condensed: "condensed"
            case .newer(let word): word
            }
        }
    }

    /// What trimming removed, or would.
    public struct TrimReport: Codable, Hashable, Sendable {
        /// The sessions that are deleted whole, with their conversations. That happens only when
        /// the person has set `session.storage.over_limit` to `delete` and trimming is not enough.
        public var deleted: [Servo.TrimmedSession]
        /// Sessions something could not be removed from, and why.
        public var failed: [Servo.StoredProblem]
        /// The sessions something went from.
        public var freed: [Servo.TrimmedSession]
        /// Sessions that would be deleted, and stay because they hold work, with what it is.
        public var holding: [Servo.StoredProblem]
        /// The space all stored sessions take after it.
        public var total: Swift.UInt64

        public init(
            deleted: [Servo.TrimmedSession] = [],
            failed: [Servo.StoredProblem] = [],
            freed: [Servo.TrimmedSession] = [],
            holding: [Servo.StoredProblem] = [],
            total: Swift.UInt64
        ) {
            self.deleted = deleted
            self.failed = failed
            self.freed = freed
            self.holding = holding
            self.total = total
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case deleted
            case failed
            case freed
            case holding
            case total
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            deleted = try box.decodeIfPresent([Servo.TrimmedSession].self, forKey: .deleted) ?? []
            failed = try box.decodeIfPresent([Servo.StoredProblem].self, forKey: .failed) ?? []
            freed = try box.decodeIfPresent([Servo.TrimmedSession].self, forKey: .freed) ?? []
            holding = try box.decodeIfPresent([Servo.StoredProblem].self, forKey: .holding) ?? []
            total = try box.decode(Swift.UInt64.self, forKey: .total)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if deleted != [] { try box.encode(deleted, forKey: .deleted) }
            if failed != [] { try box.encode(failed, forKey: .failed) }
            if freed != [] { try box.encode(freed, forKey: .freed) }
            if holding != [] { try box.encode(holding, forKey: .holding) }
            try box.encode(total, forKey: .total)
        }
    }

    /// What to trim. The default is what the host does by itself.
    public struct TrimRequest: Codable, Hashable, Sendable {
        /// The sessions that a preview named as `TrimReport::deleted` and that the person has
        /// agreed to delete. No other is deleted whole.
        public var delete: [Servo.SessionId]
        /// What to remove, by name, in place of what the person's settings list.
        public var kinds: [Swift.String]
        /// Trim the sessions unused for this many days, whatever the settings say about
        /// age and size.
        public var olderThanDays: Swift.UInt64?
        /// Remove nothing, and answer what would go.
        public var preview: Swift.Bool
        /// Trim this session and its agents, and no other, however recent it is.
        public var session: Servo.SessionId?

        public init(
            delete: [Servo.SessionId] = [],
            kinds: [Swift.String] = [],
            olderThanDays: Swift.UInt64? = nil,
            preview: Swift.Bool = false,
            session: Servo.SessionId? = nil
        ) {
            self.delete = delete
            self.kinds = kinds
            self.olderThanDays = olderThanDays
            self.preview = preview
            self.session = session
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case delete
            case kinds
            case olderThanDays = "older_than_days"
            case preview
            case session
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            delete = try box.decodeIfPresent([Servo.SessionId].self, forKey: .delete) ?? []
            kinds = try box.decodeIfPresent([Swift.String].self, forKey: .kinds) ?? []
            olderThanDays = try box.decodeIfPresent(Swift.UInt64.self, forKey: .olderThanDays)
            preview = try box.decodeIfPresent(Swift.Bool.self, forKey: .preview) ?? false
            session = try box.decodeIfPresent(Servo.SessionId.self, forKey: .session)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if delete != [] { try box.encode(delete, forKey: .delete) }
            if kinds != [] { try box.encode(kinds, forKey: .kinds) }
            try box.encodeIfPresent(olderThanDays, forKey: .olderThanDays)
            if preview != false { try box.encode(preview, forKey: .preview) }
            try box.encodeIfPresent(session, forKey: .session)
        }
    }

    /// The files of one kind that went.
    public struct TrimmedKind: Codable, Hashable, Sendable {
        public var bytes: Swift.UInt64
        /// Such as `outputs`, or what a session that is deleted whole is called.
        public var kind: Swift.String

        public init(
            bytes: Swift.UInt64,
            kind: Swift.String
        ) {
            self.bytes = bytes
            self.kind = kind
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case bytes
            case kind
        }
    }

    /// What went from one session and its agents.
    public struct TrimmedSession: Codable, Hashable, Sendable {
        /// The session.
        public var id: Servo.SessionId
        /// The space that was freed, by kind.
        public var kinds: [Servo.TrimmedKind]
        /// What it is called, when it has a title.
        public var title: Swift.String?

        public init(
            id: Servo.SessionId,
            kinds: [Servo.TrimmedKind],
            title: Swift.String? = nil
        ) {
            self.id = id
            self.kinds = kinds
            self.title = title
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case id
            case kinds
            case title
        }
    }

    /// Whether the owner trusts a project as they were shown it.
    public struct TrustAnswer: Codable, Hashable, Sendable {
        public var accept: Swift.Bool
        /// The `TrustNeed::digest` that was asked about. With another one it is asked again.
        public var digest: Swift.String

        public init(
            accept: Swift.Bool,
            digest: Swift.String
        ) {
            self.accept = accept
            self.digest = digest
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case accept
            case digest
        }
    }

    /// Settle whether the project of a folder is trusted, before any session is opened there.
    public struct TrustFolder: Codable, Hashable, Sendable {
        /// What the owner said to the `FolderTrust::needs` of the call before.
        public var answer: Servo.TrustAnswer?
        public var path: Swift.String

        public init(
            answer: Servo.TrustAnswer? = nil,
            path: Swift.String
        ) {
            self.answer = answer
            self.path = path
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case answer
            case path
        }
    }

    /// The project that the owner is asked to trust.
    public struct TrustNeed: Codable, Hashable, Sendable {
        /// What names all of it as it is now.
        public var digest: Swift.String
        /// The files that trust covers, from the root.
        public var files: [Swift.String]
        /// The keys of its config that need trust.
        public var keys: [Swift.String]
        /// Whether the session is opened without the project's config when the owner declines, as
        /// their config says. Otherwise it is not opened.
        public var opensWithout: Swift.Bool
        public var root: Swift.String
        /// Why one that seems trusted is not, such as a worktree with other files.
        public var why: Swift.String?

        public init(
            digest: Swift.String,
            files: [Swift.String],
            keys: [Swift.String],
            opensWithout: Swift.Bool,
            root: Swift.String,
            why: Swift.String? = nil
        ) {
            self.digest = digest
            self.files = files
            self.keys = keys
            self.opensWithout = opensWithout
            self.root = root
            self.why = why
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case digest
            case files
            case keys
            case opensWithout = "opens_without"
            case root
            case why
        }
    }

    /// How a turn ended. What it said is in its events.
    public struct TurnEnd: Codable, Hashable, Sendable {
        public var reason: Servo.TurnReason
        public var stoppedBy: Servo.StoppedBy?
        public var turnId: Servo.TurnId

        public init(
            reason: Servo.TurnReason,
            stoppedBy: Servo.StoppedBy? = nil,
            turnId: Servo.TurnId
        ) {
            self.reason = reason
            self.stoppedBy = stoppedBy
            self.turnId = turnId
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case reason
            case stoppedBy = "stopped_by"
            case turnId = "turn_id"
        }
    }

    /// How a turn ended.
    public struct TurnEndBlock: Codable, Hashable, Sendable {
        /// The tokens of all its requests together.
        public var inputTokens: Swift.UInt64
        /// The messages that it read. What they cost is in the session's spending.
        public var messages: [Servo.MsgId]
        public var outputTokens: Swift.UInt64
        public var reason: Servo.TurnReason
        /// The plugin that ended it.
        public var stoppedBy: Servo.StoppedBy?
        public var tookMs: Swift.UInt64?

        public init(
            inputTokens: Swift.UInt64 = 0,
            messages: [Servo.MsgId] = [],
            outputTokens: Swift.UInt64 = 0,
            reason: Servo.TurnReason,
            stoppedBy: Servo.StoppedBy? = nil,
            tookMs: Swift.UInt64? = nil
        ) {
            self.inputTokens = inputTokens
            self.messages = messages
            self.outputTokens = outputTokens
            self.reason = reason
            self.stoppedBy = stoppedBy
            self.tookMs = tookMs
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case inputTokens = "input_tokens"
            case messages
            case outputTokens = "output_tokens"
            case reason
            case stoppedBy = "stopped_by"
            case tookMs = "took_ms"
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            inputTokens = try box.decodeIfPresent(Swift.UInt64.self, forKey: .inputTokens) ?? 0
            messages = try box.decodeIfPresent([Servo.MsgId].self, forKey: .messages) ?? []
            outputTokens = try box.decodeIfPresent(Swift.UInt64.self, forKey: .outputTokens) ?? 0
            reason = try box.decode(Servo.TurnReason.self, forKey: .reason)
            stoppedBy = try box.decodeIfPresent(Servo.StoppedBy.self, forKey: .stoppedBy)
            tookMs = try box.decodeIfPresent(Swift.UInt64.self, forKey: .tookMs)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if inputTokens != 0 { try box.encode(inputTokens, forKey: .inputTokens) }
            if messages != [] { try box.encode(messages, forKey: .messages) }
            if outputTokens != 0 { try box.encode(outputTokens, forKey: .outputTokens) }
            try box.encode(reason, forKey: .reason)
            try box.encodeIfPresent(stoppedBy, forKey: .stoppedBy)
            try box.encodeIfPresent(tookMs, forKey: .tookMs)
        }
    }

    /// Identifies a turn: one user message plus every model round it causes.
    public struct TurnId: RawRepresentable, Codable, Hashable, Sendable {
        public var rawValue: Swift.String

        public init(rawValue: Swift.String) {
            self.rawValue = rawValue
        }
    }

    /// Why a turn ended.
    public enum TurnReason: RawRepresentable, Codable, Hashable, Sendable {
        case completed
        case interrupted
        case error
        /// A plugin returned `Stop` from a hook.
        case stopped
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "completed": self = .completed
            case "interrupted": self = .interrupted
            case "error": self = .error
            case "stopped": self = .stopped
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .completed: "completed"
            case .interrupted: "interrupted"
            case .error: "error"
            case .stopped: "stopped"
            case .newer(let word): word
            }
        }
    }

    /// One message that waited when the session was last open, and that nobody has sent
    /// since.
    ///
    /// It stays until a person sends it, takes it back, or drops it: a session that is opened
    /// again starts nothing by itself.
    public struct UnsentInput: Codable, Hashable, Sendable {
        /// The names of the files attached to it.
        public var attachments: [Swift.String]
        /// Which lines of files go with it.
        public var excerpts: [Servo.NamedFile]
        /// Where in `text` are the names that are read when it is sent, in bytes.
        public var expand: [Servo.Range_of_uint]
        /// The same files in the same order, with what each one is.
        public var files: [Servo.QueuedFile]
        public var id: Servo.QueueId
        /// What it says, redacted, as for `QueuedInput::text`.
        public var text: Swift.String

        public init(
            attachments: [Swift.String] = [],
            excerpts: [Servo.NamedFile] = [],
            expand: [Servo.Range_of_uint] = [],
            files: [Servo.QueuedFile] = [],
            id: Servo.QueueId,
            text: Swift.String
        ) {
            self.attachments = attachments
            self.excerpts = excerpts
            self.expand = expand
            self.files = files
            self.id = id
            self.text = text
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case attachments
            case excerpts
            case expand
            case files
            case id
            case text
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            attachments = try box.decodeIfPresent([Swift.String].self, forKey: .attachments) ?? []
            excerpts = try box.decodeIfPresent([Servo.NamedFile].self, forKey: .excerpts) ?? []
            expand = try box.decodeIfPresent([Servo.Range_of_uint].self, forKey: .expand) ?? []
            files = try box.decodeIfPresent([Servo.QueuedFile].self, forKey: .files) ?? []
            id = try box.decode(Servo.QueueId.self, forKey: .id)
            text = try box.decode(Swift.String.self, forKey: .text)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if attachments != [] { try box.encode(attachments, forKey: .attachments) }
            if excerpts != [] { try box.encode(excerpts, forKey: .excerpts) }
            if expand != [] { try box.encode(expand, forKey: .expand) }
            if files != [] { try box.encode(files, forKey: .files) }
            try box.encode(id, forKey: .id)
            try box.encode(text, forKey: .text)
        }
    }

    /// Take one key out of the config, as `SetSetting` sets it.
    public struct UnsetSetting: Codable, Hashable, Sendable {
        public var cwd: Swift.String?
        public var key: Swift.String
        public var scope: Servo.ConfigScope

        public init(
            cwd: Swift.String? = nil,
            key: Swift.String,
            scope: Servo.ConfigScope = Servo.ConfigScope.user
        ) {
            self.cwd = cwd
            self.key = key
            self.scope = scope
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case cwd
            case key
            case scope
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            cwd = try box.decodeIfPresent(Swift.String.self, forKey: .cwd)
            key = try box.decode(Swift.String.self, forKey: .key)
            scope = try box.decodeIfPresent(Servo.ConfigScope.self, forKey: .scope) ?? Servo.ConfigScope.user
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(cwd, forKey: .cwd)
            try box.encode(key, forKey: .key)
            if scope != Servo.ConfigScope.user { try box.encode(scope, forKey: .scope) }
        }
    }

    /// Put back what was last taken from a fork.
    public struct UntakeFork: Codable, Hashable, Sendable {
        public var id: Servo.SessionId

        public init(
            id: Servo.SessionId
        ) {
            self.id = id
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case id
        }
    }

    /// Why a session cannot use a model.
    public enum Unusable: RawRepresentable, Codable, Hashable, Sendable {
        /// It cannot call tools, and Servo does everything through one.
        case noTools
        /// The conversation is longer than its window.
        case windowTooSmall
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "no_tools": self = .noTools
            case "window_too_small": self = .windowTooSmall
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .noTools: "no_tools"
            case .windowTooSmall: "window_too_small"
            case .newer(let word): word
            }
        }
    }

    /// Token counts reported by the provider.
    ///
    /// `input_tokens` is the whole prompt, whether or not any of it came from or went
    /// into the provider's prompt cache: `cached_tokens` and `cache_write_tokens` say
    /// how much of it did, and are part of it rather than added to it.
    public struct Usage: Codable, Hashable, Sendable {
        /// Input tokens the provider wrote into its prompt cache, when it says.
        public var cacheWriteTokens: Swift.UInt64?
        /// Input tokens the provider read from its prompt cache, when it says.
        public var cachedTokens: Swift.UInt64?
        /// What the provider says it charged for the reply, in billionths of a US
        /// dollar, when it says. It is the cost, whatever the token counts come to.
        public var chargedNanoUsd: Swift.UInt64?
        public var inputTokens: Swift.UInt64
        /// All output tokens the provider reports, including any of them spent
        /// reasoning or writing tool arguments.
        public var outputTokens: Swift.UInt64
        /// Output tokens spent reasoning, when the provider reports the split.
        public var reasoningTokens: Swift.UInt64?

        public init(
            cacheWriteTokens: Swift.UInt64? = nil,
            cachedTokens: Swift.UInt64? = nil,
            chargedNanoUsd: Swift.UInt64? = nil,
            inputTokens: Swift.UInt64,
            outputTokens: Swift.UInt64,
            reasoningTokens: Swift.UInt64? = nil
        ) {
            self.cacheWriteTokens = cacheWriteTokens
            self.cachedTokens = cachedTokens
            self.chargedNanoUsd = chargedNanoUsd
            self.inputTokens = inputTokens
            self.outputTokens = outputTokens
            self.reasoningTokens = reasoningTokens
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case cacheWriteTokens = "cache_write_tokens"
            case cachedTokens = "cached_tokens"
            case chargedNanoUsd = "charged_nano_usd"
            case inputTokens = "input_tokens"
            case outputTokens = "output_tokens"
            case reasoningTokens = "reasoning_tokens"
        }
    }

    /// What sessions used, their agents included.
    public struct UsageReport: Codable, Hashable, Sendable {
        /// How many deleted sessions are counted beside them, from what was kept of each.
        public var deleted: Swift.Int
        /// By day, the earliest first, and then by model.
        public var rows: [Servo.UsageRow]
        /// How many sessions were read.
        public var sessions: Swift.Int
        /// How many sessions were left out because their folder is gone, so that nobody can tell
        /// which project they are of.
        public var unplaced: Swift.Int
        /// The sessions whose log could not be read, which count for nothing.
        public var unread: [Servo.Skipped]

        public init(
            deleted: Swift.Int,
            rows: [Servo.UsageRow] = [],
            sessions: Swift.Int,
            unplaced: Swift.Int,
            unread: [Servo.Skipped] = []
        ) {
            self.deleted = deleted
            self.rows = rows
            self.sessions = sessions
            self.unplaced = unplaced
            self.unread = unread
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case deleted
            case rows
            case sessions
            case unplaced
            case unread
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            deleted = try box.decode(Swift.Int.self, forKey: .deleted)
            rows = try box.decodeIfPresent([Servo.UsageRow].self, forKey: .rows) ?? []
            sessions = try box.decode(Swift.Int.self, forKey: .sessions)
            unplaced = try box.decode(Swift.Int.self, forKey: .unplaced)
            unread = try box.decodeIfPresent([Servo.Skipped].self, forKey: .unread) ?? []
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(deleted, forKey: .deleted)
            if rows != [] { try box.encode(rows, forKey: .rows) }
            try box.encode(sessions, forKey: .sessions)
            try box.encode(unplaced, forKey: .unplaced)
            if unread != [] { try box.encode(unread, forKey: .unread) }
        }
    }

    /// What was used of one model on one day.
    public struct UsageRow: Codable, Hashable, Sendable {
        /// What that cost, in trillionths of a US dollar
        /// (`COST_UNITS_PER_USD`). Absent when the model has no
        /// known price.
        public var cost: Swift.UInt64?
        /// A day of UTC, as `YYYY-MM-DD`.
        public var day: Swift.String
        /// What of all this is an estimate.
        public var estimated: Servo.Estimated
        /// As `provider/model`.
        public var model: Swift.String
        /// How many requests were sent. A permission review is none, though what it used counts.
        public var requests: Swift.UInt64
        /// The turns that asked it for something that day.
        public var turns: Swift.UInt64
        public var usage: Servo.Usage

        public init(
            cost: Swift.UInt64? = nil,
            day: Swift.String,
            estimated: Servo.Estimated,
            model: Swift.String,
            requests: Swift.UInt64,
            turns: Swift.UInt64,
            usage: Servo.Usage
        ) {
            self.cost = cost
            self.day = day
            self.estimated = estimated
            self.model = model
            self.requests = requests
            self.turns = turns
            self.usage = usage
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case cost
            case day
            case estimated
            case model
            case requests
            case turns
            case usage
        }
    }

    /// The message of a `BlockKind::User`.
    public struct UserBlock: Codable, Hashable, Sendable {
        /// The agents that it names.
        public var agents: [Swift.String]
        public var attachments: [Servo.AttachedFile]
        /// The files that the message names, in the order it names them.
        public var files: [Servo.NamedFile]
        /// What they wrote, without what the session added to it.
        public var message: Swift.String
        /// Absent for the slash command that started a workflow, which the model does not read.
        public var msgId: Servo.MsgId?
        /// What it was called while it waited.
        public var queueId: Servo.QueueId?
        /// The skills that it loaded, by name.
        public var skills: [Swift.String]
        /// Whether a turn that was running already read it.
        public var steered: Swift.Bool

        public init(
            agents: [Swift.String] = [],
            attachments: [Servo.AttachedFile] = [],
            files: [Servo.NamedFile] = [],
            message: Swift.String,
            msgId: Servo.MsgId? = nil,
            queueId: Servo.QueueId? = nil,
            skills: [Swift.String] = [],
            steered: Swift.Bool = false
        ) {
            self.agents = agents
            self.attachments = attachments
            self.files = files
            self.message = message
            self.msgId = msgId
            self.queueId = queueId
            self.skills = skills
            self.steered = steered
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case agents
            case attachments
            case files
            case message
            case msgId = "msg_id"
            case queueId = "queue_id"
            case skills
            case steered
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            agents = try box.decodeIfPresent([Swift.String].self, forKey: .agents) ?? []
            attachments = try box.decodeIfPresent([Servo.AttachedFile].self, forKey: .attachments) ?? []
            files = try box.decodeIfPresent([Servo.NamedFile].self, forKey: .files) ?? []
            message = try box.decode(Swift.String.self, forKey: .message)
            msgId = try box.decodeIfPresent(Servo.MsgId.self, forKey: .msgId)
            queueId = try box.decodeIfPresent(Servo.QueueId.self, forKey: .queueId)
            skills = try box.decodeIfPresent([Swift.String].self, forKey: .skills) ?? []
            steered = try box.decodeIfPresent(Swift.Bool.self, forKey: .steered) ?? false
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if agents != [] { try box.encode(agents, forKey: .agents) }
            if attachments != [] { try box.encode(attachments, forKey: .attachments) }
            if files != [] { try box.encode(files, forKey: .files) }
            try box.encode(message, forKey: .message)
            try box.encodeIfPresent(msgId, forKey: .msgId)
            try box.encodeIfPresent(queueId, forKey: .queueId)
            if skills != [] { try box.encode(skills, forKey: .skills) }
            if steered != false { try box.encode(steered, forKey: .steered) }
        }
    }

    /// The conversation at one moment.
    public struct ViewMoment: Codable, Hashable, Sendable {
        public var blocks: [Servo.Block]
        /// Whether there are blocks after these.
        public var newer: Swift.Bool
        /// Whether there are blocks before these.
        public var older: Swift.Bool
        /// The `seq` of the last event in the log.
        public var position: Swift.UInt64
        public var queue: [Servo.QueuedInput]
        /// Those that wait for a person to send them.
        public var unsent: [Servo.UnsentInput]
        /// What there was to say of how the session started, for a client that did not see it start.
        public var warnings: [Servo.Warning]
        /// Those that were taken back or dropped since the last time this was told, so that no
        /// turn will read them. A reader that fell behind may not be told of one.
        public var withdrawn: [Servo.QueueId]

        public init(
            blocks: [Servo.Block],
            newer: Swift.Bool = false,
            older: Swift.Bool = false,
            position: Swift.UInt64,
            queue: [Servo.QueuedInput] = [],
            unsent: [Servo.UnsentInput] = [],
            warnings: [Servo.Warning] = [],
            withdrawn: [Servo.QueueId] = []
        ) {
            self.blocks = blocks
            self.newer = newer
            self.older = older
            self.position = position
            self.queue = queue
            self.unsent = unsent
            self.warnings = warnings
            self.withdrawn = withdrawn
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case blocks
            case newer
            case older
            case position
            case queue
            case unsent
            case warnings
            case withdrawn
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            blocks = try box.decode([Servo.Block].self, forKey: .blocks)
            newer = try box.decodeIfPresent(Swift.Bool.self, forKey: .newer) ?? false
            older = try box.decodeIfPresent(Swift.Bool.self, forKey: .older) ?? false
            position = try box.decode(Swift.UInt64.self, forKey: .position)
            queue = try box.decodeIfPresent([Servo.QueuedInput].self, forKey: .queue) ?? []
            unsent = try box.decodeIfPresent([Servo.UnsentInput].self, forKey: .unsent) ?? []
            warnings = try box.decodeIfPresent([Servo.Warning].self, forKey: .warnings) ?? []
            withdrawn = try box.decodeIfPresent([Servo.QueueId].self, forKey: .withdrawn) ?? []
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(blocks, forKey: .blocks)
            if newer != false { try box.encode(newer, forKey: .newer) }
            if older != false { try box.encode(older, forKey: .older) }
            try box.encode(position, forKey: .position)
            if queue != [] { try box.encode(queue, forKey: .queue) }
            if unsent != [] { try box.encode(unsent, forKey: .unsent) }
            if warnings != [] { try box.encode(warnings, forKey: .warnings) }
            if withdrawn != [] { try box.encode(withdrawn, forKey: .withdrawn) }
        }
    }

    /// Give the conversation as [blocks](crate::view), and every change to it from there on. It is
    /// apart from `Open`, which gives the events that they are made from: a client asks for the
    /// one or the other. `ReadBlocks` reads the blocks that are not in the answer.
    public struct ViewOpen: Codable, Hashable, Sendable {
        /// About how many of the newest blocks, or `VIEW_LIMIT`.
        public var limit: Swift.Int?

        public init(
            limit: Swift.Int? = nil
        ) {
            self.limit = limit
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case limit
        }
    }

    /// The messages that wait. None of them is a block until a turn reads it.
    public struct ViewQueue: Codable, Hashable, Sendable {
        public var queue: [Servo.QueuedInput]
        /// Those that wait for a person to send them.
        public var unsent: [Servo.UnsentInput]
        /// Those that were taken back or dropped since the last time this was told, so that no
        /// turn will read them. A reader that fell behind may not be told of one.
        public var withdrawn: [Servo.QueueId]

        public init(
            queue: [Servo.QueuedInput] = [],
            unsent: [Servo.UnsentInput] = [],
            withdrawn: [Servo.QueueId] = []
        ) {
            self.queue = queue
            self.unsent = unsent
            self.withdrawn = withdrawn
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case queue
            case unsent
            case withdrawn
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            queue = try box.decodeIfPresent([Servo.QueuedInput].self, forKey: .queue) ?? []
            unsent = try box.decodeIfPresent([Servo.UnsentInput].self, forKey: .unsent) ?? []
            withdrawn = try box.decodeIfPresent([Servo.QueueId].self, forKey: .withdrawn) ?? []
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if queue != [] { try box.encode(queue, forKey: .queue) }
            if unsent != [] { try box.encode(unsent, forKey: .unsent) }
            if withdrawn != [] { try box.encode(withdrawn, forKey: .withdrawn) }
        }
    }

    /// A block is not part of the conversation after all, such as a reply that is asked for
    /// again.
    public struct ViewRemoved: Codable, Hashable, Sendable {
        public var id: Servo.BlockId

        public init(
            id: Servo.BlockId
        ) {
            self.id = id
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case id
        }
    }

    /// More of a block that is still being written: `add` goes at the end of `part`.
    public struct ViewText: Codable, Hashable, Sendable {
        public var add: Swift.String
        public var id: Servo.BlockId
        public var part: Servo.BlockPart

        public init(
            add: Swift.String,
            id: Servo.BlockId,
            part: Servo.BlockPart
        ) {
            self.add = add
            self.id = id
            self.part = part
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case add
            case id
            case part
        }
    }

    /// The recording is over, and nothing more is said about it. What settled stays.
    public struct VoiceEnded: Codable, Hashable, Sendable {
        /// Why it could not go on. Left out when it was stopped, or reached its time limit.
        public var problem: Servo.Warning?

        public init(
            problem: Servo.Warning? = nil
        ) {
            self.problem = problem
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case problem
        }
    }

    public struct VoiceFile: Codable, Hashable, Sendable {
        public var bytes: Swift.UInt64
        public var license: Swift.String
        public var name: Swift.String
        /// The page that describes it.
        public var page: Swift.String
        /// Where it is downloaded from.
        public var url: Swift.String

        public init(
            bytes: Swift.UInt64,
            license: Swift.String,
            name: Swift.String,
            page: Swift.String,
            url: Swift.String
        ) {
            self.bytes = bytes
            self.license = license
            self.name = name
            self.page = page
            self.url = url
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case bytes
            case license
            case name
            case page
            case url
        }
    }

    /// What voice input downloads, for the person to agree to.
    public struct VoiceFiles: Codable, Hashable, Sendable {
        public var files: [Servo.VoiceFile]

        public init(
            files: [Servo.VoiceFile]
        ) {
            self.files = files
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case files
        }
    }

    /// How loud it is, at most 20 times a second.
    public struct VoiceLevel: Codable, Hashable, Sendable {
        /// From 0, silence, to 100, in even steps for the ear.
        public var level: Swift.Int

        public init(
            level: Swift.Int
        ) {
            self.level = level
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case level
        }
    }

    /// How far a download is.
    public struct VoiceProgress: Codable, Hashable, Sendable {
        /// How many bytes are here.
        public var bytes: Swift.UInt64
        public var total: Swift.UInt64

        public init(
            bytes: Swift.UInt64,
            total: Swift.UInt64
        ) {
            self.bytes = bytes
            self.total = total
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case bytes
            case total
        }
    }

    /// Whether a recording could start.
    public enum VoiceState: Codable, Hashable, Sendable {
        /// The owner turned the `voice` plugin off.
        case off
        /// There is no speech program for this machine, or this Servo was built without voice input.
        case unsupported
        /// Something has to be downloaded first.
        case notInstalled(Servo.VoiceFiles)
        /// This app is downloading it.
        case installing(Servo.VoiceProgress)
        /// Another Servo on this machine listens, or did a moment ago.
        case inUse
        case ready
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        private enum CodingKeys: Swift.String, CodingKey {
            case state
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            switch try box.decode(Swift.String.self, forKey: .state) {
            case "off": self = .off
            case "unsupported": self = .unsupported
            case "not_installed": self = .notInstalled(try Servo.VoiceFiles(from: decoder))
            case "installing": self = .installing(try Servo.VoiceProgress(from: decoder))
            case "in_use": self = .inUse
            case "ready": self = .ready
            default: self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .off:
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("off", forKey: .state)
            case .unsupported:
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("unsupported", forKey: .state)
            case .notInstalled(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("not_installed", forKey: .state)
                try it.encode(to: encoder)
            case .installing(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("installing", forKey: .state)
                try it.encode(to: encoder)
            case .inUse:
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("in_use", forKey: .state)
            case .ready:
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode("ready", forKey: .state)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// What was said since the last of these.
    public struct VoiceText: Codable, Hashable, Sendable {
        /// The words that can still change. They take the place of those of the last message.
        public var pending: Swift.String
        /// Goes after everything that settled before it, with no space added.
        public var settled: Swift.String

        public init(
            pending: Swift.String,
            settled: Swift.String
        ) {
            self.pending = pending
            self.settled = settled
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case pending
            case settled
        }
    }

    /// Something the person should know, such as a muted microphone. The recording goes on, or
    /// ends by itself, as at the time limit.
    public struct VoiceWarned: Codable, Hashable, Sendable {
        public var warning: Servo.Warning

        public init(
            warning: Servo.Warning
        ) {
            self.warning = warning
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case warning
        }
    }

    /// What caused the harness to activate an agent turn by itself.
    ///
    /// A developer message carries the instruction the model receives; this names
    /// the event for the transcript, which says why the harness spoke without
    /// repeating the model-facing prompt.
    public struct WakeTrigger: Codable, Hashable, Sendable {

        public init() {}
    }

    /// The parameters of `METHOD_SESSION_WARN` and `METHOD_UI_WARN`.
    public struct WarnParams: Codable, Hashable, Sendable {
        /// A specific way to resolve the warning.
        public var hint: Swift.String
        public var message: Swift.String
        public var sessionId: Servo.SessionId

        public init(
            hint: Swift.String,
            message: Swift.String,
            sessionId: Servo.SessionId
        ) {
            self.hint = hint
            self.message = message
            self.sessionId = sessionId
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case hint
            case message
            case sessionId = "session_id"
        }
    }

    /// Something a person should look twice at, and a specific way to resolve it.
    ///
    /// Every warning carries both parts: what happened, and what to do about it.
    /// The message never stands alone, so a surface cannot show a warning without
    /// also showing its hint.
    public struct Warning: Codable, Hashable, Sendable {
        /// A specific way to resolve it.
        public var hint: Swift.String
        /// What happened, in one line.
        public var message: Swift.String

        public init(
            hint: Swift.String,
            message: Swift.String
        ) {
            self.hint = hint
            self.message = message
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case hint
            case message
        }
    }

    /// What to do about the warning that `Block::text` has.
    public struct WarningBlock: Codable, Hashable, Sendable {
        public var code: Swift.String?
        public var hint: Swift.String?

        public init(
            code: Swift.String? = nil,
            hint: Swift.String? = nil
        ) {
            self.code = code
            self.hint = hint
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case code
            case hint
        }
    }

    /// Be told when files of a project change. Each of these takes the place of the last.
    public struct WatchFiles: Codable, Hashable, Sendable {
        /// The folders and files, as `ListFiles::path`, at most 200. None ends the watch. A
        /// folder changes when something in it is made, removed, or renamed.
        public var paths: [Swift.String]
        /// As `ListFiles::root`.
        public var root: Swift.String

        public init(
            paths: [Swift.String],
            root: Swift.String
        ) {
            self.paths = paths
            self.root = root
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case paths
            case root
        }
    }

    /// Be told of the sessions that run, from now on: the answer is those that do, and
    /// `SessionsChanged` follows each change.
    public struct WatchSessions: Codable, Hashable, Sendable {

        public init() {}
    }

    /// The answer to `Hello`, whatever protocol the app speaks. When it is not this one,
    /// nothing else is answered.
    public struct Welcome: Codable, Hashable, Sendable {
        /// The folder of Servo's files on the machine it runs on.
        public var home: Swift.String
        public var `protocol`: Swift.Int
        /// The Servo version.
        public var version: Swift.String

        public init(
            home: Swift.String,
            `protocol`: Swift.Int,
            version: Swift.String
        ) {
            self.home = home
            self.protocol = `protocol`
            self.version = version
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case home
            case `protocol`
            case version
        }
    }

    /// Why a queued message was not sent.
    public enum Withdrawal: RawRepresentable, Codable, Hashable, Sendable {
        /// Somebody took it back, to edit it or to keep it.
        case taken
        /// Somebody dropped it.
        case dropped
        /// A hook refused it, or a skill it names could not be loaded.
        case refused
        /// Its turn was interrupted before the message was sent.
        case interrupted
        /// A word that is newer than this app.
        case newer(Swift.String)

        public init(rawValue: Swift.String) {
            switch rawValue {
            case "taken": self = .taken
            case "dropped": self = .dropped
            case "refused": self = .refused
            case "interrupted": self = .interrupted
            default: self = .newer(rawValue)
            }
        }

        public var rawValue: Swift.String {
            switch self {
            case .taken: "taken"
            case .dropped: "dropped"
            case .refused: "refused"
            case .interrupted: "interrupted"
            case .newer(let word): word
            }
        }
    }

    /// Where a run is, for a line that is always in view.
    public struct WorkflowAt: Codable, Hashable, Sendable {
        /// The step, as a person reads it: `Judge #2`. Where many run at once it is their group and
        /// how far that is: `Convert 3 of 12`.
        public var step: Swift.String
        /// Whether a step waits for a decision.
        public var waits: Swift.Bool

        public init(
            step: Swift.String,
            waits: Swift.Bool = false
        ) {
            self.step = step
            self.waits = waits
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case step
            case waits
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            step = try box.decode(Swift.String.self, forKey: .step)
            waits = try box.decodeIfPresent(Swift.Bool.self, forKey: .waits) ?? false
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encode(step, forKey: .step)
            if waits != false { try box.encode(waits, forKey: .waits) }
        }
    }

    /// A repository or a folder with what its owner calls it.
    public struct Workspace: Codable, Hashable, Sendable {
        /// The name of a color, as for `icon`.
        public var color: Swift.String?
        /// The name of an icon that an app has. One that it does not know is the default.
        public var icon: Swift.String?
        /// Whether the folder is gone.
        public var missing: Swift.Bool
        /// What its owner calls it, or the name of the folder.
        public var name: Swift.String
        /// The main checkout of the repository, or the folder where there is none.
        public var root: Swift.String
        /// Whether the owner has trusted it. What has changed there since is still asked about
        /// when a session is opened.
        public var trusted: Swift.Bool

        public init(
            color: Swift.String? = nil,
            icon: Swift.String? = nil,
            missing: Swift.Bool = false,
            name: Swift.String,
            root: Swift.String,
            trusted: Swift.Bool = false
        ) {
            self.color = color
            self.icon = icon
            self.missing = missing
            self.name = name
            self.root = root
            self.trusted = trusted
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case color
            case icon
            case missing
            case name
            case root
            case trusted
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            color = try box.decodeIfPresent(Swift.String.self, forKey: .color)
            icon = try box.decodeIfPresent(Swift.String.self, forKey: .icon)
            missing = try box.decodeIfPresent(Swift.Bool.self, forKey: .missing) ?? false
            name = try box.decode(Swift.String.self, forKey: .name)
            root = try box.decode(Swift.String.self, forKey: .root)
            trusted = try box.decodeIfPresent(Swift.Bool.self, forKey: .trusted) ?? false
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(color, forKey: .color)
            try box.encodeIfPresent(icon, forKey: .icon)
            if missing != false { try box.encode(missing, forKey: .missing) }
            try box.encode(name, forKey: .name)
            try box.encode(root, forKey: .root)
            if trusted != false { try box.encode(trusted, forKey: .trusted) }
        }
    }

    /// The projects, the one that was last worked in first.
    public struct Workspaces: Codable, Hashable, Sendable {
        public var warnings: [Servo.Warning]
        public var workspaces: [Servo.Workspace]

        public init(
            warnings: [Servo.Warning] = [],
            workspaces: [Servo.Workspace]
        ) {
            self.warnings = warnings
            self.workspaces = workspaces
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case warnings
            case workspaces
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            warnings = try box.decodeIfPresent([Servo.Warning].self, forKey: .warnings) ?? []
            workspaces = try box.decode([Servo.Workspace].self, forKey: .workspaces)
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            if warnings != [] { try box.encode(warnings, forKey: .warnings) }
            try box.encode(workspaces, forKey: .workspaces)
        }
    }

    /// Something about the projects changed, here or in another process: list them again.
    public struct WorkspacesChanged: Codable, Hashable, Sendable {

        public init() {}
    }

    /// Whether a new session works in a git worktree of its own.
    public enum WorktreeChoice: Codable, Hashable, Sendable {
        /// Follow the `worktree.auto` setting: a session in a main checkout may be
        /// moved into a new worktree before its first prompt, through
        /// `SessionControl::before_first_send`.
        case auto
        /// Work in the directory itself, whatever the setting says.
        case off
        /// Create a worktree branched from the directory's HEAD now and work there,
        /// under the given name or a random one.
        case new(Swift.String?)
        /// A form that is newer than this app, as it was sent.
        case newer(JSONValue)

        private enum CodingKeys: Swift.String, CodingKey {
            case new
        }

        public init(from decoder: any Decoder) throws {
            let whole = try decoder.singleValueContainer()
            if let word = try? whole.decode(Swift.String.self) {
                switch word {
                case "auto": self = .auto
                case "off": self = .off
                default: self = .newer(.string(word))
                }
                return
            }
            let box = try decoder.container(keyedBy: CodingKeys.self)
            if box.contains(.new) {
                self = .new(try box.decodeIfPresent(Swift.String.self, forKey: .new))
            } else {
                self = .newer(try JSONValue(from: decoder))
            }
        }

        public func encode(to encoder: any Encoder) throws {
            switch self {
            case .auto:
                var box = encoder.singleValueContainer()
                try box.encode("auto")
            case .off:
                var box = encoder.singleValueContainer()
                try box.encode("off")
            case .new(let it):
                var box = encoder.container(keyedBy: CodingKeys.self)
                try box.encode(it, forKey: .new)
            case .newer(let it):
                try it.encode(to: encoder)
            }
        }
    }

    /// Write the definition of this name in the owner's folder or a trusted project's. What the
    /// file says beyond these fields stays as it is.
    public struct WriteAgent: Codable, Hashable, Sendable {
        /// A folder of the project, for `ConfigScope::Project`.
        public var cwd: Swift.String?
        public var description: Swift.String
        public var effort: Servo.ReasoningEffort?
        /// Of the file that this changes. Left out for a new one.
        public var hash: Servo.Sha256Hex?
        public var instructions: Swift.String
        public var limits: Servo.SpendLimits?
        public var model: Swift.String?
        public var name: Swift.String
        public var readOnly: Swift.Bool
        public var scope: Servo.ConfigScope
        public var worktree: Swift.Bool

        public init(
            cwd: Swift.String? = nil,
            description: Swift.String,
            effort: Servo.ReasoningEffort? = nil,
            hash: Servo.Sha256Hex? = nil,
            instructions: Swift.String,
            limits: Servo.SpendLimits? = nil,
            model: Swift.String? = nil,
            name: Swift.String,
            readOnly: Swift.Bool = false,
            scope: Servo.ConfigScope = Servo.ConfigScope.user,
            worktree: Swift.Bool = false
        ) {
            self.cwd = cwd
            self.description = description
            self.effort = effort
            self.hash = hash
            self.instructions = instructions
            self.limits = limits
            self.model = model
            self.name = name
            self.readOnly = readOnly
            self.scope = scope
            self.worktree = worktree
        }

        private enum CodingKeys: Swift.String, CodingKey {
            case cwd
            case description
            case effort
            case hash
            case instructions
            case limits
            case model
            case name
            case readOnly = "read_only"
            case scope
            case worktree
        }

        public init(from decoder: any Decoder) throws {
            let box = try decoder.container(keyedBy: CodingKeys.self)
            cwd = try box.decodeIfPresent(Swift.String.self, forKey: .cwd)
            description = try box.decode(Swift.String.self, forKey: .description)
            effort = try box.decodeIfPresent(Servo.ReasoningEffort.self, forKey: .effort)
            hash = try box.decodeIfPresent(Servo.Sha256Hex.self, forKey: .hash)
            instructions = try box.decode(Swift.String.self, forKey: .instructions)
            limits = try box.decodeIfPresent(Servo.SpendLimits.self, forKey: .limits)
            model = try box.decodeIfPresent(Swift.String.self, forKey: .model)
            name = try box.decode(Swift.String.self, forKey: .name)
            readOnly = try box.decodeIfPresent(Swift.Bool.self, forKey: .readOnly) ?? false
            scope = try box.decodeIfPresent(Servo.ConfigScope.self, forKey: .scope) ?? Servo.ConfigScope.user
            worktree = try box.decodeIfPresent(Swift.Bool.self, forKey: .worktree) ?? false
        }

        public func encode(to encoder: any Encoder) throws {
            var box = encoder.container(keyedBy: CodingKeys.self)
            try box.encodeIfPresent(cwd, forKey: .cwd)
            try box.encode(description, forKey: .description)
            try box.encodeIfPresent(effort, forKey: .effort)
            try box.encodeIfPresent(hash, forKey: .hash)
            try box.encode(instructions, forKey: .instructions)
            try box.encodeIfPresent(limits, forKey: .limits)
            try box.encodeIfPresent(model, forKey: .model)
            try box.encode(name, forKey: .name)
            if readOnly != false { try box.encode(readOnly, forKey: .readOnly) }
            if scope != Servo.ConfigScope.user { try box.encode(scope, forKey: .scope) }
            if worktree != false { try box.encode(worktree, forKey: .worktree) }
        }
    }

    /// What a session tells an app, without waiting for an answer.
    public enum SessionNotification: Hashable, Sendable {
        case agentClosed(Servo.AgentClosed)
        case event(Servo.StreamItem)
        /// The same about one of the session's agents.
        case agentEvent(ForAgent<Servo.StreamItem>)
        case state(Servo.State)
        case uiAside(Servo.Aside)
        case uiFill(Servo.FillPrompt)
        case uiPageSay(Servo.SayOnPage)
        case uiPageShow(Servo.ChangePage)
        case uiPrint(Servo.Print)
        case uiProgress(Servo.Progress)
        case uiSubmit(Servo.SubmitParams)
        case uiWarn(Servo.WarnParams)
        case viewBlock(Servo.Block)
        case viewQueue(Servo.ViewQueue)
        case viewRemoved(Servo.ViewRemoved)
        case viewText(Servo.ViewText)
        /// A message that is newer than this app.
        case newer(method: Swift.String, JSONValue)

        init(method: Swift.String, from params: any Decoder) throws {
            switch method {
            case "agent.closed": self = .agentClosed(try Servo.AgentClosed(from: params))
            case "event" where try AboutAgent.isSo(params):
                self = .agentEvent(try ForAgent(from: params))
            case "event": self = .event(try Servo.StreamItem(from: params))
            case "state": self = .state(try Servo.State(from: params))
            case "ui.aside": self = .uiAside(try Servo.Aside(from: params))
            case "ui.fill": self = .uiFill(try Servo.FillPrompt(from: params))
            case "ui.page.say": self = .uiPageSay(try Servo.SayOnPage(from: params))
            case "ui.page.show": self = .uiPageShow(try Servo.ChangePage(from: params))
            case "ui.print": self = .uiPrint(try Servo.Print(from: params))
            case "ui.progress": self = .uiProgress(try Servo.Progress(from: params))
            case "ui.submit": self = .uiSubmit(try Servo.SubmitParams(from: params))
            case "ui.warn": self = .uiWarn(try Servo.WarnParams(from: params))
            case "view.block": self = .viewBlock(try Servo.Block(from: params))
            case "view.queue": self = .viewQueue(try Servo.ViewQueue(from: params))
            case "view.removed": self = .viewRemoved(try Servo.ViewRemoved(from: params))
            case "view.text": self = .viewText(try Servo.ViewText(from: params))
            default: self = .newer(method: method, try JSONValue(from: params))
            }
        }
    }

    /// What a session asks an app. It waits for the answer.
    public enum SessionQuestion: Hashable, Sendable {
        case uiAgent(Servo.ShowAgent)
        case uiAsk(Servo.AskParams)
        case uiForm(Servo.FillIn)
        case uiModel(Servo.PickModel)
        case uiPage(Servo.ShowPage)
        case uiPageAsk(Servo.AskOnPage)
        case uiPick(Servo.PickParams)
        case uiSwitch(Servo.SwitchTo)
        /// A message that is newer than this app.
        case newer(method: Swift.String, JSONValue)

        init(method: Swift.String, from params: any Decoder) throws {
            switch method {
            case "ui.agent": self = .uiAgent(try Servo.ShowAgent(from: params))
            case "ui.ask": self = .uiAsk(try Servo.AskParams(from: params))
            case "ui.form": self = .uiForm(try Servo.FillIn(from: params))
            case "ui.model": self = .uiModel(try Servo.PickModel(from: params))
            case "ui.page": self = .uiPage(try Servo.ShowPage(from: params))
            case "ui.page.ask": self = .uiPageAsk(try Servo.AskOnPage(from: params))
            case "ui.pick": self = .uiPick(try Servo.PickParams(from: params))
            case "ui.switch": self = .uiSwitch(try Servo.SwitchTo(from: params))
            default: self = .newer(method: method, try JSONValue(from: params))
            }
        }
    }

    /// What `servo rpc` tells an app.
    public enum Notification: Hashable, Sendable {
        case filesChanged(Servo.FilesChanged)
        case githubSignedIn(Servo.GitHubSignedIn)
        case piece(Servo.Piece)
        case sessionsChanged(Servo.SessionsChanged)
        case sessionsEnded(Servo.SessionEnded)
        case sessionsMoved(Servo.SessionMoved)
        case voiceEnded(Servo.VoiceEnded)
        case voiceLevel(Servo.VoiceLevel)
        case voiceProgress(Servo.VoiceProgress)
        case voiceText(Servo.VoiceText)
        case voiceWarning(Servo.VoiceWarned)
        case workspacesChanged(Servo.WorkspacesChanged)
        /// Something that a session says.
        case session(handle: Swift.String, SessionNotification)
        /// A message that is newer than this app.
        case newer(method: Swift.String, JSONValue)

        init(method: Swift.String, from params: any Decoder) throws {
            switch method {
            case "files.changed": self = .filesChanged(try Servo.FilesChanged(from: params))
            case "github.signed_in": self = .githubSignedIn(try Servo.GitHubSignedIn(from: params))
            case "piece": self = .piece(try Servo.Piece(from: params))
            case "sessions.changed": self = .sessionsChanged(try Servo.SessionsChanged(from: params))
            case "sessions.ended": self = .sessionsEnded(try Servo.SessionEnded(from: params))
            case "sessions.moved": self = .sessionsMoved(try Servo.SessionMoved(from: params))
            case "voice.ended": self = .voiceEnded(try Servo.VoiceEnded(from: params))
            case "voice.level": self = .voiceLevel(try Servo.VoiceLevel(from: params))
            case "voice.progress": self = .voiceProgress(try Servo.VoiceProgress(from: params))
            case "voice.text": self = .voiceText(try Servo.VoiceText(from: params))
            case "voice.warning": self = .voiceWarning(try Servo.VoiceWarned(from: params))
            case "workspaces.changed": self = .workspacesChanged(try Servo.WorkspacesChanged(from: params))
            case _ where method.hasPrefix(Servo.inSession):
                let said = try InSession<SessionNotification>(method: method, from: params)
                self = .session(handle: said.handle, said.message)
            default: self = .newer(method: method, try JSONValue(from: params))
            }
        }
    }
}

extension Servo.DeleteAgent: ServoCall {
    public static let method = "agents.delete"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.ListAgents: ServoCall {
    public static let method = "agents.list"
    public typealias Reply = Servo.DefinedAgents
}

extension Servo.ReadAgent: ServoCall {
    public static let method = "agents.read"
    public typealias Reply = Servo.AgentText
}

extension Servo.WriteAgent: ServoCall {
    public static let method = "agents.write"
    public typealias Reply = Servo.AgentWritten
}

extension Servo.ReadChangelog: ServoCall {
    public static let method = "changelog"
    public typealias Reply = Servo.Changelog
}

extension Servo.ReadAppSettings: ServoCall {
    public static let method = "config.app"
    public typealias Reply = Servo.AppSettings
}

extension Servo.ListSettings: ServoCall {
    public static let method = "config.list"
    public typealias Reply = Servo.Settings
}

extension Servo.SetSetting: ServoCall {
    public static let method = "config.set"
    public typealias Reply = Servo.ConfigChange
}

extension Servo.UnsetSetting: ServoCall {
    public static let method = "config.unset"
    public typealias Reply = Servo.ConfigChange
}

extension Servo.RunDoctor: ServoCall {
    public static let method = "doctor"
    public typealias Reply = Servo.DoctorReport
}

extension Servo.FindFiles: ServoCall {
    public static let method = "files.find"
    public typealias Reply = Servo.FoundFiles
}

extension Servo.ListFiles: ServoCall {
    public static let method = "files.list"
    public typealias Reply = Servo.FileList
}

extension Servo.ReadFile: ServoCall {
    public static let method = "files.read"
    public typealias Reply = Servo.FileContent
}

extension Servo.WatchFiles: ServoCall {
    public static let method = "files.watch"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.ListFolders: ServoCall {
    public static let method = "folders.list"
    public typealias Reply = Servo.FolderList
}

extension Servo.OpenFolder: ServoCall {
    public static let method = "folders.open"
    public typealias Reply = Servo.FolderRoot
}

extension Servo.TrustFolder: ServoCall {
    public static let method = "folders.trust"
    public typealias Reply = Servo.FolderTrust
}

extension Servo.CancelGitHubSignIn: ServoCall {
    public static let method = "github.cancel"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.SignInToGitHub: ServoCall {
    public static let method = "github.sign_in"
    public typealias Reply = Servo.GitHubCode
}

extension Servo.SignOutOfGitHub: ServoCall {
    public static let method = "github.sign_out"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.ReadGitHub: ServoCall {
    public static let method = "github.status"
    public typealias Reply = Servo.GitHubStanding
}

extension Servo.Hello: ServoCall {
    public static let method = "hello"
    public typealias Reply = Servo.Welcome
}

extension Servo.CloseRecords: ServoCall {
    public static let method = "inspect.close"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.FindRecords: ServoCall {
    public static let method = "inspect.find"
    public typealias Reply = Servo.FoundRows
}

extension Servo.OpenRecords: ServoCall {
    public static let method = "inspect.open"
    public typealias Reply = Servo.RecordsOpened
}

extension Servo.ReadRecords: ServoCall {
    public static let method = "inspect.read"
    public typealias Reply = Servo.DetailText
}

extension Servo.ListModels: ServoCall {
    public static let method = "models.list"
    public typealias Reply = Servo.ModelOffers
}

extension Servo.SetDefaultModel: ServoCall {
    public static let method = "models.set_default"
    public typealias Reply = Servo.DefaultModelSet
}

extension Servo.AddPrompt: ServoCall {
    public static let method = "prompts.add"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.ListPrompts: ServoCall {
    public static let method = "prompts.list"
    public typealias Reply = Servo.Prompts
}

extension Servo.AddProvider: ServoCall {
    public static let method = "providers.add"
    public typealias Reply = Servo.ProviderAdded
}

extension Servo.CheckProvider: ServoCall {
    public static let method = "providers.check"
    public typealias Reply = Servo.ProviderChecked
}

extension Servo.ListProviders: ServoCall {
    public static let method = "providers.list"
    public typealias Reply = Servo.ProviderList
}

extension Servo.ListChoices: ServoCall {
    public static let method = "providers.presets"
    public typealias Reply = Servo.ProviderChoices
}

extension Servo.RemoveProvider: ServoCall {
    public static let method = "providers.remove"
    public typealias Reply = Servo.ProviderRemoved
}

extension Servo.ListReviewers: ServoCall {
    public static let method = "providers.reviewers"
    public typealias Reply = Servo.ReviewerChoices
}

extension Servo.SetProviderKey: ServoCall {
    public static let method = "providers.set_key"
    public typealias Reply = Servo.ProviderChecked
}

extension Servo.TestProvider: ServoCall {
    public static let method = "providers.test"
    public typealias Reply = Servo.ProviderTested
}

extension Servo.ArchiveSession: ServoCall {
    public static let method = "sessions.archive"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.ReadCard: ServoCall {
    public static let method = "sessions.card"
    public typealias Reply = Servo.SessionCard
}

extension Servo.CloseSession: ServoCall {
    public static let method = "sessions.close"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.DeleteSession: ServoCall {
    public static let method = "sessions.delete"
    public typealias Reply = Servo.Deleted
}

extension Servo.ReadDeletion: ServoCall {
    public static let method = "sessions.deletion"
    public typealias Reply = Servo.Deletion
}

extension Servo.ExportSession: ServoCall {
    public static let method = "sessions.export"
    public typealias Reply = Servo.SessionExported
}

extension Servo.ForkSession: ServoCall {
    public static let method = "sessions.fork"
    public typealias Reply = Servo.ForkAnswer
}

extension Servo.ReadForkChanges: ServoCall {
    public static let method = "sessions.fork_changes"
    public typealias Reply = Servo.ForkChanges
}

extension Servo.ReadForkFile: ServoCall {
    public static let method = "sessions.fork_file"
    public typealias Reply = Servo.FileDiff
}

extension Servo.KeepSession: ServoCall {
    public static let method = "sessions.keep"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.ListSessions: ServoCall {
    public static let method = "sessions.list"
    public typealias Reply = Servo.SessionList
}

extension Servo.MakeProject: ServoCall {
    public static let method = "sessions.make_project"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.OpenSession: ServoCall {
    public static let method = "sessions.open"
    public typealias Reply = Servo.Opening
}

extension Servo.PinSession: ServoCall {
    public static let method = "sessions.pin"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.PresentSession: ServoCall {
    public static let method = "sessions.present"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.ReadSession: ServoCall {
    public static let method = "sessions.read"
    public typealias Reply = Servo.BlockPage
}

extension Servo.RenameSession: ServoCall {
    public static let method = "sessions.rename"
    public typealias Reply = Servo.SessionRenamed
}

extension Servo.SearchSessions: ServoCall {
    public static let method = "sessions.search"
    public typealias Reply = Servo.FoundSessions
}

extension Servo.SeeSession: ServoCall {
    public static let method = "sessions.seen"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.StopSession: ServoCall {
    public static let method = "sessions.stop"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.TakeFork: ServoCall {
    public static let method = "sessions.take"
    public typealias Reply = Servo.ForkTaken
}

extension Servo.UntakeFork: ServoCall {
    public static let method = "sessions.untake"
    public typealias Reply = Servo.ForkTaken
}

extension Servo.WatchSessions: ServoCall {
    public static let method = "sessions.watch"
    public typealias Reply = Servo.RunningSessions
}

extension Servo.ReadStorage: ServoCall {
    public static let method = "storage"
    public typealias Reply = Servo.StorageReport
}

extension Servo.TrimRequest: ServoCall {
    public static let method = "storage.trim"
    public typealias Reply = Servo.TrimReport
}

extension Servo.ReadUsage: ServoCall {
    public static let method = "usage"
    public typealias Reply = Servo.UsageReport
}

extension Servo.CancelVoice: ServoCall {
    public static let method = "voice.cancel"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.InstallVoice: ServoCall {
    public static let method = "voice.install"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.RemoveVoice: ServoCall {
    public static let method = "voice.remove"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.StartVoice: ServoCall {
    public static let method = "voice.start"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.ReadVoice: ServoCall {
    public static let method = "voice.status"
    public typealias Reply = Servo.VoiceState
}

extension Servo.StopVoice: ServoCall {
    public static let method = "voice.stop"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.CreateWorkspace: ServoCall {
    public static let method = "workspaces.create"
    public typealias Reply = Servo.FolderRoot
}

extension Servo.ListWorkspaces: ServoCall {
    public static let method = "workspaces.list"
    public typealias Reply = Servo.Workspaces
}

extension Servo.ListPulls: ServoCall {
    public static let method = "workspaces.pulls"
    public typealias Reply = Servo.BranchPulls
}

extension Servo.SetWorkspace: ServoCall {
    public static let method = "workspaces.set"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.Bye: ServoNotice {
    public static let method = "bye"
}

extension Servo.Piece: ServoNotice {
    public static let method = "piece"
}

extension Servo.Answer: SessionCall {
    public static let method = "answer"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.Apply: SessionCall {
    public static let method = "apply"
    public typealias Reply = Servo.ConfigApplied
}

extension Servo.CloseAside: SessionCall {
    public static let method = "aside.close"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.Attach: SessionCall {
    public static let method = "attachment"
    public typealias Reply = Servo.StagedFile
}

extension Servo.ReleaseAttachment: SessionCall {
    public static let method = "attachment.release"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.ReadBlob: SessionCall {
    public static let method = "blob.read"
    public typealias Reply = Servo.BlobPart
}

extension Servo.SetBudget: SessionCall {
    public static let method = "budget.set"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.ReadChanges: SessionCall {
    public static let method = "changes"
    public typealias Reply = Servo.ChangeSet
}

extension Servo.ReadFileChanges: SessionCall {
    public static let method = "changes.file"
    public typealias Reply = Servo.FileDiff
}

extension Servo.ReadChangeViews: SessionCall {
    public static let method = "changes.views"
    public typealias Reply = Servo.ChangeViews
}

extension Servo.Complete: SessionCall {
    public static let method = "complete"
    public typealias Reply = Servo.Completions
}

extension Servo.ReadContextUse: SessionCall {
    public static let method = "context.use"
    public typealias Reply = Servo.ContextUse
}

extension Servo.ReadData: SessionCall {
    public static let method = "data"
    public typealias Reply = Servo.Data
}

extension Servo.History: SessionCall, AgentCall {
    public static let method = "history"
    public typealias Reply = Servo.HistoryPage
    public typealias AgentReply = Servo.HistoryPage
}

extension Servo.Interrupt: SessionCall, AgentCall {
    public static let method = "interrupt"
    public typealias Reply = Servo.EmptyResult
    public typealias AgentReply = Servo.AgentInfo
}

extension Servo.Open: SessionCall, AgentCall {
    public static let method = "open"
    public typealias Reply = Servo.Moment
    public typealias AgentReply = Servo.Moment
}

extension Servo.ReadOutput: SessionCall {
    public static let method = "output.read"
    public typealias Reply = Servo.OutputPart
}

extension Servo.ActOnPage: SessionCall {
    public static let method = "page.act"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.ReadDetail: SessionCall {
    public static let method = "page.detail"
    public typealias Reply = Servo.DetailText
}

extension Servo.FindInPage: SessionCall {
    public static let method = "page.find"
    public typealias Reply = Servo.FoundRows
}

extension Servo.PreviewAnswer: SessionCall {
    public static let method = "page.preview"
    public typealias Reply = Servo.DetailText
}

extension Servo.CheckGlob: SessionCall {
    public static let method = "permission.covers"
    public typealias Reply = Servo.GlobCheck
}

extension Servo.CheckPermissions: SessionCall {
    public static let method = "permissions.check"
    public typealias Reply = Servo.PermissionCheck
}

extension Servo.Place: SessionCall {
    public static let method = "place"
    public typealias Reply = Servo.Settled
}

extension Servo.Present: SessionCall {
    public static let method = "present"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.DropQueued: SessionCall {
    public static let method = "queue.drop"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.SendUnsent: SessionCall {
    public static let method = "queue.send"
    public typealias Reply = Servo.Sent
}

extension Servo.TakeQueued: SessionCall {
    public static let method = "queue.take"
    public typealias Reply = Servo.Taken
}

extension Servo.Reload: SessionCall {
    public static let method = "reload"
    public typealias Reply = Servo.ReloadReport
}

extension Servo.SendInput: SessionCall, AgentCall {
    public static let method = "send"
    public typealias Reply = Servo.Sent
    public typealias AgentReply = Servo.AgentTold
}

extension Servo.GiveServers: SessionCall {
    public static let method = "servers.give"
    public typealias Reply = Servo.ServersGiven
}

extension Servo.ReadModels: SessionCall {
    public static let method = "session.models"
    public typealias Reply = Servo.ModelOffers
}

extension Servo.ForkTake: SessionCall {
    public static let method = "session.take"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.Set: SessionCall {
    public static let method = "set"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.RunShell: SessionCall {
    public static let method = "shell"
    public typealias Reply = Servo.ShellStarted
}

extension Servo.CancelSlash: SessionCall {
    public static let method = "slash.cancel"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.RunSlash: SessionCall {
    public static let method = "slash.run"
    public typealias Reply = Servo.SlashEnded
}

extension Servo.ReadSpending: SessionCall {
    public static let method = "spending"
    public typealias Reply = Servo.Spent
}

extension Servo.ReadSpendingTotals: SessionCall {
    public static let method = "spending.totals"
    public typealias Reply = Servo.SpentTotals
}

extension Servo.SteerInput: SessionCall, AgentCall {
    public static let method = "steer"
    public typealias Reply = Servo.Steered
    public typealias AgentReply = Servo.AgentTold
}

extension Servo.RetryTurn: SessionCall {
    public static let method = "turn.retry"
    public typealias Reply = Servo.Sent
}

extension Servo.ReadBlocks: SessionCall {
    public static let method = "view.history"
    public typealias Reply = Servo.BlockPage
}

extension Servo.ViewOpen: SessionCall {
    public static let method = "view.open"
    public typealias Reply = Servo.ViewMoment
}

extension Servo.ShowAgent: SessionAsk {
    public static let method = "ui.agent"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.AskParams: SessionAsk {
    public static let method = "ui.ask"
    public typealias Reply = Servo.AskResult
}

extension Servo.FillIn: SessionAsk {
    public static let method = "ui.form"
    public typealias Reply = Servo.FilledInputs
}

extension Servo.PickModel: SessionAsk {
    public static let method = "ui.model"
    public typealias Reply = Servo.ModelPicked
}

extension Servo.ShowPage: SessionAsk {
    public static let method = "ui.page"
    public typealias Reply = Servo.EmptyResult
}

extension Servo.AskOnPage: SessionAsk {
    public static let method = "ui.page.ask"
    public typealias Reply = Servo.PageAnswered
}

extension Servo.PickParams: SessionAsk {
    public static let method = "ui.pick"
    public typealias Reply = Servo.PickResult
}

extension Servo.SwitchTo: SessionAsk {
    public static let method = "ui.switch"
    public typealias Reply = Servo.Switched
}
