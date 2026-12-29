# Log

## 2026-12-29

- Sessions open sooner, by owner request: the [process of a terminal's first session](tech/detached-sessions.md#finding-and-starting-a-host) starts with
  the terminal, the [GitHub remote](tech/github.md#which-repository) is read without starting `git`, and what goes before the log
  [waits for the log's sync](tech/sessions.md#event-log) to reach the drive on macOS. The mark on
  a [kept list of trust files](adr/0151-sessions-of-apps-check-the-files-they-know-first.md) is not forced there either.
- [The model or the user acts](PRD.md#vision) (`F212`, [ADR-0146](adr/0146-the-model-or-the-user-acts.md)), by owner decision: Servo tells the model what it needs to know, and by itself only
  guards and keeps books. Servo no longer commits for an agent. One that is about to end is told once what it has not committed, and what
  is left stays in its [worktree](tech/subagents.md#worktrees), which the result names.
- The owner read every text that Servo sends a model and approved these changes. The person is "the user" in all of them. Servo's messages are between `<harness>` tags
  [on APIs without a role for them](tech/provider-apis.md#messages). A refused command starts with `Not run:`, which `tool.vetoed` keeps as `content`. What
  a [GitHub block](tech/github.md#what-the-model-is-told) is comes with the first one and not in the system prompt. The message about an agent that ended has no counts.
  Notes after `/undo`, for a goal, and about [a pull request](tech/auto-merge.md#what-the-model-hears-of-the-rest) are Servo's, and a goal's instructions are said once.
- The line of [`agent`](tech/subagents.md) in the prompt's command index opens with what agents are for, "Use to delegate work", by owner decision. Before, it
  said only what the command does.
- The lines around the prompt no longer [join what they say with a dot](DESIGN.md#the-attention-line), as the owner asked: a hint is a short sentence that
  names its command, as in `2 memories to approve, review them with /memory`, and a list of keys has wider gaps.
- A sandboxed command can read the files of [automations](tech/automations.md) and their scripts, and still write none of them. The owner was asked to leave the sandbox
  for a `cat` of what `automation show` prints anyway. What Servo keeps beside them stays closed.
- A diagram with [no room for the texts beside its lines](DESIGN.md) has numbers there and lists the texts below
  ([ADR-0148](adr/0148-a-label-without-room-is-listed.md), `S1007`), and a sequence diagram may have a participant called `Opt`. Both showed their source before.
- The owner can sign in to GitHub [from the terminal and a shell](tech/github.md#from-the-terminal) (`S994`), with `/github`, `servo github`, or when
  `/auto-merge` needs a login, from a mock that they approved. A question on a page can hold a code to copy, and end by itself.
- In auto-merge [the model looks after the pull request](tech/auto-merge.md#while-it-is-on) ([ADR-0147](adr/0147-the-model-looks-after-its-pull-request.md), `S1003`), by owner
  decision: it pushes, replies, resolves, and runs a flaky check again, with commands that work in every turn. Servo wakes it for what is new, keeps the guardrails, and merges.
  Before, Servo did those steps after each turn, and took a turn that had pushed by itself for one that did nothing. **Breaking**: `auto_merge.reply` is on by default,
  `auto-merge fixed` and `leave` are gone, commits from the owner's own turns are no longer pushed by themselves, a change in `.github/` is pushed without a question, and the record `auto_merge.fix` is `auto_merge.push`.
- The model hears that [the branch is out of date](tech/auto-merge.md#when-the-branch-is-out-of-date) and merges the base branch itself (`S1002`), in the push of a fix where there is one.
  Before, GitHub merged it after the fix, and every check ran twice.
- An Agent Plugin can be added and updated when the owner's git settings [send `https` addresses to `ssh`](tech/agent-plugins.md#installing). It is
  still fetched over `https` alone.
- A pull request can merge without the newest `main`, and CodeQL scans `main` at night and not each push
  ([ADR-0145](adr/0145-main-tests-what-was-merged-together.md)), by owner decision. `main` tests its newest commit, one run at a time.
- The coverage run [writes far less](tech/quality.md#testing-strategy), which the session tests likely failed at random over.
- A pull request runs the macOS tests [only when it changes the sandbox or the permissions](tech/quality.md#what-a-pull-request-runs), because the owner found
  the wait for a Mac slowed every merge and release. `main` and a release's pull request still run them all.

## 2026-12-28

- [Workflows](tech/workflows.md) (`F58`, [ADR-0098](adr/0098-a-workflow-is-a-folder-that-servo-runs.md)) have their final format and screens, approved by the owner: shorter settings (`repeat`,
  `if`, `retry`, `steps: in parallel`), votes, filters, early stops, lists with fields, a form for missing inputs, a diagram, and the run's state with each
  message of the owner. A project's workflows are trusted by name.
- The first of three parts of [workflows](tech/workflows.md#what-is-built) is built (`S966`, `S985`, `S986`, `S1001`): the check, agent and command steps, groups and loops, `/workflows`
  with its diagram, `/<name>` with a form, and `servo workflow`.
- After the owner tried it, a workflow is [checked before it starts](tech/workflows.md#the-check-before-a-start), with Run anyway, Fix it for me, and Cancel; its plan is drawn
  [above its start](tech/workflows.md#in-the-conversation); `d` on `/workflows` shows its [files](tech/workflows.md#the-definition); and a valid one in a reply has colors. Its color is a blue indigo.
- `workflow read` prints a [workflow's file](tech/workflows.md#for-the-coordinator), the prompt says when to use `workflow`, and the line that asked for a start stays in the conversation, after the owner missed all three.
- Servo will not [commit what a workflow's step leaves](tech/workflows.md#worktrees) in a shared worktree, by owner decision: the step is told and does it itself.
- [Automations](tech/automations.md) (`F100`) are finished but for workflows: they start for what happens on [GitHub](tech/automations.md#github), go on in a session or let
  a small model [choose one](tech/automations.md#dispatch), try a [fix that fails](tech/automations.md#when-a-fix-fails-too) twice more, and can use `auto`
  ([ADR-0104](adr/0104-an-automation-can-use-auto.md) is accepted). Dispatch asks yes or no about each session, so that a decision model can answer it, and the service
  reads the commits of a run from its checkout. The owner approved the screens.
- Writing and sending a message [does not scroll the transcript](DESIGN.md#transcript-viewport), as the owner asked: steering used to bring a view back down to its
  newest row. A frame reaches the terminal in one write, as synchronized output, which costs nothing that can be measured.
- A reply [fades in evenly](DESIGN.md#motion), a thought's line and a quick command stay long enough to be read, and news on the
  [attention line](DESIGN.md#the-attention-line) fades out, as the owner chose from a mock. `tui.motion` turns it off, under `experimental` until release.
- The prompt has the Mac app's [two lights](DESIGN.md#prompt-lights) on its border and `❯` as its send control, in cyan where a turn starts. The owner chose the look
  from a mock, with `tui.prompt_lights` as `none`, `monotone` or `rainbow`, under `experimental` until release.
- Every question and list has [one look](DESIGN.md#questions-and-lists): the current row has the fill and the bright left edge that lists had,
  in place of a cyan `›`, the question is in the top edge, and the status line names the keys in one order, with `Esc Decline` on every question.
- The [terminal's tab](DESIGN.md#the-tab) shows the session's title and whether Servo works, waits or is done, and the theme
  [follows the terminal](DESIGN.md#themes) between light and dark by default, as the owner chose from a mock, who asked for no word about it on the attention line.
  `tui.tab_status` turns the tab off, under `experimental` until release.
- What takes a click [lights up under the mouse](tech/surfaces.md#mouse) and says what the click does, a click on the language over a snippet copies it,
  what was copied or jumped to lights up once, what came while the person was away begins under `New since 14:02`, and a changed line has a
  stronger fill where its words differ. The owner chose each from a mock.
- The prompt [marks names it cannot find and misspelled words](tech/surfaces.md#doubtful-words), as the owner approved with the crate `spellbook`.
  `tui.spelling` turns the words off, under `experimental` until release.
- What Servo is doing is said [in words for a person](DESIGN.md#the-readout), as the owner approved: `Opening Session Inspector` in place of `Running /inspect`.
  `SlashCommand::activity` is required, which breaks plugins without it, and each kind of the model's work has one word of its own.
- What stands at the end of a list row is cut before it covers the row's name or runs into the pane beside the list, which the owner saw on `/auto-merge`.
- Auto-merge hands over a failed check [while others still run](tech/auto-merge.md#while-checks-run), and holds the commits until all are done. Then the model
  is woken to push them with `auto-merge push`, by owner decision. Review comments don't wait for the checks either.
  The line under the prompt field counts the checks that are done and those that failed (`S1000`), in the look that the owner picked.
- A run of an automation can [show its owner a notification](tech/automations.md#when-nobody-is-there) with `notify <text>`, by owner decision, because
  `osascript` cannot do it in the sandbox. No other session has the command (`Command::automation_only`).
- An empty conversation has [the Servo mark](DESIGN.md#the-mark) behind it, in braille dots that sway and turn (`F211`), from a mock that the owner
  approved. It is fainter than `FAINT`, and gone with the first message. [`tui.logo`](tech/config.md) holds it still or turns it off, and is unreleased.
- Auto-merge works in a project whose Git objects are named by SHA-256, as Servo's own are: its [own repository](tech/auto-merge.md#pushing) and the
  bundles are of the project's format. A pull request that [could not be opened](tech/auto-merge.md#opening-one) can be tried again once the owner writes.
- A session [keeps its system prompt](tech/agent-loop.md#a-prompt-that-changes) when a skill, an agent, a command, or a context file changes (`F210`,
  [ADR-0142](adr/0142-a-session-keeps-its-prompt-and-is-told-what-changed.md)), and its model is told the difference in one message. Before, every session
  that was reloaded or resumed paid for its whole conversation again, and lost its earlier thinking on Claude. By owner decision the person sees this
  only in `/inspect`, and an open session still looks for changes only at a reload. DeepSeek V4.1 Flash followed each change, a reversed `AGENTS.md` rule too; Claude and GPT were not tried.
- Servo [refuses a few commands by itself](tech/permissions.md#commands-servo-always-refuses) in every mode, such as `sudo` and `rm -rf /`
  (`F208`, [ADR-0140](adr/0140-servo-refuses-a-few-commands-by-itself.md)), by owner decision. An entry of the owner's that spells one out takes it back.
- `auto` is the [default permission mode](tech/auto-permissions.md#when-auto-is-only-the-default) (`F209`, [ADR-0143](adr/0143-auto-is-the-default-mode.md)), by owner
  decision and before the reviewers are measured. The small model of the owner's provider reviews unless they name another, the first setup
  [asks who checks commands](tech/provider-setup.md#who-checks-commands), and a session with no model to review asks the owner instead. `F133` still measures the reviewers.
- [`servo run`](DESIGN.md#servo-run-stream) looks like the transcript on a terminal (`S989`), from a mock the owner approved. Pipes, files, and `--json` get
  what they got.
- A switch says nothing of a session that is [left at rest](tech/detached-sessions.md#leaving-and-coming-back), by owner decision. One that
  still has something going is named with it, as before.
- A session that an app opens [searches its project once](tech/config.md), not twice: `servo rpc` tells the host where the files are, as the terminal does.
- A session that an app opens in a trusted project no longer waits for [the search of the whole project](tech/config.md), which follows once it is open, as for the
  first session of a terminal ([ADR-0151](adr/0151-sessions-of-apps-check-the-files-they-know-first.md)), by owner decision. Before, the search was made twice.
- The [Mac app](tech/mac-app.md#what-comes-first) (`F66`) is being built in `app/`, and its first release is smaller, by owner decision: setup, the
  sidebar, and working sessions (`S967`). Rows of the conversation draw their own text, because SwiftUI inside them was too slow in a prototype.
- A menu page [says that its command is at work](DESIGN.md#acting-on-a-page) after 200 ms, on the row too, and can be used meanwhile, as the owner chose. Listing and
  changing the config [searches the project once at most](tech/config.md) ([ADR-0139](adr/0139-menus-look-where-the-last-search-found-the-files.md)): turning
  a plugin off took 0.78 s in a project of 30,000 folders and takes 0.23 s, most of it the reload.
- What grows with a session is [faster](tech/quality.md#what-grows-with-a-session): the redaction before each request, `servo usage`, opening a long session,
  and commands that print a lot. What is redacted and what is shown did not change.
- A key held with Shift is in words on a Mac too, as `Shift+Enter`, by owner decision: terminal fonts draw `⇧` as a [thin outline](DESIGN.md).
- Mermaid diagrams have a [tone for each kind of node](DESIGN.md) and round corners in place of slants (`S982`), which the owner asked for.
  Twelve more kinds are drawn, by Servo itself (`S983`, [ADR-0137](adr/0137-servo-draws-the-kinds-the-renderer-does-not.md)).
- The [system prompt](tech/agent-loop.md#system-prompt) closes by asking for plain language in Markdown with `mermaid` diagrams, in words that the owner approved.
  `session.output_instructions` replaces that line or leaves it out (`S984`).
- An app can start [a chat](tech/rpc.md#about-sessions), a session in no project, and make one a project later under the same ID
  ([ADR-0108](adr/0108-a-chat-is-a-session-in-a-folder-of-its-own.md)). Whether a session is a chat follows from its folder, so one that is started in a
  chat's folder is a chat too.
- An app can set [the budget of one session](tech/rpc.md#what-the-session-connection-gains) while it runs, send
  [lines of a file](tech/terminal-attachments.md#lines-of-a-file) with a message, and read what startup warned about. A row of the listing says what
  started the session. `servo --help` and shell completions leave `servo rpc` out, by owner decision.
- The terminal [does not move to blocks](tech/rpc.md#the-conversation-as-blocks) (`S718`, [ADR-0138](adr/0138-the-terminal-keeps-drawing-from-events.md)), by owner decision. A test holds it and what an app shows to the
  same words. An app can ask for [the pull request of each branch](tech/github.md#pull-requests-by-branch) with `workspaces.pulls` (part of `S882`).
- An app can [sign the owner in to GitHub](tech/github.md#signing-in) without `gh` (`S882`). By owner decision that app can also write, so that
  auto-merge [needs no `gh` either](tech/auto-merge.md#logins) ([ADR-0144](adr/0144-servos-sign-in-can-write.md), `S993`). Signing in from the terminal followed (`S994`).
- [`servo acp`](tech/editors.md) (`F73`) runs Servo in editors: sessions, replies, questions, changes, menus, and the editor's MCP servers (`S196`, `S959`, `S956`,
  `S957`). `servo rpc` has [what it needed](tech/editors.md#what-servo-rpc-gains). `session/close` became `end` in `sessions.close`, because only the host knows who else has the session open.
  The owner tried it in Zed and had two things changed: commands that an editor can't show are not offered, and neither are decision models. Trying it in a JetBrains IDE is left (`S197`).
- A [decision model](tech/auto-permissions.md#systemone) can't be chosen for a conversation anywhere, by owner decision. OpenCode's model list marks them, and
  Servo goes by that mark, not only by Jev's name. The marked ones can review commands.
- [Automations](tech/automations.md#what-starts-it) also start by a check: new commits, changed files, a session that ended, or a
  [script](tech/automations.md#a-check-script) of the owner's or the model's (`S779`, and all of `S732` but GitHub). A script runs in a sandbox that starts
  from nothing (`ReadScope`), and is approved with what runs it. `servo automation test` tries a check and starts nothing. Checks wait at most
  a day, scripts are Python or Node by the ending of their name, and what an automation did is in the log as `ignored`.
- The [Mac app](tech/mac-app.md) changed after a second look at its design, by owner decision: sessions that need the owner are in a group on top, a
  [question of the model](tech/mac-app.md#a-question-of-the-model) has its choices on the card, an approval shows the rule it would save, a
  [failed turn](tech/mac-app.md#when-a-turn-fails) has buttons that help, only what floats is glass, the panel stays closed until a file changed, and a workspace has
  all its settings on one page. The panel also gets [terminals](tech/mac-app.md#terminals)
  ([ADR-0136](adr/0136-terminals-in-the-mac-app-are-the-owners.md)) and the [pull requests](tech/mac-app.md#the-pull-requests-view) of the repository, which it only reads.
- Then from the owner's comments: files are always a tree, an attachment is a mention in the text, there is a page for [all sessions](tech/mac-app.md#all-sessions), a pull request
  shows its newest activity first, and [Agent Plugins](tech/mac-app.md#agent-plugins) and [MCP servers](tech/mac-app.md#mcp-servers) have pages in the settings. After trying the first
  build, they had the pinned message removed, one wider column for the conversation and the field, and the terminal's sessions hidden until asked for.
  `servo rpc` has the [planned calls](tech/rpc.md#about-agent-plugins-and-mcp-servers) for this.
- The owner's feedback is built (`F195` to `F203`): their own [context files](tech/extensions.md), a project's [`.mcp.json`](tech/mcp.md), the help of
  `agent start` with the [first mention](tech/agent-mentions.md), no `agent run`, [`~/.agents/servo.json`](tech/config.md), `~` in [paths](tech/surfaces.md),
  a branch that stays current, Mac key symbols, and [Markdown in the prompt field](DESIGN.md), whose mock the owner approved. They also asked for a way
  to turn the symbols off, which is `tui.key_names`.
- A detached run lets go of its command rules [before its end is in the log](tech/detached-sessions.md), and `/reload` before the first message takes the terminal's settings too.
- `Ctrl+O` puts a [cursor in the conversation](tech/surfaces.md#transcript-cursor) that opens, copies, and searches (`F207`), in place of opening the newest block, which
  the owner found clunky. Several blocks stay open at once, and members of a folded line open by themselves. The setting `transcript.toggle_output` is `transcript.browse`.
- [Clicks](tech/surfaces.md#mouse) work everywhere in the terminal, by owner decision. They were evaluated and left out under `F28`. A click never answers a question about safety.
- [Goals](tech/goals.md) (`F175`) are built: `/goal` keeps a session working until what the owner asked for is true, which their check and a second model
  decide ([ADR-0135](adr/0135-a-goal-is-judged-by-a-second-model.md)). Loops (`F176`) are parked by owner decision, since `wake --in`, automations, and goals cover what they were for.
- The model can wait for [a time and nothing else](tech/wakes.md) with `wake --in 10m` (`F206`), for what no command can watch, such as a
  deployment. The terminal shows the time that is left.
- For an app, [a failure says its cause, `turn.retry` goes on with a turn that failed, and `permission.covers` checks an edited glob](tech/rpc.md#what-the-session-connection-gains)
  (`S965`). The owner can answer a choice question of `ask-user` in their own words. `no_model` is a new `error_kind`.
- [`sessions.card` and `sessions.pin`](tech/rpc.md#about-sessions) are built. A card has no changes of a session that does not run, since only its host
  can compare files.
- An app says with [`sessions.present`](tech/rpc.md#about-sessions) whether its owner is at a session and has it in view, and with `on_lost` that losing
  the app is only a detach. The terminal reports its focus the same way, and a row of the listing has `attended`.
- An app can [search, name, keep, archive, delete, export, and fork](tech/rpc.md#about-sessions) stored sessions over `servo rpc`, and bring a fork's changes
  over. Deleting takes back what `sessions.deletion` showed, in place of a token, `archived` and `kept` are values and not calls of their own, and a
  fork's changes are read with `sessions.fork_changes` before `sessions.take`.
- An app can [read the records of a session](tech/rpc.md#about-a-sessions-records) over `servo rpc`, as `/inspect` shows them, without starting it.
- An app on the same machine can [record speech](tech/rpc.md#voice) over `servo rpc` and hears how loud it is. New beside what was specified: the states
  `installing` and `unsupported`, `voice.warning`, and `voice.cancel` for a download.
- A start of the terminal in a large trusted project checks [the files it knows first](tech/config.md) and walks the rest once the session is ready
  ([ADR-0134](adr/0134-a-start-checks-the-files-it-knows-first.md)). A new file where the start opens nothing is asked about one start later, which the owner accepted
  after a security review of the design.
- [Auto-merge](tech/auto-merge.md) (`F59`) is built for the terminal, all of it at once by owner decision: checks, conflicts, and comments are fixed, and the merge is `none`,
  `ask`, or `auto` ([ADR-0122](adr/0122-servo-pushes-and-merges-for-the-owner.md)). A plugin can now start a turn, ask the owner, and keep a session open from the background, and read GitHub
  through the `github` plugin. What an app needs (`S915`) is still open.
- [Automations](tech/automations.md#what-is-built) that start at a time are built (`S337` to `S340`, `S734`): one file each, shown whole before it is on,
  with limits for a run and a day, `servo automation`, `/automation`, and a service that is there only while one is on. It takes 15 MB on Linux.
  By owner decision the model can ask to turn one on, a run by hand can go past a limit of the day after a question, and the next start of
  `servo` says what ran, in place of a note in every open terminal.
  Checks, `continue`, `dispatch`, and `auto` follow in two more parts.
- [Automations](tech/automations.md) (`F100`, planned): Python and Node run in the closed sandbox, and the spec says
  [what they need](tech/automations.md#what-an-interpreter-needs). By owner decision an upgrade within one Homebrew package
  turns nothing off, `automation propose` also changes one that exists, and `show` prints the task and the script.
- [`/plugin`](tech/surfaces.md#agent-plugins-on-the-page) installs, updates, and removes Agent Plugins in a session (`S846`), which completes `F183`. The
  owner approved the mock. The setting stays under `experimental` until the release that has it.
- [Agent Plugins](tech/agent-plugins.md) run their hooks, which can refuse and never approve (`S844`), and update with `servo plugin update` or, when
  the owner turns it on, by themselves (`S847`). A version counts by its files and not by its commit. Hooks do not see the prompt that an
  agent is given. Only `/plugin` (`S846`) is left.
- The settings `packages`, `update.auto`, `sandbox.network.listen`, and `sandbox.network.connect` left [`experimental`](tech/config.md#experimental-settings), because 0.22.0 releases them.
- [Memory](tech/memory.md) (`F131`, [ADR-0123](adr/0123-memory-is-the-owners-and-the-model-keeps-it.md)) is built: the model keeps notes with `memory`, a new session
  starts with a line for each, and the owner has `/memory` and `servo memory`. By owner decision it works in a plain folder, the transcript also says when a
  memory is loaded, and nothing is said of the list at a session's start. `memory.approve` is experimental until the release and takes `none` or `model`;
  `MemoryStore` in the SDK moved to reflection (`S927`), its first user.

- Jobs can listen on [ports the owner allows](tech/executors.md#listening-on-this-computer) (`F166`, [ADR-0087](adr/0087-a-job-may-listen-on-a-port-that-the-owner-allowed.md)):
  `job start --port N` is model-only, asks in every mode unless `sandbox.network.listen` or a grant allows it, keeps
  project grants in `~/.servo/grants.json`, kills a listener others could reach, and commands may connect only to
  `sandbox.network.connect`.

- `--help` is colored on a terminal, and most flags have a [short form](tech/surfaces.md) whose letter means the same in every command (`S961`), as the owner asked. Tables fit the width of the terminal (`S962`).
- [`/update`](tech/distribution.md#update) installs the newest release from the terminal, and `/update auto on` has the daily check
  [install it](tech/distribution.md#automatic-updates) without being asked (`F205`, [ADR-0133](adr/0133-the-owner-can-have-updates-installed.md)),
  both by owner decision. The setting is off by default.
- [Editor support](tech/editors.md) (`F73`, [ADR-0132](adr/0132-editors-reach-servo-through-a-translator.md)) has a design: `servo acp` translates the
  Agent Client Protocol into the messages of `servo rpc`. The owner decided that only they trust a project, that the editor's MCP servers become commands, and that
  quitting the editor stops nothing. ACP version 2 and the public registry are deferred.
- Resuming an [agent that runs](tech/detached-sessions.md#finding-and-starting-a-host) opens the session whose host has it, at the agent, as the
  owner asked. Sending to it or waiting for it names that session. An agent has no host of its own, and the refusal pointed at `servo session stop`.
- A trusted project's skills are [trusted by name](tech/config.md) (`F204`, [ADR-0131](adr/0131-skills-are-trusted-by-name.md)), by owner decision: changing one does not ask
  again, and a new name, `.servo.json`, or an agent definition does. Tuning a skill asked each time, and so did worktrees whose branch had another version of one.
- `servo session ls` covers [every worktree of the repository](tech/starting-sessions.md#which-session-is-taken-without-an-id), and `servo -r` without an ID also
  opens a session that runs in another one ([ADR-0130](adr/0130-a-session-is-found-from-its-repository.md)). A session detached in a worktree of Servo's was not found from the main checkout. `servo run -r` keeps to its checkout.
- `servo session ls` marks an agent's row with `(agent)`. The owner had resumed one by its ID in place of the session that ran it.
- An app can [read and change settings](tech/rpc.md#about-servo) over `servo rpc`, the owner's and a trusted project's, which then stays trusted
  ([ADR-0109](adr/0109-an-edit-in-an-app-keeps-trust.md)). It also reads the prompt history, usage, storage, the checks of `servo doctor`, and
  the changelog. `config.get` is dropped, because `config.list` says the same.
- An app can [list, write, and delete agent definitions](tech/rpc.md#about-agents). What the file says beyond the fields an app knows stays.
- An app can [list, name, hide, and make projects](tech/rpc.md#about-workspaces) over `servo rpc`, and [read the files](tech/rpc.md#about-files) of one
  without a session. Every folder on the way is opened by itself and through no link, and what the sandbox keeps from commands is `denied` here
  too. The rows of sessions have `root`, the project that they are part of.
- A session's connection can [read a command's full output and a sent file](tech/rpc.md#what-the-session-connection-gains), and a message with a
  `send_id` is sent once, however often a client repeats it. `message.queued` keeps the turn that it was for as `reader`.
- An app can [set up providers and choose the default model](tech/rpc.md#about-servo) over `servo rpc`. `providers.check` and `models.set_default` are new,
  and an answer never repeats a key.
- [Swift and TypeScript types](tech/rpc.md#messages) of `servo rpc` (`S721`) are generated from the schema into `clients/`, and CI compiles them and reads a
  sample of each. Swift reads a page of 200 blocks in 5 ms, which settles that the protocol stays JSON.
- A start of the terminal walks the project [once](tech/config.md) again, also for what it asks of the config before and just after the first
  session opens. The [shadow repository](tech/plugin-system.md) of checkpoints is configured in one write, so the first message waits less.
  agent is given.
- [Agent Plugins](tech/agent-plugins.md) install from the command line and bring their skills, commands, agents, MCP servers, and `bin/` programs (`S842`,
  `S843`, `S845`). By owner decision, npm and Bun packages are fetched only after a yes of their own, `bin/` is on the `PATH`, and a folder without a manifest is taken. The
  record keeps which parts were approved, so that a newer Servo does not run one that was never shown.
- Release 0.21.0 is the first that [merging its pull request started](tech/distribution.md#how-a-release-is-made), from the tag to the comment on that
  pull request, so `S910` and `S911` are delivered, and with them `F193`.
- Only a `permission_request` hook in the user's config can [allow a sandbox rerun](tech/executors.md#escalation-on-denial), as for a command. A
  project's hook can still refuse one. By owner decision.
- [Servo security](SECURITY.md) says what Servo promises on each platform, what only helps, when a security question may interrupt, and what
  counts as a vulnerability. The owner approved it. By owner decision a trusted skill or workflow of the project or the
  owner is to be trusted by its name, so that an edit does not ask again.
- Interoperability with other tools' files, by owner decision: [context files](tech/extensions.md) read the Servo home's `AGENTS.md` and `CONTEXT.md` ([ADR-0125](adr/0125-user-level-context-files.md), `F195`), config reads `~/.agents/servo.json` below `~/.servo/config.json` ([ADR-0126](adr/0126-shared-user-config.md), `F199`), and the project root's `.mcp.json` feeds MCP servers below Servo config ([ADR-0127](adr/0127-project-mcp-json-interoperability.md), `F196`). Servo never writes `.mcp.json`, skips what it cannot run there, and needs an exact-definition approval for each server. The sandbox protects `~/.agents/servo.json` as it does the Servo home's config.
- Terminal and CLI feedback: human-facing paths show `~` while `--json` and model-facing text stay absolute (`F200`), the title row's branch is reread after a `!` shell line and while idle (`F201`), macOS key caps use Apple symbols in `/keybinds`, its messages, and the status hints (`F202`), the Mac app draws shortcuts as `⌘K` rather than `Cmd+K` (`S948`), and the prompt field is designed to highlight Markdown after a mock (`F203`). The first agent-mention note in a conversation preloads the `agent start` help (`F197`).
- `agent run` is removed by owner decision ([ADR-0128](adr/0128-no-agent-run.md), `F198`): `agent start` is the only way the model starts an agent, and answers arrive as messages. The earlier decision to keep it is reversed.
- [The conversation as blocks](tech/rpc.md#the-conversation-as-blocks) (part of `S718`) is built for apps: live with `session.view.open`, page by page with
  `session.view.history`, and from the log with `sessions.read`. The spec now has the kinds `outside`, `hook`, and `agent`, the messages
  `view.removed` and `view.queue`, and how an ID is made. The terminal still makes its own.
- The [title line](tech/title-and-status-rows.md#narrow-terminals) cuts a long folder and branch, down to 40 cells, before it gives up the context
  percentage or the cost. A worktree's folder and branch can fill the line, which left no room for either on a terminal of any width.
- What a deleted session used [stays in `/usage` and `servo usage`](tech/usage-records.md#usage-that-outlives-its-session) (`F189`,
  [ADR-0116](adr/0116-usage-outlives-its-session.md)), as does a `--no-session` run and a provider probe. `usage/kept.jsonl` has the counts and
  nothing that was said. The owner approved the lines that say so.
- A multi-select question marks its choices with the `✓` and `○` of a [task list](DESIGN.md) in place of `[x]` and `[ ]`, as the owner asked.
- [`servo rpc`](tech/rpc.md#what-is-built) (`S717`) finds, watches, opens, and ends sessions, asks about trust first, and passes each session's own
  messages on. The spec says what it reads of them, how `sessions.open` answers, and how the end of a session is told. `on_lost`,
  `sessions.present`, and `attended` are still to come.

## 2026-12-27

- In kitty and Ghostty the [spinner](DESIGN.md) is a smooth drawn arc (`S939`), by owner decision. Other terminals keep `◜◝◞◟`.
- [Web search](tech/web-search.md) (`F56`, planned) is designed: one `search` command with keyless Exa as a trial. When its limit is reached, the session halts until the
  owner sets up a service with a key or continues without search, which the model is told as an error ([ADR-0129](adr/0129-search-starts-as-a-trial-and-halts-at-its-limit.md)),
  by owner decision.
- `#123` in the prompt field names an issue or pull request of the project's repository, with a list to pick from, and brings its title and text
  into the message through the owner's `gh` ([GitHub references](tech/github.md), `S312` to `S314`, `S813`). `gh auth status` is asked without
  `--no-refresh`, which `gh` does not have. Signing in without `gh` (`S882`) is still open, so `F95` is too.
  A number has GitHub's color for how it stands, from three new theme roles, and `Enter` takes one that is typed to its end before it sends, both by owner decision.
- [Auto-merge](tech/auto-merge.md) (`F59`) has a design ([ADR-0122](adr/0122-servo-pushes-and-merges-for-the-owner.md)): `/auto-merge` fixes checks, conflicts, and comments as the owner
  set it, and merges never, after a question, or by itself. The owner chose the settings and the command, and that the model hears of what is left to them with their next message. `auto` still asks after Servo resolved a person's comment. It is built in
  three parts, the first of which only shows how the pull requests stand. The owner approved it with its mock. GitHub's sign-in also reads checks and logs.
- [Memory](tech/memory.md) (`F131`, [ADR-0123](adr/0123-memory-is-the-owners-and-the-model-keeps-it.md)) and [reflection](tech/reflection.md)
  (`F194`, [ADR-0124](adr/0124-reflection-edits-memory-and-proposes-the-rest.md)) are drafted as two plugins. By owner decision the model keeps memory by
  itself. `memory.approve` holds the model's changes, reflection's, both, or none, which is the default. Reflection edits memory without asking and proposes every
  other change: to context files, in the kinds that hold most of a project's instructions, and also skills, permissions, hooks, workflows for work that the owner directs by hand, and agent definitions for
  a helper that they keep describing. It can also offer to correct a ticket that the owner found wrong. One correction is enough,
  also one that the model made itself, and what the owner declines is not suggested again. When not all memories fit in the list of a new session, the ones that earlier
  sessions needed are listed, which reflection finds out and code puts in order.
  `reflection.changes` limits it to some kinds of change, such as memory only.
  `/reflect review` opens a session to talk a suggestion over, and `/reflect auto` turns the background passes on or off. It comes after workflows (`F58`). The owner approved both, with their screens. After a
  second review only the model's own line can use `memory`, and code settles what reflection may save unasked.
- [Usage records](tech/usage-records.md) are built, except for deleted sessions (`F188`, [ADR-0115](adr/0115-every-request-leaves-a-usage-record.md)):
  `/btw`, titles, and requests that were cut off count, and a cache write that lasts an hour costs twice the input. The event log is version 11.
- A configured hook can [give the model text and keep a turn going](tech/plugin-system.md#hooks) (`F184`,
  [ADR-0102](adr/0102-hooks-that-steer-the-model.md)). `hook.context` records what it said, `pre_turn_end` is the new event, and the
  event log is version 11. The owner approved the feedback message that the terminal shows for each.
- [Merging the release pull request starts the release](adr/0121-merging-the-release-pull-request-releases.md) (`F193`), and the owner's approval is the one gate
  before anything public, by owner decision. The skill ends at the pull request. Not yet used for a release.
- A `bash` call without a `timeout` goes on as a background job at `bash.default_timeout_s` rather than being killed
  ([long commands](tech/long-commands.md), `F192`, [ADR-0120](adr/0120-a-long-command-becomes-a-job.md)), by owner decision. There is no new setting. The owner chose the row
  that the terminal ends it with.
- [Usage records](tech/usage-records.md) (`F188`, `F189`, planned) bring `/usage` closer to a provider's bill, as the owner asked: `/btw`,
  titles, and requests that were cut off are recorded, the last with an estimate ([ADR-0115](adr/0115-every-request-leaves-a-usage-record.md)). A deleted
  session leaves its token counts ([ADR-0116](adr/0116-usage-outlives-its-session.md)).
- The [bash tool](tech/agent-loop.md#bash-tool) lists `description` first, and every provider API sends a tool's parameters in that order
  (`F191`, [ADR-0118](adr/0118-a-tools-parameters-keep-their-order.md)), so a person reads what a long command does while the model writes it.
  The tool text and the command index are shorter, the prompt has three sentences on how to work, and its budget is 125 tokens in place of
  100. The owner approved the whole rendered prompt.
- A model's call that runs `nohup`, or leaves something behind with `&`, is not run where `job` exists
  ([ADR-0119](adr/0119-a-call-leaves-no-process-behind.md)), as the owner asked.
- Sessions that a newer Servo wrote are one warning with a count, where each had its own (`S902`), as the owner asked.
  `servo session ls --unreadable` lists every [session that cannot be read](tech/sessions.md) and why. Other warnings that say one thing of several items
  (agent files, shadowed names, keybinds, storage, jobs, attachments) name them all in [one line](DESIGN.md).
- GitHub sign-in, issue and PR mentions (`F95`), and auto-merge (`F59`) move forward to the milestone of the Mac app, which offers the sign-in,
  by owner decision. Auto-merge no longer waits for workflows (`F58`), which stay where they were.
- Release candidate 0.20.0-rc.1 is the first [release with binaries](tech/distribution.md) and the first whose crates the workflow published, so `S201` and `S890`
  are delivered, and with them `F75`. All five files are attested, crates.io accepted the sign-in for all 31 crates, and the install script put
  it on Linux and macOS.
- [`experimental`](tech/config.md#experimental-settings) in the user config mirrors the root of the file and ignores what a build does not take
  (`F190`, [ADR-0117](adr/0117-experimental-mirrors-the-config.md)), as the owner asked. New settings live there until their feature is released.
- The groundwork for [`servo rpc`](tech/rpc.md) (`S717`): listing sessions, starting them, and settling a project's trust no
  longer go through the terminal's session manager, and a process that lists again reads only what changed. The spec no longer
  lists completion, progress, changes, and cost as missing from the session connection, which has them.
- `@reviewer` in the prompt field names an agent for the main session, which does the delegating with a note from Servo
  ([agent mentions](tech/agent-mentions.md), `F178`). Two mentions of one agent ask for two. The owner dropped the line that went straight
  to an agent after trying it, because the name alone, or a task that needs the conversation, is as common. `NameSource` takes
  the place of `ReferenceSource`, and the event log is version 10. Agents have a color role of their own, and pasted text is a gray lavender.
- In the [completion list](DESIGN.md#completion-list), `Tab` moves, `Enter` takes a name or runs a command, and a whole name that starts a longer one
  keeps the list open, by owner decision.
- The release workflow publishes the crates, through trusted publishing, which the owner set up on crates.io in place of publishing from their machine
  (`S890`, [ADR-0114](adr/0114-crates-are-published-by-the-release-workflow.md)). A new crate needs the owner's approval from now on, by owner decision.
- Every subcommand of `agent`, `job`, and `context` answers `--help` and `-h` with a page of its own (`S891`), as the owner asked after a
  model ran `agent start --help` and was refused. A plugin gives its own with [`CommandSpec::with_subcommand`](tech/plugin-system.md).
- `worktree_remove` hooks run outside a session too, for `servo worktree rm` and when a session is deleted (`F174`). A handler there gets
  no `session_id` ([ADR-0113](adr/0113-a-configured-hook-can-run-without-a-session.md)). The owner approved the line that `/sessions` shows when a hook keeps a worktree.
- [Trust covers whole skills](tech/config.md) (`F177`, [ADR-0105](adr/0105-trust-covers-whole-skills.md)): changing a script or a
  reference of a project's skill asks for trust again, as changing its `SKILL.md` did.
- The [browser canvas](tech/browser.md) is a part of the Mac app only, by owner decision
  ([ADR-0112](adr/0112-the-browser-is-a-part-of-the-mac-app.md)): no plugin or crate, nothing in the terminal, and no Linux
  version (`F167` and `S756` are dropped). Only sessions that were started or resumed in the app have the `browser` command.
- New standing rules, by owner decision. Anything may break until 1.0, and semver holds from then on
  ([versioning](tech/quality.md)). Contracts no longer need the owner's review. Interface changes to the terminal, the Mac app, or the
  web interface do, with an approved mock when they are large.
- Two names for two things, as the owner set them: [harness plugins](tech/plugin-system.md) extend Servo, and
  [Agent Plugins](tech/agent-plugins.md) are the ones made for coding agents, which the spec called plugin packages.
- [`servo update`](tech/distribution.md#servo-update), the [daily check](tech/distribution.md#the-daily-check) with `update.check`, and
  [`servo uninstall`](tech/distribution.md#servo-uninstall) exist (`F76`, `F173`). Uninstall warns of open sessions and stops them after a
  yes, as the owner chose over refusing. It leaves exported sessions, which it cannot tell from the owner's files.
- The owner raised the limit of a [release archive](tech/distribution.md) from 20 to 30 MiB, and release binaries are built for size,
  since 0.18.1 was over the old limit and did not build on a Mac in 10 minutes. The owner allowed those build jobs 15 minutes.
- An agent's session that somebody opens directly is held to the permissions above it, and a running agent's sandbox follows a
  changed file entry from its next command, as the owner asked ([permissions](tech/permissions.md#questions-from-agents)).
- A bare `http` or `https` address in a reply is a [link](DESIGN.md) too, not only a Markdown link (`S615`).
- The [performance targets of forks](tech/fork-worktrees.md#performance-targets) are measured in a release build with
  `scripts/fork-bench.py`. A fork and a `take` are about 45% faster on macOS, and start fewer programs. The owner set new targets from what was measured there, and all three are met, which completes `F8`.
- `session.storage.over_limit` can be `delete`: whole sessions go when trimming is not enough, except those that
  hold work ([storage](tech/storage.md#everything-else), `S443`). `TrimRequest` and `TrimReport` name them, so a surface deletes only what the owner saw.
- [Memory](tech/storage.md#memory) holds the conversation and not the rest of the log (`S569`, which completes `F135`): old events are read from the disk, a
  conversation is held once, attachments go with their turn, and the terminal lets go of rows far from the screen. A log can be of any length.
- The owner dropped editing what the model sees from `/inspect` (`S332`, `S333`), and with it the same in the Mac app's
  inspector (`S875`). `/inspect` stays read-only. The model's own [`context` command](tech/plugin-system.md#context-command) and compaction
  are unchanged.
- Delivered [`/usage`](tech/visibility.md#usage) (`S330`), which completes `F26`. The owner approved a mock that goes further than the design of
  2026-12-24: agents count in this session, and there are a project, days, and periods. Over many sessions a missing price
  gives `At least`, where `/cost` gives `Unknown`.
- The last performance targets are measured, which completes `F64`: a bash call, a hosted command, and a streamed reply are
  [inside them](tech/quality.md#commands-and-streamed-replies) on macOS. The base prompt is held to its budget for the published binary, and
  counts from four tokenizers show that the estimate needs no correction for it. An idle terminal with its session is 1MB over its target.
- Placeholder plugin crates hold the crates.io names for the planned [canvas](tech/canvases.md), [GitHub](tech/github.md),
  and [web](tech/web.md) plugins, and for memory and reflection, which the owner wants later and which have no spec yet.
- Every acceptance criterion now names the offline tests that prove it, in [acceptance tests](product/acceptance-tests.md), and
  `task spec:lint` fails when one has none (`F61`). Seven behaviors had no test and got one. The `#` references wait for `F95`.
- A command that is stopped takes what it started with it. Its background programs ignored the interrupt and kept running when
  `bash` exited before the grace period ended, which one of the new tests showed ([shell](tech/agent-loop.md)).
- A request whose connection drops before the response begins is [retried](tech/providers.md). It ended the turn, which another
  of the new tests showed.
- Two lines of the [requirements](product/requirements.md) follow what shipped: a command block never names the file its output was
  saved to, and a session whose log cannot be written ends and says how to resume it.
- A pull request runs the tests of the crates it changes and of their dependents, in a CI job for each group of crates
  ([what a pull request runs](tech/quality.md#what-a-pull-request-runs)). The end-to-end programs are built once for all parts. `main`
  and release branches still run everything, as the owner asked.
- A provider's replies and error bodies have [size limits](tech/providers.md), a provider on this machine takes no proxy, and
  `SERVO_BASE_URL` and `SERVO_API_KEY_ENV` apply only to the provider of the owner's own default model, as the owner approved.
- `worktree.root` is user-only, as the owner approved, and Servo goes through no link below it or in the checkout to
  make a worktree. An agent works in the folder of its worktree that matches its parent's, and has the run's hooks
  ([subagents](tech/subagents.md#worktrees)). Committing what an agent left has a time limit of its own.
- The owner approved what the [Mac app](tech/mac-app.md) and [`servo rpc`](tech/rpc.md) had proposed, but not that pull requests need `gh`.
  An edit in an app keeps a project's trust when nothing else changed ([ADR-0109](adr/0109-an-edit-in-an-app-keeps-trust.md)).
- In its place, as the owner asked and approved: an optional step of the first start that [signs in to GitHub](tech/github.md#signing-in), read-only and
  kept in the keychain, with a settings page. The owner chose a GitHub App that can only read over an OAuth app ([ADR-0110](adr/0110-servo-signs-in-to-github.md), `S882`, `S883`).

## 2026-12-26

- [Wakes](tech/wakes.md) are delivered (`F187`): one `wake` command for jobs and agents, a job's end told once, `job start --wake`
  and `--exclude`, and `wake --within` and `--on-output`. `job wake` and `agent wake` name the line to run in their place.
- Designed [wakes](tech/wakes.md) (`F187`, [ADR-0111](adr/0111-waiting-is-a-command-of-its-own.md)) after a session was woken three
  times for nothing. The owner approved one `wake` command in place of `job wake` and `agent wake`, with `--within` and
  `--on-output`, and `job start` with `--wake` and `--exclude`. The two faults behind it come first (`S884`, `S885`). A review against
  the code changed how agents' answers wait and who has the command. The owner then approved the SDK names and the two new wake triggers, and
  renamed the planned `workflow wake` to [`workflow progress`](tech/workflows.md#looking-in-on-a-run), so that `wake` means one thing.
- The owner ran Copilot Fusion on a real account and asked for `Fusion used <model>` on the [row that closes a turn](DESIGN.md),
  from the new `served.routed`, the strategy and the models it picked as notices outside the thinking, and for [names](tech/config.md#display-names) of Copilot and its models (`F185`).
- Servo has its own [icon](tech/docs-site.md), a cog with three spokes and nine teeth that the owner chose, in place of the
  Lucide `cog`. The master SVGs are in `docs/brand/`.
- The owner chose what the [Mac app](tech/mac-app.md) has in its first release: everything the terminal does with a session, voice
  and a read-only inspector included, with sessions grouped by workspace, a file tree, search over everything, and a settings
  window. Proposed for it, and waiting for the owner: `files.*`, `workspaces.*`, `inspect.*`, and `voice.*` in
  [`servo rpc`](tech/rpc.md), [lines of a file](tech/terminal-attachments.md#lines-of-a-file) with a message, and how a chat becomes a
  project. The owner chose that a chat works in a folder of its own ([ADR-0108](adr/0108-a-chat-is-a-session-in-a-folder-of-its-own.md)).
- The owner decided for the [Mac app's settings](tech/mac-app.md#settings) that providers are global, and that a project has defaults of
  its own in `.servo.json`, in the first release. After their review of the canvas a session's row has its pull request at the left and its status at
  the right, Markdown is drawn in full, and color is on icons and states only. Proposed for it: `workspaces.create`,
  `workspaces.pulls`, `scope` in `config.set`, `model.effort`, and `mermaid` drawn by its own library (`S879`).
- Proposed for the [Mac app](tech/mac-app.md#outside-the-window), with the canvas: where a notification keeps its answers, the three
  looks and the menu of the menu bar item, the quick window's list and its shortcut, and the steps of the first start. A
  project cannot set the backup model, which stays the owner's.
- The owner reviewed the [Mac app's canvas](tech/mac-app.md) again: each workspace has a settings page of its own below the
  others, skills and plugins are apart, permission modes say what they do, the context goes from green to red, and sessions can be filtered by
  pull request. It also takes over the terminal's new prompts, turn summary, `/cost`, `/undo`, and `/btw`. Proposed for it, and
  waiting for the owner: [`agents.*`](tech/rpc.md#about-agents) with a page that writes `~/.servo/agents/`, and `budget.set`.
- The owner reviewed the [Mac app's canvas](tech/mac-app.md#the-sidebar) once more: filters take several choices, `Show` adds the
  repository and the branch to a row, a session's ID can be copied, back and forward go through what the window showed, there is no sidebar before the first
  session, and a project's agents, skills, and MCP servers are on its workspace's page only. Proposed for it: `scope` in
  [`agents.write`](tech/rpc.md#about-agents), so that this page can also write the project's agents.
- The owner asked for [a card about a session](tech/mac-app.md#a-card-about-a-session) under the pointer in the Mac app, with what it does, its
  branch, pull request, changes, cost, and context. Sessions can also be sorted by the state of their pull request, a message shows its images
  above its text, and the panel's tabs have icons. Proposed for the card: [`sessions.card`](tech/rpc.md#about-sessions).
- Proposed for the [Mac app](tech/mac-app.md#forks), with the canvas: dialogs for forking with a choice of files and bringing a
  fork's changes over, for exporting and deleting a session, archiving with an undo, a [storage](tech/mac-app.md#storage) page, and a
  window for [what is new](tech/mac-app.md#what-is-new). They need `sessions.fork`, `sessions.take`, `sessions.export`, and `changelog` in
  [`servo rpc`](tech/rpc.md).
- A session can be deleted for good (`S283`, [session library](tech/session-library.md#deleting)) with `servo session rm`,
  `/sessions rm`, and `Delete` in the list of `Ctrl+K`, which completes the session library (`F23`). Decided while building it:
  what changed since the question is asked about again, and a worktree stays while a `worktree_remove` hook is configured.
- A session can be exported and archived (`S60`, `S61`, [session library](tech/session-library.md#exporting)), from the shell, with
  `/sessions export|archive|unarchive`, and from the list of `Ctrl+K` in `/sessions`, which keeps a session's files too. Decided
  while building it: an export takes secrets out again, so one that was learned after the session ran is not in it.
- `Ctrl+R` lists the prompts typed before, in any session, to put one in the prompt field (`S580`,
  [session library](tech/session-library.md#recalling-a-prompt)). In vim's NORMAL mode it stays redo.
- Searching is built, the first part of the [session library](tech/session-library.md#finding-a-session) (`S284`): `servo session
  search`, and `/` or `/sessions search` in the [sessions screen](tech/sessions-screen.md), which opens a session at the match. The
  owner approved a mock of all of the library's screens, with the shapes it adds to `SessionLibrary` and what `--json` prints.
- `servo session search` is built, the first part of the [session library](tech/session-library.md#finding-a-session) (`S284`).
  Searching in `/sessions` waits for the owner's review of a mock.
- [GitHub Copilot](tech/copilot.md) is a provider (`F185`, [ADR-0106](adr/0106-github-copilot-through-its-own-runtime.md)), Copilot
  Fusion included, through the Copilot CLI that the user installed. `usage.charged_nano_usd` is the cost where a provider
  states one. Fusion itself has not run yet: `S857` waits for an account with credits left. The owner chose GitHub's Rust
  SDK over a client written by hand. It makes `serde_json` keep key order in the whole build, so request bodies, settings, and
  the hashes of MCP approvals are now [sorted explicitly](tech/providers.md).
- `Ctrl+N` in the [sessions screen](tech/sessions-screen.md#starting-a-session) starts a session in the background, in this folder
  or another, and `tui.start` has plain `servo` open the screen (`S584`), which finishes `F139`. Decided while building it: `-c` and
  `--simple` carry over, a command is no task, and a session that was given a worktree has its repository as the folder.
- The [system prompt](tech/agent-loop.md#system-prompt) closes with what a reply may be written in, GFM markdown with
  `mermaid`, in place of asking for a summary. The owner wants structure rather than paragraphs.
- The main view of the terminal is a [column](DESIGN.md#layout) of at most 120 cells with a margin (`F186`), from a mock that the
  owner approved over four rounds. The [title line and the status line](tech/title-and-status-rows.md) are templates or a
  program of the owner's (`F155`, [ADR-0107](adr/0107-lines-are-templates.md)), which replaces the component names approved on
  2026-12-24 and never built. Models are called by a [display name](tech/config.md#display-names), what needs the person has the
  [attention line](DESIGN.md#the-attention-line), a running thought takes one row, a turn closes with how long it took, and an
  empty conversation has a [tip](DESIGN.md#tips). The title line shows the cost, a turn closes with its own and with the
  lines it changed (`S552`, which completes `F125`), and the `/btw` sidebar stands beside the conversation on a wide
  terminal. The reply preview and the token counts leave the two lines.
- `/system-prompt` is removed, which the owner asked for. The prompt is the system prompt's step in
  [`/inspect`](tech/surfaces.md), and `servo session inspect --system-prompt` still prints the sizes of its parts.
- Reviewed [automations](tech/automations.md) (`F100`) against what has shipped since. The owner approved that one can use the permission mode
  `auto` when its file says so ([ADR-0104](adr/0104-an-automation-can-use-auto.md)), and that a fix which fails its checks goes back to its session
  for two more tries. A run that waits no longer hides the owner's own work, dispatch asks the summarizer, and the spec says where each part lives.
- The owner approved the [names in the SDK](tech/automations.md#names-in-the-sdk) that automations need: `RunHost`, `ReadScope`, and `RunTerms` with a
  message. In an automation's file, `on_ask` replaces `when_asked` and `wait_for`, as `servo run --on-ask` and `session.on_ask_detached` name it.
- Parked plugins that run as separate programs, with their Python and TypeScript SDKs (`F53`, `F82`, `F83`, `F85`), until there is a
  [use that needs them](ROADMAP.md#deferred). Servo will take plugin packages in the Agent Plugins format and in Claude Code's (`F183`)
  instead. `M19` is now packages and editors.
- Designed [plugin packages](tech/agent-plugins.md) (`F183`, [ADR-0103](adr/0103-packages-in-the-formats-of-other-agents.md)), approved by the
  owner: how they are installed, pinned, approved, updated after a delay, and run. After a review the owner also approved that
  each variable of the environment is granted on its own, and that a package's MCP servers start in its folder and not in the project.
- Designed [hooks that steer the model](adr/0102-hooks-that-steer-the-model.md) (`F184`), which such packages expect. The owner approved
  the contract: `context` for the model to read, a `pre_turn_end` event that can keep a turn going, and `tool_input` at `tool_after`.
- The owner approved the contracts of [agent mentions](tech/agent-mentions.md#contracts) (`F178`): a `direct` call, an `agent.directed`
  record, and one [`NameSource`](tech/plugin-system.md#other-contribution-traits) for `@agent` and `#123`, which replaces the planned
  `ReferenceSource` of `F95`. A mock of the prompt field is still to be reviewed.
- Designed [trust that covers whole skills](adr/0105-trust-covers-whole-skills.md) (`F177`), approved by the owner: every file of a skill in a
  `skills` folder, and not only three named folders of it.
- Dropped the local model provider plugin (`F98`). [Presets](tech/provider-setup.md#local) for Ollama, LM Studio, and
  llama.cpp cover it, over the APIs that core already speaks.
- Alternate providers (`F9`) are delivered. One session goes through all five APIs in a test, and every request comes out of
  its log again byte for byte ([provider APIs](tech/provider-apis.md#testing), `S25`).
- Dropped session preferences (`F94`, `S301`, `S302`) and its design, by owner decision: the reworked commands,
  such as the `/model` picker, cover the need. `M11` no longer requires it.
- [`/fork take`](tech/fork-worktrees.md#the-pages) shows what is new in a fork, line by line, and takes it with `t`, also
  from a fork that is open in another process, through `session.take`. `/fork` asks on a page which files a fork starts
  with. This finishes `S564`. The owner approved the mock and the SDK names. `F8` keeps `S840`, its performance targets.
- [`servo session take <id>`](tech/fork-worktrees.md#bringing-work-back) brings a closed fork's changes into its source's
  checkout, uncommitted, and `--undo` reverses it (first part of `S564`). `fork.taken` and `fork.untaken` record it, a
  session holds `turn.lock` while a turn runs, and the source's model is told with the owner's next message.
- [A fork can start from the files of an earlier turn](tech/fork-worktrees.md#which-files-it-starts-with) (`S563`):
  `/fork` asks when they changed, and `--files turn|now` answers. The `worktree` plugin records each turn's files in the
  session's folder, `worktree.snapshots` of them, and `snapshots` can be [trimmed](tech/storage.md). `SessionCtx::spawn`
  is new, for a plugin that starts a process in the session's sandbox. The oldest records go when the session reaches
  its [storage limit](tech/storage.md#while-a-session-is-open).
- [A fork's worktree that was never used goes when its session closes](tech/fork-worktrees.md#cleanup), and a resume
  makes a missing one again at the same path (`S22`).
- [A fork gets a worktree and branch of its own](tech/fork-worktrees.md), with the files as they are now, and its
  model is told (`S21`). `/fork` and `servo session fork` take `--here`, and a `bash` call can no longer fork a session.
  `session.moved` has an optional `fork`, so a resume tells the model the same words.
- [`/cost`](tech/visibility.md#cost) shows what the session and its agents spent, by agent, by message, and by model,
  with the limits, what the money went on, and what the cache saved (`S74`). The owner approved its mock.
  Added while building it: a report names its sessions and messages and splits each cost by part,
  `/inspect cost [id]` opens on `Cost & time`, and `servo plugin list` has the spending sources.
- [`/diff`](tech/visibility.md#comments) takes comments on lines and puts them in the prompt, opens a file at a line in the
  editor, and shows the command that changed a file in `/inspect` (`S551`). `ChangeSet` has the folder its files are in, and
  `/inspect` takes the id of a call.
- [Backup models](tech/provider-setup.md#backup-models) are delivered (`F127`): a turn goes on with another model when a
  provider is down, for agents, summaries, and the reviewer of [auto mode](tech/auto-permissions.md) too. Settled while
  building: the main model is tried first when the backup fails, and `model.changed` has no reason `resume`.
- `/btw` answers in a [sidebar](DESIGN.md#aside-sidebar) (`F181`): `Esc` closes it without stopping the question,
  `/btw` with nothing after it opens the last one again, and an answer can be copied or put in the prompt
  ([ADR-0100](adr/0100-a-side-question-outlives-its-sidebar.md)). The owner approved it as a mock.
- `/plugin` and `/config` open pages (`S863`, [surfaces](tech/surfaces.md), [settings](tech/config.md#editing-from-a-session)),
  as the owner approved from a mock. What they change applies at once ([ADR-0101](adr/0101-a-change-made-in-a-session-applies-at-once.md),
  amending ADR-0023). The binary now holds the generated config schema, because the settings are listed from it.
- `/undo` shows the files a restore changes and their lines before it asks
  ([checkpoints](tech/plugin-system.md#checkpoints-plugin)), and `/worktree` is a page of the worktrees
  ([worktree commands](tech/surfaces.md#worktree-commands)) (`S836`). The owner approved both as mocks, and three
  additions to a page's parts: line counts on a heading, a changed file, and changed lines ([design](DESIGN.md#a-page-to-look-through)).
- `/agents` and `/jobs` are pages to look through (`S858`, `S838`, [subagents](tech/subagents.md#the-owners-side),
  [plugin system](tech/plugin-system.md)). The owner approved the mock: agents are only in `/agents`, one at work has a
  purple diamond, definitions can be started from the list, and stopping asks with keeping it first.
- `/mcp` opens a page of servers, what each offers, and what each needs, and adds one in steps. Prompts are slash commands and
  resources go in a message with `@` ([MCP](tech/mcp.md#prompts-and-resources), `S831` to `S834`). The owner approved the
  mock, the SDK shapes, and three choices: a change made on the page keeps a project trusted, what servers offer is kept
  between sessions without its contents, and a resource is sent as a `<resource>` block. `ReferenceSource` is built in a
  general shape, for `#` references later ([plugin system](tech/plugin-system.md#other-contribution-traits)).
- Changing config from a screen applies without `/reload` (`S830`): `SessionDriver::apply_config`, `apply` on the
  [wire](tech/protocols.md), and permissions from the next command even during a turn ([plugin system](tech/plugin-system.md#session-api)).
- The owner chooses the permission reviewer with `r` on Auto in `/permissions`, or with `servo provider add --reviewer`, and
  is told who receives the commands first (`F179`, [auto permissions](tech/auto-permissions.md#choosing-the-reviewer)). They approved
  the mock with Jev 1.16 as the one offered, and the SDK's `ProviderAdmin::reviewers`.
- A held-back command [names what the reviewer is surest of](tech/auto-permissions.md#when-a-command-is-flagged), not the first
  kind of harm in the list: a forced push read as losing work at 49% while rewriting history stood at 97%.
- The `typesafe` preset, Jev's price, and Jev over `systemone` behind OpenRouter and OpenCode are built (`S820` and part of
  `S819`, [auto permissions](tech/auto-permissions.md#systemone)). TypeSafe calls its versions `jev-1.13.0` and so on, not
  `jev-1.13`.
- `/permissions` is a page where the owner changes the mode and their rules and checks a command, and `/sandbox` opens
  its last part (`S837`, [permissions](tech/permissions.md#modes)). `check_permissions` joins the session API and the
  [wire](tech/protocols.md), and reviews and reruns say when they were.
- A slash command can keep a page up and act on it: actions on rows, questions on the page, and a page that changes
  under the person (`S835`, [plugin system](tech/plugin-system.md#a-page-that-can-be-acted-on),
  [design](DESIGN.md#acting-on-a-page)). The owner approved the types, which replace those
  editing from /inspect had planned.
- A request that differs from the log [stores only the messages that differ](tech/storage.md#writing-less), and restore
  points are packed when a session ends (`S568`, now done). `git repack -l` was not used: it would leave out what the checkout
  has too, which the checkout may delete.
- `task test:e2e` builds the workspace twice, not four times: `servo` alone with its published features, then the suite with
  `servo-fixture` and the MCP fixture ([quality](tech/quality.md#testing-strategy)).
- `Ctrl+N` in the [sessions screen](tech/sessions-screen.md#starting-a-session) starts a session in the background, in this folder
  or another, and `tui.start` has plain `servo` open the screen (`S584`), which finishes `F139`. Decided while building it: `-c` and
  `--simple` carry over, a command is no task, and a session that was given a worktree has its repository as the folder.
- kitty and Ghostty [draw the images](tech/terminal-attachments.md#an-image-in-the-transcript) that a message carried under
  their rows (`S841`), which the owner asked for. Every other terminal shows the row alone, as before.
- An image, a PDF, or a recording [attaches from the terminal](tech/terminal-attachments.md) with `Ctrl+V`, a pasted
  path, or an `@` mention (`S229`), and the queue lists each message with its files. `attachment.release` lets go of an
  uploaded file, and `queue.changed` says the kind, size, and hash of each. A message of files alone has no text part.
- A model switch that leaves earlier thinking out commits one `session.warning` with code
  `thinking_omitted` naming the model switched to, and stays quiet when the new model takes all
  of it or there is none; a resume on another model says the same (`S554`).
  [Provider APIs](tech/provider-apis.md) owns the rule.
- The [temporary folder](tech/storage.md#writing-less) of a session is emptied when the session ends, with those of its agents,
  and by the daily pass after a crash. The diagnostic log keeps at most 50 MiB, and the record of refused connections 10 MiB
  (part of `S568`).
- An open session stays under `session.storage.session_limit`, 1 GiB, and stops writing extras while the disk has under 1 GiB
  free ([storage](tech/storage.md#while-a-session-is-open), part of `S568`). The owner approved `SessionCtx::storage()`, which
  a plugin asks before it writes more. Decided while building it: a kept session drops nothing and stops at its limit, job logs
  go on when the disk is nearly full, a warning says so in place of the status row, and a file that was over
  `checkpoints.max_file_size` stays out until it is gone. `checkpoints.max_history` and `max_file_size` are user-only.
- [`/keybinds`](tech/surfaces.md#tui-keymap) opens with the keyboard on its list, searches after `/`, and groups its rows by
  context, as the owner approved for the sessions screen. `/effort`, `/branch` and `/fork` complete their arguments (`S821`),
  which the owner chose over pickers, and an [argument list](DESIGN.md#completion-list) opens at the space.
- `/help` alone opens a [screen](tech/surfaces.md#help-screen) (`F180`): commands by topic, the owner's agents and
  skills, and a search. The owner approved its mock, `HelpTopic`, and `SlashCommand::help_section`.
- [`/diff`](tech/visibility.md#diff) shows what the last turn, the session, the branch, and an agent's own worktree
  changed, and which command changed each file (`S80`). The owner approved a mock that changes the earlier design:
  files beside their changes, arrows and `Ctrl+R` for keys, and a tint on changed lines, which `tui.diff_tint` turns off.
  [The Two Fill Rule](DESIGN.md#named-rules) allows that fill. `TurnEnd` has a typed hook, and a checkpoint keeps the
  prompt of its turn again: the start of the turn used to clear it.
- `/changelog` is a page of every release with a search through all of them (`S823`, [surfaces](tech/surfaces.md)).
  The owner approved a bold headline at the start of each new changelog entry, and `PagePart::Markdown` for the pages
  of any plugin. The build embeds `CHANGELOG.md` itself, so a release no longer writes `cli/changelog/<version>.md`.
- `/inspect` shows every step of a session and its agents, with search, cost and time, permissions, what the
  model was sent, and records laid out (`S818`, [surfaces](tech/surfaces.md), [page](DESIGN.md#a-page-to-look-through)).
  The owner kept the text of Servo's own requests out of the log. Editing from it keeps its keys
  and marks the steps of a reply together. It also shows each permission review with what the reviewer was sent, which is
  now [kept with the session](tech/auto-permissions.md#records), and why a command ran without a question, which
  `tool.started` records as `allowed`.
- The owner approved how `/inspect` shows a compaction: one step with the summary, what it replaced, and its cost,
  and the replaced steps dimmed. `/compact` now logs why it failed, through the new `SessionOps::log_warning`
  ([surfaces](tech/surfaces.md), [compaction](tech/plugin-system.md)).
- The owner approved five more things in `/inspect`: turns that ended early, what Servo added to a message, hooks
  and blocked hosts, what a script called, and dropped messages and thinking ([surfaces](tech/surfaces.md),
  [page](DESIGN.md#a-page-to-look-through)). They chose not to log `/undo`.
- The owner approved how the [sessions screen](tech/sessions-screen.md) is built: a lighter layout, a `SessionLibrary` for
  surfaces, and `ended.json` and `seen` in a session's folder, so that finished work stays listed after its process is gone.
  The list and switching are built (`S581`, `S582`). `tui.start` moved to the part that starts sessions (`S584`).
  The list has the keyboard when it opens, and `/` begins a search.
- `→` in the [sessions screen](tech/sessions-screen.md#preview) shows a session in place of the list (`S583`), and a message or an
  answer goes to it from there. It connects as soon as it opens, without waiting for the selection to rest.
- CI builds its tests without debug info, and runs `macOS` in two parts under the same required name, because the job had
  reached its cap of ten minutes ([CI job durations](tech/quality.md)).
- The values of five provider headers that never authenticate, such as `x-opencode-session`, are no longer treated as
  secrets ([redaction](tech/quality.md)). One that matched a folder's name hid it in replies and in the system prompt.
- Provider management is delivered (`F103`, [provider setup](tech/provider-setup.md)): a guided setup on the first
  start and with `/provider add`, `servo provider add|ls|show|rm`, `/provider`, and a `/model` picker over every
  configured provider. The owner approved the picker as a mock, and decided that an entry with a built-in
  provider's URL and no `api` gets that provider's [defaults](tech/provider-setup.md#defaults-by-provider), which settles
  the open questions of `S798`.
- xAI's URL in the approved presets was wrong, and is `https://api.x.ai/v1`. Z.ai's two plans are two choices, and so are OpenCode's
  (`opencode-go`), which the first try with real providers asked for.
- The lists of `/model` and of provider setup open with the keyboard on the list, and `/` starts a search
  ([provider setup](tech/provider-setup.md#choosing-a-model)). The owner asked for it after trying them, as in the sessions list.
- What `F103` was to do for the reviewer of [auto mode](tech/auto-permissions.md#systemone) is a feature of its own (`F179`).
  Decision models are left out of `/model`, also where `api_by_model` puts one behind a gateway.
- [Notifications](tech/visibility.md#notifications) are delivered (`F154`): a terminal that is not in front tells its owner
  that the session needs them, failed, or is done, with its own notification or the bell. The
  [system notification](tech/detached-sessions.md#while-nobody-is-attached) follows `on` and `min_work_s` too.
- A command refused by a first flag of `auto` adds nothing to the terminal's transcript
  ([auto permissions](tech/auto-permissions.md#when-a-command-is-flagged)). The owner tried the mode with a real
  model and found the line to be noise. They also approved that `servo permissions check` answers `review`.
- A second `Ctrl+C` always [leaves the opening](tech/surfaces.md#terminal-opening), and a trust check that failed is
  handed to the session's process instead of being made again there, which ran into its 10 second limit.
- Drafted [agent mentions](tech/agent-mentions.md) (`F178`). The owner approved the behavior: a line goes straight to an
  agent only when it starts with that mention and names no other agent, and the main session handles the rest.
  Agent mentions are purple and file mentions stay blue. The contracts and a mock are still to be reviewed.

## 2026-12-25

- Built the workflow, check script, and skill steps that put [binaries in a release](tech/distribution.md#how-a-release-is-made) (`S201`).
  The owner approved building all four targets on release branches too, so a fault shows before the tag, and chose to prove
  the whole order on a release candidate first. Release binaries are built without LTO, by owner decision. `S201` stays open until one has run.
- Built the [install script](tech/distribution.md#the-install-script) (`S711`), and the site and the install page lead with
  it. A release candidate no longer deploys the site, which would offer the script before a release has files. The README offers it, and Cargo as the other way.
- The permission mode `auto` is built (`F124`, [auto permissions](tech/auto-permissions.md)), and
  [ADR-0064](adr/0064-auto-refuses-first.md) is accepted. The owner approved its config, events, and SDK
  names. The `Decider` is passed to each review, `permission.reviewed` holds a list of `req_ids`, and
  `servo permissions check` answers `review`. The `typesafe` preset waits for `F103`, and a backup reviewer for
  `F127`. The event schema is version 9, and the [session protocol](tech/protocols.md#session-connection) is 2, because `auto` is a new
  value of a field.
- The first restore point since the owner's latest message is kept beside the `checkpoints.max_history` newest,
  and only the owner's config may set that number (part of `S561`,
  [ADR-0064](adr/0064-auto-refuses-first.md)). A project file that sets it is now refused
  ([checkpoints](tech/plugin-system.md#checkpoints-plugin)).
- Drafted [GitHub references](tech/github.md) (`F95`, [ADR-0099](adr/0099-github-references-resolve-through-gh.md)). The owner approved a removable
  `github` plugin, active only in a trusted project, whose references
  the session resolves when the turn starts, as it reads `@` files, through the owner's `gh` login into a bounded `<github-reference>` block treated as data, with a cached completion list that ranks open issues and PRs
  first, the project-only `github.repo` and user-only `github.include_body` settings, a `ReferenceSource` SDK contribution,
  and a `ProjectOnly` narrowing check. `F95` moves ahead of `F59`.
- Servo reads effort levels and input kinds from the models.dev catalog, reads an endpoint's own model
  list, and names who says each fact (`F126`, [ADR-0053](adr/0053-discover-models-and-capabilities.md),
  now accepted). `servo provider test <name> [--probe]` is the first `servo provider` command
  ([provider setup](tech/provider-setup.md#from-a-script)); setup and the model picker stay in `F103`.
- Stored sessions stay under a limit by losing old checkpoints, saved output, and job logs
  ([storage](tech/storage.md#order-of-work), `F135`). The daily pass, the settings, `servo storage`, `/storage`,
  `servo session keep`, and `/sessions keep` are built. The owner decided that core does it and a plugin only lists its files (`Manifest::with_extras`), that the
  action words go under `/sessions`, and two changes for [workflows](tech/workflows.md#past-runs): files of finished runs can be
  trimmed, and an open session's limit counts what its agents save.
- Planned: built-in providers bring a preferred API, `messages` for Anthropic, and a default prompt
  caching strategy (`S798`, [provider setup](tech/provider-setup.md#defaults-by-provider)). The strategy is open.
- A forced `tool_choice` is refused for a Claude model that rejects one (`S797`,
  [provider APIs](tech/provider-apis.md#request-settings)), checked against Anthropic's documentation.
- A provider's error states its kind (`S796`), so the log tells `rate_limit`, `overloaded`, `server`,
  `invalid_key`, and `invalid_request` apart ([provider APIs](tech/provider-apis.md#errors)). The table there
  no longer has a spend limit or a too-long input for `generate_content`, which Google does not tell apart.
- The owner kept `agent run`, and the [`agent` command's](tech/subagents.md#the-agent-command) summary and help now prefer
  `start` over it for most uses. `run` is for piping the answer into another command.
- The dark `dark` TUI theme moved to a `#17151c` page, `#231f29` band, and `#2f293a`
  selected fill, and the docs dark surfaces moved with it ([TUI design](DESIGN.md#themes)).
- `--allow` and `--deny` of a [detached run](tech/detached-sessions.md#servo-run---detach) end with the run, and a run with one
  of them or `--agent` does not log `--approve always`. A locale with another character set than the
  [permission check](tech/permissions.md) reads is unreadable there, and no [named shell](tech/named-shells.md) keeps it.
- [Detached sessions](tech/detached-sessions.md) are delivered: every session of a terminal runs in a process of its own.
  [ADR-0062](adr/0062-a-session-has-its-own-host.md) is accepted, the spec names the tests of each area, and the
  [sessions screen](tech/sessions-screen.md) keeps unsent text coming back. Outliving a Linux logout is a new slice of `F160`.
- [`servo run --detach`](tech/detached-sessions.md#servo-run---detach) leaves a run to a process of its own, and `--name` names
  the session of any run. The log has the run from `run.started` to `run.ended`, so a crash keeps its terms and `wait` needs
  nothing else. This is the first command that ships and starts such a process. `--on-ask wait` is still to come.
- A command that opens another session [leaves the one on screen](tech/detached-sessions.md#leaving-and-coming-back) as
  `/detach` does when that one has a process of its own, and the new one says what goes on there. `/fork` works during a
  turn there. A host waits for a slash command that is still at work after its session [ended](tech/detached-sessions.md#when-a-host-ends).
- A message whose own turn is stopped while it waits for the provider's key, or that a hook refuses, returns to the
  [prompt](tech/surfaces.md#messages-that-wait) with the ones behind it. The files of an edited message return with
  its words. The words of one that is on its way to the prompt when the terminal quits go to the input history.
- [`servo session send`](tech/detached-sessions.md#sending-from-a-script) gives a running or saved session a message, and
  [`servo session wait`](tech/detached-sessions.md#waiting-from-a-script) waits until one is finished and exits as a run would.
  `--from NAME`, on `servo run` too, marks text from somewhere else: an `outside.message`, a kind of its own that is never the
  owner speaking. The owner approved the commands, their output, and the event.
- A person [leaves a session](tech/detached-sessions.md#leaving-and-coming-back) that has a process of its own with
  `/detach`, or with the new first row of the `/quit` question, and `session.on_disconnect` says what a lost terminal
  does. That process [ends by itself](tech/detached-sessions.md#when-a-host-ends) when nobody needs it, and in order at a
  signal. The program that ships starts no such process yet.
- The dock of the terminal shows the session's own [messages that wait](tech/surfaces.md#messages-that-wait), those of other
  terminals and those that were never sent included. `edit_first_queued`, `edit_last_queued`, and `clear_queue` open and drop
  them, and `send` has [`front`](tech/protocols.md#session-connection) for a client that puts one back. The owner approved the keys and the field.
- The terminal shows a session [from its newest messages back](tech/surfaces.md#a-long-session), and loads older ones as
  the person scrolls up to them, so joining one takes as long at 10,000 messages as at 100. `/copy` and `/new` read no more
  of it than they need.
- [`servo session ls`](tech/detached-sessions.md#leaving-and-coming-back) says what each running session does, `servo session
  stop` ends them, and `servo session resume` joins one that runs. A start says in a line what else runs. The program that ships
  starts no session in a process of its own yet, so these find none there. Whoever connects to a session
  [makes sure of its process](tech/detached-sessions.md#security) first.
- A session that gets a worktree with its first message [moves inside its host](tech/detached-sessions.md#finding-and-starting-a-host),
  and every terminal goes along. [`place`](tech/protocols.md#where-a-session-goes-on) asks for it, and is approved. Moving
  is a switch to another session that the same process serves, so no connection has to outlive the session it is of. In one
  process too, the name and the messages that wait now go along.
- Commands reach the SSH agent and the screen of the [terminal that attached last](tech/detached-sessions.md#the-environment)
  and is still there. `hello` has an `env` for five variables, which is approved, and only a surface sends it.
- No command can read or write a [lock file](tech/executors.md#macos-containment) of Servo's, the lock of its own session
  included. `flock` needs a file that is only open for reading, so a command could hold one and have Servo wait forever. Every
  wait for a lock now has a [limit](tech/quality.md#failure-modes) and an error that names the lock, and `servo run`,
  `servo secret`, and `servo mcp` say on stderr that they [wait for the keychain](tech/plugin-system.md).
- The session reads the [files and skills a message names](tech/sessions.md#names-in-a-message), in place of the
  terminal, so a surface over a connection sends the same. Whoever sends a message marks where a person typed a
  name (`Input::expand`, `expand` in `send` and `steer`), and `complete` finishes one. The owner approved both,
  and that a message which waits is read when its turn starts, by when a file can have changed.
- A lock on a [copy of the program](tech/detached-sessions.md#versions-and-updates) is on a file in `~/.servo/run/programs/`. A
  sandboxed command can read the copies, so on them it could take the lock itself and block every later start. A copy has mode
  `0500`, and every wait for a lock has a limit.
- A [question from an agent](tech/permissions.md#questions-from-agents) shows its name cut to 40 characters without
  spaces, since a model chose it, and the folder a link leads to. A reader that falls behind is told the last
  [`session.attention`](tech/protocols.md) again.
- What a [host file](tech/detached-sessions.md#finding-and-starting-a-host) says is checked as it is read, since any program of
  the owner can write one. The spec lists all of its fields, and how long a start waits for an update.
- A plugin can write spoken text into the prompt field through `Registry::dictation`
  ([plugin system](tech/plugin-system.md#other-contribution-traits)), the prompt side of voice input
  (`F128`). `prompt.dictate` is `Ctrl+T`. `parakeet-rs` is out of the runtime trial, because its files are
  over the download limit ([ADR-0055](adr/0055-local-voice-input.md#the-trial)).
- The `voice` plugin is built ([voice input](tech/voice.md)), with `/voice` and `servo voice rm`. The owner approved
  downloading NVIDIA's program beside the model. In the trial (`S533`) it keeps every limit but memory, about 1.6 GB
  against 1 GB ([numbers](adr/0055-local-voice-input.md#the-trial)). The owner accepted that, and ADR-0055, and
  tried it with a real microphone, which delivers `F128`. A status says when the model loads.
- [Named shells](tech/named-shells.md) (`F34`) are delivered, and [ADR-0060](adr/0060-named-shells-are-saved-state.md) is
  accepted. `BASH_COMPAT` and `POSIXLY_CORRECT` joined the variables that are never kept. The owner decided that a
  permission question records the names of the variables a shell changed, and that nothing else does.
- `servo completions <zsh|bash|fish>` completes commands, flags, and stored names (`F171`). The owner approved a script that
  asks the installed `servo` on each Tab, over one with the commands written into it
  ([shell completions](tech/surfaces.md#shell-completions)).
- Drafted [workflows](tech/workflows.md) (`F58`, [ADR-0098](adr/0098-a-workflow-is-a-folder-that-servo-runs.md)). The owner
  approved the design. The model may start one only with their yes, until an `allow` entry turns that off. It also has fixed
  choices, one agent for every round of a loop, past runs, `wake` to look in on a run, and a start from an [automation](tech/automations.md#starting-a-workflow). A second review
  against the code changed where the start is asked about, what a command of a workflow can write, and when trust is compared.
- Added `F177`: trust is to cover the scripts, references, and assets of a project's skills, and not only their
  `SKILL.md` ([roadmap](roadmap/open/e05-plugins.md)).
- Goals (`F175`) and loops (`F176`) are no longer deferred. The owner wants each as a feature of its own, at a low
  priority. Neither has a design yet ([roadmap](roadmap/open/e05-plugins.md)).
- [Further start options](tech/starting-sessions.md#further-options) are built (`F172`). The owner approved the event
  `session.read_only` for `--read-only`, and `attachments` and `notice` on `FrontendStart` for `--attach` and `--simple`.
  The placeholder of [terminal attachments](tech/terminal-attachments.md) came with `--attach`; the ways to attach in an open
  terminal remain (`S229`).
- The owner decided that `--read-only` starts with a warning, not a refusal, where no sandbox can
  [enforce it](tech/starting-sessions.md#--read-only), which includes Linux.
- Placeholder plugin crates hold the crates.io names for ACP, auto-merge, automations, and workflows
  ([crate map](ARCHITECTURE.md#workspace-and-crates)). They have no functionality, and the owner chose to
  publish them with the next release.
- The prompt field has [vim editing](tech/vim-editing.md) with `tui.editing_mode` (`S300`), which completes the
  keybindings (`F93`). The owner asked for the scroll keys on every screen with it: the transcript's keys for a line, half a
  page, a page, and the ends now [work in pickers, pages, and lists](tech/surfaces.md#scroll-keys) too.
- Administration from the shell (`F170`) is delivered, with `servo config ls|get --resolved`, `servo mcp logout`,
  `servo mcp add-json`, and `servo session ls --limit` ([commands](tech/surfaces.md#cli-surface)). A resolved listing shows
  permissions, MCP servers, and hooks as they are applied, which is not how the layers merge.
- An agent's permission question goes to the owner of its top session (`S516`), which completes command
  permissions (`F38`) and `M8`. The owner approved the `agent` field of `permission.requested` and
  `prompt.answer_agent` on `Ctrl+Y`. The box waits for an empty prompt field, one answer settles every
  question it covers, and a waiting agent holds no slot
  ([questions from agents](tech/permissions.md#questions-from-agents)).
- The terminal draws before it looks at the project (`F168`,
  [ADR-0097](adr/0097-draw-before-trust.md)). One walk of the tree decides on trust for a whole
  start, `SessionControl::startup()` replaces `startup_question()`, a line entered early is held,
  and the trust question opens with nothing marked
  ([surfaces](tech/surfaces.md#terminal-opening)). The first frame is to land within 40 ms at p95,
  in place of 150 ([quality](tech/quality.md#performance-targets)).
  Commands, placing, and opening a session run [beside the loop](tech/surfaces.md#work-beside-the-loop),
  so keys and frames go on, and every box of a command takes an answer only once it has stood.
- A [message that waits](tech/sessions.md#messages-that-wait) is recorded only once the provider's key has been read, so a
  key that is still in the keychain cannot reach the log in it. An interrupt ends that wait and gives the message back. What is
  [still not covered](tech/quality.md#security) is a key that could not be read or that nothing has used yet.
- The order of [messages that wait](tech/sessions.md#messages-that-wait) is the same in the log as on screen while a turn's last
  hooks run: its inbox shuts before `turn.finished`, and a message to the front goes ahead of what the turn left unread. A message
  whose turn is interrupted while the session starts is [not recorded](tech/providers.md), because nobody has read the key yet.
- `FrontendServices` gains `done()`, with which a command from any plugin says that it did its work, so the
  [lines held behind it](tech/surfaces.md#held-lines) go out. Every built-in command whose only sign of success is a
  notice calls it, such as `/branch`, `/worktree rm`, `/jobs kill`, and `/mcp add`, and so does `/undo`.
- A terminal whose session runs in a [process of its own](tech/detached-sessions.md#what-crosses-the-connection) asks that
  process for the session's agents, permissions, slash commands, status line, and prompt decorations. The answer to
  [`slash.run`](tech/protocols.md#session-connection) says whether the command did its work (`done`), and `state.activity` has
  what [counts as running](tech/detached-sessions.md#what-counts-as-running) (`standing`). The text of a page's row is
  [read beside the loop](DESIGN.md#page).
- The reason a plugin's hook gives for a stop is [redacted](tech/plugin-system.md) before it is logged or shown, like the
  rest of the log. So are its hint, the error of a fault, and what a plugin says with `warn`, `notice`, and `progress`.
- An [interrupt over a connection](tech/protocols.md#session-connection) reaches every message sent before it, as it does in one
  process: those that still upload their files, and those that go in pieces, too. It still waits for none of them.
- What changed in `state` while a client opens a session is [told after the events](tech/protocols.md#session-connection) that
  led to it, no longer with the answer to `open`. A client that saw a turn end in between showed it without its reply.
- A session whose log cannot be written says [no more events](tech/protocols.md#session-connection), so a client takes the end of
  a turn from `state` alone then. It waited forever for a turn that a job had started.
- Listing the [stored secrets](tech/surfaces.md) waits for nobody. The names are read from a file that is only ever
  replaced as a whole, so no lock is needed to read it.
- Servo does not stay for the [keychain](tech/quality.md#failure-modes) when it ends. A read of a secret that still
  waits, for another Servo or at the system's own prompt, is given up. A change of one, like everything else that is
  being written, is still seen through, and `servo run` then says so and ends at a second signal.
- A host that was killed leaves its [sockets](tech/detached-sessions.md#finding-and-starting-a-host), and the next
  host that starts clears them. All sockets of a process now share the first part of their name.
- A [client that misbehaves](tech/protocols.md#session-connection) has limits: 256 calls that wait for their answers,
  and 4 KiB for the reason to refuse a command. When a session ends, whatever a client still waits for shares one
  deadline of 5 seconds, so it hears of the ending rather than taking its host for lost.
- The mode a project asks for is an [object with names](tech/protocols.md#session-connection) in what a host tells of
  its permissions, `{mode, file}` in place of an array of two, which could never gain a field. In the SDK it is
  `ProjectMode`.

## 2026-12-24

- Core speaks the OpenAI Responses API (`responses`, `S24`). [Provider APIs](tech/provider-apis.md#responses)
  now also says which settings it refuses, what `prompt_cache_key` costs on newer models, and that a
  fork keeps its source's key. `S24` also takes the thinking rule for every API from `S554`, which
  keeps only the notice.
- Core speaks Google's Generate Content API (`generate_content`, `S529`).
  [Provider APIs](tech/provider-apis.md#generate_content) now also gives its URL and key header, the
  settings it refuses, the form of structured answers, and how the other endings are read. That form
  follows the host, and `model.request.dialect.google_response_format` records it. Google
  reports a wrong key as a 400, which Servo shows as a 401.
- A 402 whose envelope says `insufficient_quota` is an exhausted quota, as a 429 already was
  ([providers](tech/providers.md)).
- Core speaks the Google Interactions API (`interactions`, `S553`). It uses the stable `v1` URL and sends
  no `Api-Revision` header, which replaces the fixed revision. [Provider APIs](tech/provider-apis.md#interactions)
  now also covers how files, endings, and calls from other providers are sent, checked against
  Google's documentation, and which settings are refused.
- On the new APIs what agents answered goes out as plain user text, a compaction summary is asked
  for with the model's output limit, and `context` counts the thinking they are sent back.
- A reply from an API other than `chat_completions` records `reasoning_field: "native"`, so its
  thinking is not sent to a `chat_completions` endpoint that names no shape for it
  ([providers](tech/providers.md)). A reader of schema 7 cannot parse that value, so the event log
  moves to schema 8.
- The owner ruled out `servo session attach`, also as an alias: `servo session resume` will join a session that is running and
  open one that is saved ([ADR-0062](adr/0062-a-session-has-its-own-host.md), which amends
  [ADR-0092](adr/0092-a-session-is-found-from-its-checkout.md)). Detached sessions (`F136`) no longer wait for notifications (`F154`).
- [Start and resume options](tech/starting-sessions.md) (`F169`) are delivered, with `servo worktree ls|rm`, `trust ls` and
  `revoke`, `mcp enable|disable`, `usage --here`, and `permissions check` of [`F170`](tech/surfaces.md#cli-surface). The owner
  approved `FOLDER_MOVED_NOTE` in [the SDK](tech/starting-sessions.md#what-the-sdk-gains).
- [Messages that wait](tech/sessions.md#messages-that-wait) are in the log from the moment they are queued, and so is what
  becomes of them (`F136`). What a stop or a crash left waiting is listed as unsent when the session is opened again, and never
  starts by itself. The [event schema](tech/protocols.md#event-schema) is version 7, so an older Servo refuses such a session instead
  of leaving the messages out.
- The [session connection](tech/protocols.md#session-connection) carries agents, permission answers, the permission mode, and
  the progress line of a slash command. `state` gained `permissions`, `agents`, and `surfaces`, and `hello` counts agents and
  slash commands. The host writes what "always" allows, once the session has taken that answer: a hook or an interrupt that
  was first leaves no entry behind. Session limits are not a group of their own: the status line has them.
- A link in what a model endpoint sends back keeps its site, where the whole link used to read `[redacted]`, and a
  connection failure names the URL it tried ([ADR-0095](adr/0095-a-link-in-an-endpoints-error-keeps-its-site.md)).
  The hint under it no longer prints a password or query key written into `base_url`.
- A request whose endpoint asks for a longer wait than every retry left fails at once and names the wait, where it used to
  be tried six times ([ADR-0096](adr/0096-a-wait-past-every-retry-is-not-retried.md)). `model.retry` carries the reason and the
  attempt limit, so the [activity line](tech/surfaces.md) counts down and says why, and the terminal no longer draws one
  failed request as both an error and a warning.
- The owner approved `servo session move` ([ADR-0094](adr/0094-a-closed-session-can-be-moved.md)), `servo -p`, `servo run --max-time`, and the
  [commands of `F170`](tech/surfaces.md#cli-surface). `-p` acts as if typed, slash commands and `!` included.
- A review of those contracts changed how agents, forks, and `/undo` follow a [move](tech/starting-sessions.md#moving-a-session), and how a run
  that hits `--max-time` ends. The owner approved `FrontendStart.prompt`, and hooks outside a session for later (`F174`).
- The owner refused `--cwd` from a `bash` call, before a command and after `run`, and approved [what the SDK gains](tech/starting-sessions.md#what-the-sdk-gains) for `F169`.
- [Starting and resuming](tech/starting-sessions.md#resuming): how many matching titles are listed, an empty session, and how to
  send a word that looks like an ID.
- Dropped a `servo skill add` command: `npx skills` already installs into folders that Servo reads.
- The owner compared Servo's commands with those of six other agents and approved thirteen additions:
  [further start options](tech/starting-sessions.md#further-options) (`F172`, [ADR-0093](adr/0093-a-run-can-be-trusted-without-saving-it.md)), `config ls --resolved`,
  `mcp logout`, `mcp add-json`, and `session ls --limit` (`F170`), and [`servo uninstall`](tech/distribution.md#servo-uninstall) (`F173`).
- The owner reviewed every command. Approved [start and resume options](tech/starting-sessions.md) (`F169`) with
  [ADR-0092](adr/0092-a-session-is-found-from-its-checkout.md): `servo -r`, `--cwd`, and sessions found from anywhere in a
  checkout. Added small administration commands (`F170`), whose contracts are still open. For planned commands, `session attach`
  is an alias of `resume`, `session rm` leads and `delete` is its alias, and `run --name`, `session wait --progress`,
  `automation test`, and `servo -s --cwd` are new. Shell completions (`F171`) are no longer deferred. The [command table](tech/surfaces.md#cli-surface) lists the planned session
  commands it had left out.
- Built `S579`: the slash commands that act on a session are the `commands` plugin, linked with or without the terminal, and
  a command says [which side it is for](tech/detached-sessions.md#slash-commands-move) when it registers.
- Built the events behind [notifications](tech/visibility.md#notifications) (`F154`): core decides when a session needs its
  owner, stopped with an error, or has finished, and broadcasts `session.attention`. `Needs you: keychain` joins the fixed
  lines. `SessionRef::standing()` gives [finished and empty](tech/detached-sessions.md#what-counts-as-running), and `servo run`
  uses it. The work counts from the owner's last message or the last agent they started, and an agent's own session
  announces like any other when the owner opens it. The terminal does not show a notification yet.
- Built `S590`: an `allow` entry that spells out an MCP server and a tool, such as `"mcp-github search_issues"`, opens the
  tool to [read-only agents](tech/subagents.md#read-only-agents) when the server does not tag it. A broader entry does not, by
  owner decision. In `manual`, a tool that a read-only agent may not call is refused
  [without a question](tech/permissions.md#how-a-command-is-decided).
- Corrected the new designs after a review on the pull request, without changing what the owner decided. Among them: no two
  file labels in a prompt are the same, a picture covers fields for passwords, cards, and codes, a limit is checked before
  each `auto` review, and a running automation's share is set aside from the new day at midnight. In the
  browser, each of a session's own servers has a profile and a proxy password of its own.
  [ADR-0091](adr/0091-more-checks-are-required-on-main.md) records which checks `main` requires.
- A command hook that exits without reading its input is judged by its exit code and output, so its block or deny is no
  longer dropped at random ([ADR-0090](adr/0090-a-hook-may-answer-without-reading-its-input.md)).
- The owner approved the [Linux app](tech/linux-app.md) (`F160`, `F167`) with [ADR-0088](adr/0088-the-linux-app-is-electron-and-needs-no-server.md): Electron,
  a `.deb` without a signature, and no server. Nothing was tried on Linux.
- The owner approved [canvases](tech/canvases.md) (`F68`, `F165`) and the [browser canvas](tech/browser.md) (`F164`), with
  [ADR-0085](adr/0085-pages-and-panels-share-one-locked-frame.md) and
  [ADR-0086](adr/0086-a-browser-the-model-drives-asks-for-each-site.md), and letting a job
  [listen on a port that the owner allowed](tech/executors.md#listening-on-this-computer) (`F166`,
  [ADR-0087](adr/0087-a-job-may-listen-on-a-port-that-the-owner-allowed.md)). The frame of a page and the sandbox rule were tried on macOS 26.6. Nothing is built.
- The owner approved the [web interface](tech/web.md) (`F71`, with `S735` to `S737`) and
  [ADR-0084](adr/0084-the-web-interface-signs-in-with-a-key.md). `servo web` listens on loopback only, and
  other devices come through Tailscale or SSH. That settles a contradiction between the roadmap and the command
  table, which allowed any address behind a flag. A browser is let in with a one-time code and is known by a key
  from then on, because browsers send a `localhost` cookie to every port, the owner's dev servers included. Changes
  and agents (`F163`) come in a second release, which the Linux app waits for, and passkeys (`F162`) are planned
  as the later default. [`servo rpc`](tech/rpc.md) gains `folders.list` and a way to change how a session is open.
- The owner approved the [Mac app](tech/mac-app.md), [`servo rpc`](tech/rpc.md), and `/usage`, and
  [automations](tech/automations.md) (`F100`, with `S732` to `S734`) and
  [ADR-0083](adr/0083-automations-run-from-a-small-service.md): one file each, started by a time or by a check that the model can
  write, sent to a new session, one that goes on, or wherever a small model decides. Webhooks are parked.
- Chose embedded Chromium (CEF) for the browser canvas (`F68`), downloaded by the app and signed by the release
  workflow, by owner decision. The [open questions](product/open-questions.md) say what a prototype has to show.
- Replaced the plan of one Tauri app with a native [Mac app](tech/mac-app.md) (`F66`, `F158`) over
  [`servo rpc`](tech/rpc.md) (`F157`), by owner decision ([ADR-0082](adr/0082-native-mac-app-over-servo-rpc.md)). Linux and
  Windows get the web interface in a window later (`F160`, `F161`). The conversation is made in the session's host as blocks,
  so every surface shows the same one. The milestone for desktop and web became four, and those after it were renumbered: Mac app
  (`M14`), automations (`M15`, as before), web interface (`M16`), canvases (`M17`), Linux app (`M18`), plugin RPC (`M16` to
  `M19`), workflows (`M17` to `M20`), and platforms (`M18` to `M21`). `F69` is folded into `F66`. `/usage` (`S330`) has a design.
- The owner approved a [GitHub Action](tech/github-action.md) (`F156`, `S713` to `S716`, no priority set). It runs a task
  in a workflow with the Servo of the same version, refuses a run that an outsider started or whose code is not
  the repository's own, and returns outputs and a patch that a second job without a model can post. A built-in
  pull request review, `@servo` in comments, and a Marketplace repository are parked.
- The owner approved [distribution and updates](tech/distribution.md) (`F75`, `F76`, with `S711` and `S712`) and
  [ADR-0081](adr/0081-release-binaries-built-in-ci.md). CI builds four binaries from the release tag into
  a draft that `/release` checks and publishes, a script installs one, `servo update` replaces it after
  checking the release's checksums, and the terminal looks for a newer version once a day. Nothing is
  built.
- Closed the gaps the review left in approved designs, by owner decision. The sessions screen filters by
  title and folder until the session library widens it. Forks and session deletion follow the rule
  subagents shipped: a folder ignored as a whole does not keep a worktree. A review in `auto` is a side
  request, and a project can ask for `manual` but never for `auto`. A kept session can be deleted after a
  question that says so. [Provider APIs](tech/provider-apis.md) says what each request setting does on
  each new API and how each API's errors become kinds, five of them new. Without a decision needed: a
  fork is trusted as any linked worktree is, trimming spares what `/diff` compares with, and
  `--on-ask wait` needs `--detach`.
- Five terminal features have a design the owner approved; nothing is built.
  Session preferences (`F94`) says where a session's model, effort,
  and delivery come from and when a change applies, in the commands that exist.
  [Terminal attachments](tech/terminal-attachments.md) (`S229`) attaches a file from the clipboard,
  a pasted path, or an `@` mention. Editing context from /inspect
  (`S332`, `S333`) drops, summarizes, and pins messages from the page.
  [Vim-style editing](tech/vim-editing.md) (`S300`) adds modes to the prompt field.
  [Title and status rows](tech/title-and-status-rows.md) (`F155`, new, with `S706` to `S710`) gives
  the planned `tui.components` key an owner: named components, and programs as components from user
  config only. `F94` no longer lists `S40`, which it never needed. The designs were reviewed against
  `main` after subagents (`F54`) landed.
- Settled the contradictions the review found between planned designs, by owner decision. A turn
  snapshot ([fork worktrees](tech/fork-worktrees.md)) is written in the sandbox by a spawn that may
  write one folder of its own plugin's state, an addition to `SpawnSpec`, and waits for the typed
  turn-end hook of `F125`. An agent's sandbox rerun is answered by the headless policy and never
  waits for the owner. `/provider` and `servo provider` follow [provider setup](tech/provider-setup.md):
  `rm`, a change applied at once, and a taken name refused by the scripted command and offered as
  `<name>-2` by the guided setup. No credential key is planned beyond `api_key_env` and
  `api_key_secret`. The session connection's `answer` call carries a permission answer with `F136`.
  [ADR-0050](adr/0050-accepted-review-risks.md) and [ADR-0063](adr/0063-provider-apis-and-thinking.md)
  say what the ruleset and the SDK now do, and golden log fixtures are stated as they exist, from
  0.9.0 and without 0.11.0.
- Reordered three sets of features after the same review, by owner decision. The headless run flags
  (`F91`) and notifications, now their own feature (`F154`, with `S522` and `S523` from `F125`), come
  before detached sessions (`F136`), which use both, so they join the detached-sessions milestone;
  `/diff` and `/cost` (`F125`) follow `F136` and are built over the session connection. Detached
  sessions no longer wait for storage limits (`F135`): a host removes the program copies nobody
  holds when it starts, and the sessions screen keeps what was seen in a file of its own. In the
  providers milestone the order is the provider APIs (`F9`), discovery (`F126`), then provider
  management (`F103`), so every preset works and setup can list models, and `S525` no longer waits
  for `F103`. No milestone was renumbered.
- Corrected the technical specs where the code had moved past them, after a review of every topic
  spec against the code. No behavior changed. The larger ones: `CommandSpec` has no `kind`, and a
  hosted or external command is chosen by how it is registered; `user_message` hooks run before
  `turn_start`; a `permission_request` hook can answer a sandbox rerun (`by: "hook"`); a
  `content_filter` ending is its own warning and the reply's calls still run; the MCP client answers
  elicitation; `SessionHandle` is three traits; and `developer.message` carries text. The
  [providers](tech/providers.md) and [protocols](tech/protocols.md) specs no longer list delivered
  slices as planned, the plugin table marks the plugins that are not built, and the CLI table gains
  `servo trust` and `servo mcp approve`.
- The full gate runs only in CI. `task verify:changed` answers a build or gate input with the audits
  and invariants instead of `task verify` ([quality](tech/quality.md#testing-strategy)).
- `servo run --no-session` keeps no session of the run or its agents, also after a crash
  (`S291`), which completes the headless flags (`F91`). Servo deletes a session by moving it to
  `<servo home>/deleted/` first ([visibility](tech/visibility.md#runs-that-are-not-saved)).
- `servo run` takes `--max-requests`, `--max-tokens`, and `--max-cost`, which cover what that run
  spends and nothing from before it (`S290`,
  [visibility](tech/visibility.md#limits)).
- `servo run --output-schema` returns an answer that fits a JSON Schema, or exits `6` (`S292`).
  The new `run.result` event ends the log and `--json`, with its sequence and time like every
  committed event ([visibility](tech/visibility.md#structured-answers)).

## 2026-12-23

- Provider APIs are built into core and not plugins ([ADR-0089](adr/0089-provider-apis-are-built-into-core.md)),
  which supersedes ADR-0004. It covers `messages`, `responses`, `interactions`, `generate_content`,
  and `systemone`. `S23` takes the thinking rule for `messages` from `S554`.
- Nothing in the plan tests against a real provider. `S555` and `task test:live` are gone, and the
  owner tries each API by hand.
- Core speaks the Anthropic Messages API (`messages`, `S23`). [Provider APIs](tech/provider-apis.md#messages)
  now also says how it sends calls that another provider's model made and which settings it refuses.
- Shipped command permissions (`F38`), all but questions from an agent (`S516`) and allowing an untagged
  MCP tool by name for a read-only agent (`S590`). An agent follows the permissions of the session that
  started it, and what would ask is refused in it. [ADR-0054](adr/0054-command-permissions.md) is
  accepted. Building it settled what the design left open, now in
  [permissions](tech/permissions.md): what else makes a line unreadable, which repositories take
  `git` off the read-only list, that a token counts only from a process its call started, and that a
  nested run is held to its caller's guarded files in both checkouts. Each call, job, and `!` command
  has a token of its own, which replaces the part [ADR-0074](adr/0074-person-commands-and-learned-secrets.md)
  added to the session's token. The event log moves to schema 6.
- Agents in use (`F54`). `agent wake` says which agents to wait for, and a wake on agents holds
  their answers instead of starting a second turn. A definition's `skills` are read before the
  agent starts. A file in an agents folder that is no definition, and a field Servo does not have,
  are no longer warned about, by the owner's decision. The transcript draws an answer as a command
  block and counts agents started and completed in the Transcript Rollup
  ([subagents](tech/subagents.md), [design](DESIGN.md#what-an-agent-answered)).
- Under the macOS sandbox a session is no longer resumed or reloaded when its directory, or a
  folder above it, has been replaced by a link, which had let it write wherever the link led
  ([ADR-0080](adr/0080-a-directory-that-became-a-link-is-refused.md)).
- A session in a worktree at the default `worktree.root` can write in it under the macOS
  sandbox, which had denied every write there since 0.11.0 along with the rest of the Servo
  home ([ADR-0079](adr/0079-a-session-writes-in-its-own-worktree.md)). The rest of the home,
  other worktrees included, stays read-only.
- A sandboxed command on macOS can no longer read the arguments or environment of a process it did
  not start, which held Servo's provider keys and a `!` command's token
  ([ADR-0078](adr/0078-a-command-reads-only-its-own-processes.md)). `lsof` there lists only the command's own processes,
  and `launchctl print` is refused.
- `/system-prompt` and `servo session inspect --system-prompt` show the real prompt between two
  lines and name each contribution's block at the right. The page dims everything that is not the
  prompt and keeps the name at the top while a block is scrolled through. The prompt report and
  `--json` gain `sections`, and a page can be text in parts ([surfaces](tech/surfaces.md)). The
  page did not show where one contribution ended and the next began.
- The system prompt no longer states the date or the shell, and `PromptEnv` has no `date`
  field ([ADR-0076](adr/0076-the-prompt-states-nothing-that-changes-by-itself.md)). The model
  can ask for both, and a session resumed on a later day sent a different prefix for the date
  alone.
- The config files have a JSON Schema at `getservo.dev/config.json` (`F152`,
  [ADR-0077](adr/0077-generated-config-schema.md)), generated from core's key tree and from
  `Plugin::config_schema`. [Configuration](tech/config.md#json-schema) says what it checks.
- Small terminal fixes (`F145`). `--help` or `-h` right after a slash command prints its help page
  instead of running it, every box takes the mouse wheel, `diff` fences and footnotes are drawn, and
  a config file may name a `$schema` without asking a project for trust.
- The transcript reads at a glance (`F146`, in part): a `!` line is drawn as a turn, real command
  names are coloured, MCP calls are counted, web and mail links are clickable, and a `mermaid` fence
  is drawn as a diagram only where every label survives
  ([ADR-0070](adr/0070-mermaid-drawn-or-shown-as-source.md)).
- A command's short answer is a muted `✦` feedback message, and `/reload` is one line that warns only
  about weaker containment, an ignored setting, or a cleared reasoning effort. Its cache and plugin
  notes stay in the report and are no longer shown.
- `/resume` opens a session from words of its title, from any checkout of the repository, command
  help is a lead and bullets, and a slash command can complete its arguments, as `/resume` and
  `/help` do (`F147`).
- What a sandboxed command may not read can no longer be taken to a readable path. The `macos`
  profile refuses to clone a folder above a protected or read-denied path, and to move or remove a
  read-denied path or a folder above it. A symbolic link on the way to either kind of path stays in
  place too. [Executors](tech/executors.md) has the rules and the limits that stay, and
  [ADR-0015](adr/0015-macos-containment-policy-and-egress.md) the rule order.
- A refused `/dev/tty` no longer raises the escalation question. `bash` opens it as it starts, so
  since v0.11.0 every command that failed, even `false`, asked to leave the sandbox. It stays
  unwritable. [Executors](tech/executors.md) says which refusals count.
- The session connection (`F65`) is built: a session can be driven from another process over a private
  Unix socket, and its [contract](tech/protocols.md#session-connection) is in the protocols spec. No
  released build opens one until sessions have a host (`F136`). By owner decision, creating, opening,
  and listing sessions (`S249` to `S251`) are not on it, since a host has one session, and are
  covered by `F136`. The offer to restart an older host moves to `S571`, and logging queued messages
  stays in `S573`. The `@` files and skills of a typed prompt, and `ui.edit`, wait for `F136` and for a
  command that needs them.
- The session keeps the reply in progress and a list of its queue, which
  [ADR-0052](adr/0052-sdk-contract-shape.md) had left to the terminal (`ARCH-14`). `queue.changed` is a
  new broadcast event, and the session handle gains `watch`, `history`, `take_queued`, `activity`, and
  `title`.
- A message sent while a turn runs has its files checked and stored before it is acknowledged, as a
  steered one does. They were checked when its turn came up, and a refused file then lost the message.
- The terminal surface no longer waits in its loop for a sent turn to start. A send is answered at
  `turn.started`, which a locked keychain holds back, so the wait froze the surface and
  `Waiting for OS Keychain...` never drew. [Surfaces](tech/surfaces.md) and the
  [plugin system](tech/plugin-system.md) now say so.
- Compaction keeps the conversation by default and summarizes the work between messages. It asks the
  summarizer directly instead of through a child session
  ([ADR-0066](adr/0066-compaction-keeps-the-conversation.md)). One summary of everything lost what
  the person had asked for, and a child put a session id on the screen for one request.
- Automatic compaction starts at 90% by default, and the context meter warns the model at 85%, so the
  model can choose what goes first.
- Subagents (`F54`) are built, and [subagents](tech/subagents.md) describes what ships.
  [ADR-0056](adr/0056-subagents-are-background-jobs.md) is accepted and amends ADR-0015 too, for the
  read-only form of the `macos` executor. By owner decision an answer is a message kind of its own,
  each ending is recorded as `agent.ended`, `/quit` asks before it stops work, and allowing an
  untagged MCP tool by name moved to `F38` as `S590`. `agents.project_dirs` takes only folders that
  trust covers.
- The trust fingerprint leaves out the repository's own linked worktrees kept under a `worktrees`
  or `.worktrees` directory below the root
  ([ADR-0065](adr/0065-trust-walk-skips-linked-worktrees.md)). Walking them made startup slow or
  fail at the directory limit, and a worktree's skills ended the parent's grant.
- The trust fingerprint finds `.servo.json` and `SKILL.md` by the names their loaders open. It
  compared listed names exactly, so on a case-insensitive filesystem `.SERVO.json` or `skill.md`
  loaded without ending trust.
- A release starts from any clean checkout whose `HEAD` equals `origin/main`
  ([ADR-0014](adr/0014-local-releases-with-the-release-skill.md)). It required the branch `main`,
  which a linked worktree cannot check out while another checkout holds it.

## 2026-12-22

- CI has a required `Spec` job that runs `task spec:check`: spec lint, the roadmap checks, and strict
  OKF validation. They leave `task invariants`, and so `Lint`.
- Corrected the new designs after a review of the pull request that adds them. `roadmap.py` refuses a
  requirement that names an undefined ID and two files for one epic, and never offers a retired ID.
  A read-only `git` command and a plain `sed` edit cannot run a project's script, a repository's
  filters run in the sandbox for agents and forks, and an update of a host's file cannot make its host
  look dead. An agent's worktree with an ignored file in it stays, and so does what the agent started
  from. An open session drops only the kinds in `session.storage.trim`. The older contracts for
  stored sessions in [sessions](tech/sessions.md) and [surfaces](tech/surfaces.md) now point to the
  specs that replaced them.
- Merged `main` with the code review remediation (`F122`, `F123`, `E12`). The split roadmap keeps its
  order and takes the shorter slice texts by ID. Two decisions from this branch are renumbered, since
  `main` holds ADR-0057 and ADR-0058: provider APIs is
  [ADR-0063](adr/0063-provider-apis-and-thinking.md) and `auto` permissions is
  [ADR-0064](adr/0064-auto-refuses-first.md). `spec-lint.py` reads the split files too.
- The owner approved the [sessions screen](tech/sessions-screen.md) (`F139`), in `M9` with detached
  sessions, opened by `servo -s` too. `/sessions` replaces `/resume`, which stays as a second name, and switching
  sessions no longer asks. Added `S581` to `S584`.
- The owner approved the session library (`F23`): the planned [session library](tech/session-library.md) spec.
  Search covers every project and needs no index, and deleting is final after a yes or no, which
  replaces the typed name in `S283`. Added `S580`.
- The owner approved two designs that were waiting, brought in line with the ones approved since. Model discovery
  ([ADR-0053](adr/0053-discover-models-and-capabilities.md), `F126`) lists models only when the owner
  does something that needs it, and has a rule for each value that sources disagree on. Voice input
  ([voice](tech/voice.md), [ADR-0055](adr/0055-local-voice-input.md), `F128`) runs in the terminal
  with a helper process, its key toggles or is held, and its trial has limits to pass.
- Added detached sessions (`F136`) as `M9` by owner decision, after permissions, with the session
  connection (`F65`) moved up to it. [Milestones](roadmap/milestones.md) `M9` to `M17` became `M10`
  to `M18`. The owner approved the planned [detached sessions](tech/detached-sessions.md) spec, with
  [ADR-0062](adr/0062-a-session-has-its-own-host.md), which amends ADR-0005 and ADR-0036. Retired
  `F30` and `F70`, since attaching shows a live session. Later work on it: attaching over SSH
  (`F137`) and cloud sessions (`F138`).
- The owner approved the storage and memory limits design (`F135`): the planned [storage](tech/storage.md) spec and
  [ADR-0061](adr/0061-storage-is-trimmed-before-sessions.md), which amends ADR-0011 and ADR-0034.
  `session.storage` replaces the reserved `session.storage_limit`, with `16GiB` as the default.
  Moved `S443` there and added `S566` to `S569`.
- The owner approved the first part of session management (`F8`, `F34`): the planned
  [fork worktrees](tech/fork-worktrees.md) and [named shells](tech/named-shells.md) specs, with
  [ADR-0059](adr/0059-forks-get-a-worktree.md) and
  [ADR-0060](adr/0060-named-shells-are-saved-state.md), which replaces decision `A3`. The planned
  `session` parameter of `bash` is `shell`. Added `S563` and `S564`, and parked typing into programs
  as `F134`.
- The owner approved the `auto` permissions design (`F124`): the planned [auto permissions](tech/auto-permissions.md)
  spec and [ADR-0064](adr/0064-auto-refuses-first.md), which amends ADR-0034, ADR-0054, and ADR-0063:
  a flagged command is refused before the owner is asked. Added `S560` to `S562`, and moved the
  measurement (`S521`) to the new `F133` in the harness evals.
- The owner approved the providers design (`F9`, `F103`, `F127`): the planned [provider setup](tech/provider-setup.md)
  and [provider APIs](tech/provider-apis.md) specs and
  [ADR-0063](adr/0063-provider-apis-and-thinking.md), which amends ADR-0004 and ADR-0011. Google
  gets two APIs, `interactions` and `generate_content`. Rewrote the slices and the `M10` gate,
  adding `S553` to `S559`.
- The owner approved the agent visibility design (`F125`, `F91`): the planned [agent visibility](tech/visibility.md)
  spec. Rewrote both features' slices and the `M9` gate, adding `S551` and `S552`. The planned
  `--max-turns` is `--max-requests`, as on `agent start`.
- The owner approved the permissions design (`F38`): the planned [permissions](tech/permissions.md) spec, with file
  rules added to [ADR-0054](adr/0054-command-permissions.md), and answers that belong to the
  session and survive a resume. Rewrote the `F38` slices and the `M8` gate, adding `S546` to
  `S550`.
- The owner approved the subagents design (`F54`): the planned [subagents](tech/subagents.md) spec and
  [ADR-0056](adr/0056-subagents-are-background-jobs.md), which amends ADR-0029 and ADR-0036.
  Rewrote the `F54` slices and the `M7` gate to match, adding `S539` to `S545`. The roadmap
  no longer names a cross-tool standard for agent files, because none was found.
- Reordered the [roadmap](ROADMAP.md) by owner decision: subagents, command permissions,
  agent visibility, providers, session management, hardening and release, desktop and web,
  automations, plugin RPC and clients, workflows, then platforms.
  [Milestones](roadmap/milestones.md) are renumbered `M1` to `M17` in that order, with
  `M1` to `M6` delivered. From the old numbers: turn control `M6` is `M5`, budgets `M15` is
  `M6`, subagents stay `M7`, providers `M8` is `M10`, session operations `M10` is `M11`,
  distribution and performance `M5` is `M12`, desktop `M14` is `M13`, extensions `M9` is
  `M15`, automation and review `M13` is `M16`, and portability `M16` is `M17`. The old
  `M17` is split between `M13` and `M15`. `M8`, `M9`, and `M14` are new. Added `F124` to `F132`. Dropped
  `/init` (`F99`), prompt templates (`F96`), and the FreeHand comparison (`F63`) with its
  PRD metric; folded named agents (`F97`) into `F54`. Updated the PRD, architecture,
  journeys, open questions, quality, and config.
- A trusted project may add `ask` and `deny` rules or a stricter permission mode, and never
  loosen one ([ADR-0054](adr/0054-command-permissions.md)). Recorded programmatic tool
  calling and cross-session memory as deferred
  [open questions](product/open-questions.md).
- Proposed [ADR-0054](adr/0054-command-permissions.md): permission modes `all`, `auto`,
  and `manual`, and a map from command globs to `allow`, `ask`, or `deny`, matched against each
  command in a parsed shell tree and inherited by subagents, where the strictest match wins instead of the first. Proposed
  [ADR-0055](adr/0055-local-voice-input.md) and the planned [voice](tech/voice.md) spec:
  local transcription into the prompt field. Nothing is built. Updated the planned part
  of [config](tech/config.md).
- Proposed [ADR-0053](adr/0053-discover-models-and-capabilities.md), which amends
  ADR-0041: models, capabilities, and effort levels are read from what an endpoint
  publishes and from more of the models.dev catalog, and a paid probe runs only when the
  owner asks. Nothing is built, so the config and provider specs are unchanged. The
  numbers 0042 to 0052 are held by the review remediation branch.
- Split the [roadmap](ROADMAP.md) into an index and one file per epic under
  [roadmap/](roadmap/index.md), with open and delivered features apart, so a reader
  loads only the part it needs. No deliverable text changed. `scripts/roadmap.py`
  generates the index tables, and `task spec:validate` checks them. The
  configuration ownership notes moved to
  [config](tech/config.md#config-keys-by-roadmap-feature).
- Corrected roadmap drift. The MCP elicitation slice is `S510`, because `S478` had
  been issued twice. `S474`, `S476`, and `S477` are checked, and `F33` and `F52` with
  them: the btw, checkpoints, and jobs plugins are on crates.io as of 0.10.0.
- CI no longer runs evals or builds the musl binary: the `evals` workflow and the
  `Invariants` job are removed until the evaluation suite is built out. `macOS`
  and `Docs` are now required checks, and runs on `main` are never cancelled.
- [ADR-0058](adr/0058-shadow-takes-the-checkouts-object-format.md) amends
  ADR-0034: a new checkpoint shadow takes the checkout's object format, so a
  SHA-256 checkout's objects are borrowed instead of copied into every session.
  `extensions.objectFormat` is the one thing read from the checkout's config.
- The code review remediation is closed. The roadmap checks `S495`, `S496`,
  `S498` to `S503`, `F122`, `F123`, and `E12`; `S173` stays open until the owner
  records an evaluation baseline. [ADR-0050](adr/0050-accepted-review-risks.md)
  adds the remainders the owner accepted and the visible differences of the
  virtualized transcript, [ADR-0052](adr/0052-sdk-contract-shape.md) is
  accepted with its approved signature extensions, and the review document is
  deleted. The plugin system spec, the registration reference, and the config
  spec now describe the split session handle, the public manifest fields, and
  the CST config edit.
- Session titles are folded through `display_safe` like other metadata, and the
  CLI spells bidirectional formatting characters in listings and inspection and
  escapes them in `--json` output (`SEC-25`). The verified request body
  `session inspect request` prints is still verbatim.
- [ADR-0050](adr/0050-accepted-review-risks.md) records the review findings left
  as they are, each with its trigger. [ADR-0051](adr/0051-stop-kind-and-plugin-cli-verbs.md)
  (stop kind and plugin CLI verbs) and [ADR-0052](adr/0052-sdk-contract-shape.md)
  (SDK contract shape) are proposed and not yet built.
- Merged `main` into the review remediation branch. `main` holds ADR-0041, so the
  branch's records are renumbered 0042 to 0049.
- [ADR-0049](adr/0049-tool-after-redaction-faults-and-inline-replies.md) amends
  ADR-0045 and ADR-0048: a faulting redaction hook does not deny a tool result,
  and schema v4 stores the reply inline with `reply_sha256`. The session docs no
  longer say each committed event is synced on its own.
- Every config key states its project scope and its apply timing on its entry in
  the key tree (`ARCH-32`, reduced scope): the top-level roots, the project-file
  refusal and trust list, and `applies` are read from the tree, so a new key
  cannot be project-settable by omission. No key changed scope or timing. A
  project file that sets several user-only keys in one provider block is now told
  about the first in key order.
- A resumed session reads its context size from the last reply in its log
  (`ARCH-38`, reduced scope), unless a context edit or a model change followed
  it. Automatic compaction may now run on the first turn after a resume
  ([sessions](tech/sessions.md#resume-and-recovery)).
- Review fixes to the Chat Completions field coverage (`F112`). Entries of
  `reasoning_details` that arrive together are kept as sent, and a later delta's
  entry keeps the fields it first supplies. The refusals for a request about to be
  sent no longer run when a stored one is re-encoded. The error envelope is read
  before redaction can break it. The summarizer child and the title request send a
  `null` `response_format`, which also turns off one set in `extra_body`, and an
  answer ended by the content filter is no title. A `model.request` hook that
  leaves no tool drops the profile's tool knobs, and may set `tool_choice` to the
  object form. A `text` `response_format` needs no structured output. Updated
  [config](tech/config.md), [providers](tech/providers.md),
  [sessions](tech/sessions.md), and
  [ADR-0041](adr/0041-capabilities-are-declared-or-read-from-the-catalog.md).

## 2026-12-21

- Split the session manager contract (`ARCH-26`): `Sessions` is the required
  lifecycle, `SessionControl` and `SessionSurfaces` are optional beside the admin
  traits, `create` and `resume` take `OpenOptions` in place of the values the
  terminal surface needed, and `EventSink` moved to the SDK. `-c` overrides are
  passed to each config read instead of being held in a process-wide value.
- Merged the Chat Completions field coverage (`F112`) with the work that landed
  beside it. Its ADR is renumbered to
  [ADR-0041](adr/0041-capabilities-are-declared-or-read-from-the-catalog.md), because
  `0028` went to the worktree plugin, and its facts live in the `ModelCatalog` cache
  beside the prices. A configured window and price no longer settle the models.dev
  fetch on their own: the capabilities the catalog has facts for must be declared too.
  A request that offers no tool leaves out the `tool_choice` and `parallel_tool_calls`
  knobs, a side question's copy leaves out a forced `tool_choice`, and `servo doctor`
  reports a knob the cached catalog refuses. A title request the summarizer refuses
  gives no title rather than the refusal as one. An answer-discarding knob in
  `extra_body` is still refused at session start, although providers are now built on
  first use. Updated [config](tech/config.md),
  [providers](tech/providers.md), and [surfaces](tech/surfaces.md).
- A child session's first turn that ends as `refusal` or `content_filter` reports
  `ReplyEnd::Refused` (a breaking SDK change), so compaction keeps the history instead
  of committing a refusal as its summary. Updated
  [plugin system](tech/plugin-system.md) and [providers](tech/providers.md).
- `request.tool_choice: "required"` goes only on the first model request of a turn,
  so a turn can end. Updated [config](tech/config.md) and
  [providers](tech/providers.md).
- A file is read as MP3 only when it opens on an ID3v2 tag of revision 2 to 4 or an
  MPEG Layer III frame header, so a UTF-16 text file is not sent as audio. Updated
  [providers](tech/providers.md).
- A 400, 415, or 422 on a request that carried a file points at
  `capabilities.parts` for a model whose kinds the catalog narrowed too. Updated
  [providers](tech/providers.md).
- A summarizer child is sent no `request.response_format`, so a model configured for
  JSON answers still writes a prose summary. Updated [config](tech/config.md) and
  [plugin system](tech/plugin-system.md).
- The `prompt_cache` warning for a changed `system_fingerprint` is given once per new
  fingerprint per session, and a model switch or reload forgets the last one. Updated
  [agent loop](tech/agent-loop.md), [providers](tech/providers.md), and the
  [roadmap](ROADMAP.md).
- A served model counts as the requested one only when equal, tagged (`@`, `:`), or
  suffixed with a build number of three digits or more, so `gpt-5-mini` served for
  `gpt-5` is named. Updated [agent loop](tech/agent-loop.md),
  [providers](tech/providers.md), and the [roadmap](ROADMAP.md).
- The served names, finish reason, and error fields an endpoint reports lose control
  characters, are cut at 256 characters, and are redacted like the reply's text, and a
  printed warning carries no terminal escapes. Updated
  [protocols](tech/protocols.md) and [providers](tech/providers.md).
- A knob the cached catalog refuses names the cache file beside
  `capabilities.request_params` as the ways out. Updated [config](tech/config.md).
- With no declared or cataloged echo, only a thought that arrived as
  `reasoning_content` is sent back; one that arrived as `reasoning` is recorded with
  `reasoning_field` and not sent. Updated [providers](tech/providers.md),
  [config](tech/config.md), [protocols](tech/protocols.md), the
  [roadmap](ROADMAP.md), and
  [ADR-0041](adr/0041-capabilities-are-declared-or-read-from-the-catalog.md).
- Publish `servo-agent-plugin-jobs` (`F33`,
  [ADR-0038](adr/0038-publish-the-jobs-plugin.md)): the CLI links the jobs plugin
  unconditionally, so its manifest sets `publish = true` and the release tooling
  derives the published set and its order from the workspace manifests
  ([ADR-0042](adr/0042-published-set-from-manifests.md)).

## 2026-12-20

- Implemented environment diagnostics (`F90`: `S288`, `S289`, `S326`) and the
  local-log diagnosis slice (`S376` of `F104`). `servo doctor [--json | -d |
  --diagnostic]` runs eight read-only checks in fixed order (`install`, `config`,
  `plugins`, `credentials`, `trust`, `terminal`, `git`, `log`) and exits `1` only
  when a check fails. Human output is aligned with indented details and hints;
  `--json` emits the versioned `schema_version: 1` report; `-d`/`--diagnostic`
  prints an ASCII-safe diagnostic bundle capped at 32 KiB with home paths
  normalized to `~`. Config and plugin diagnosis use new collecting loaders
  (`config::diagnose` and `diagnose_plugins`) so every problem is reported at
  once and plugin registration runs without starting a session or executor.
  Doctor never reads secret values or the keychain, writes config or logs,
  starts a session, or makes a network request; credentials checks inspect only
  key-source presence and configuration, and the log check uses the local log
  status helper for the active path, size, and next rotation. Git probes are
  read-only and bounded, and outside a repository trust is skipped and Git
  reports that no repository applies. Added the `BuildInfo` host-context seam
  (`version_line` and the embedded changelog snapshot), extracted
  `cli/changelog/0.9.0.md` into the CLI build, and implemented TUI `/changelog`
  to print the snapshot headed with the running version or warn when the build
  or host supplied none. `scripts/set-release-version.py` now writes
  `cli/changelog/<version>.md` from `CHANGELOG.md` during a release, and the
  release skill records the step. Added unit tests for the diagnosis loaders,
  doctor checks, report bounds, and renderers plus real-binary end-to-end tests
  for human, JSON, bundle, failure exit, read-only, and agent-access behavior.
  Updated the roadmap, log, quality, surfaces, plugin-system, config, and code
  review specs and the commands and slash-command reference docs.
- Implemented checkpoints and undo (`F52`: `S139`, `S140`, `S141`, and the new
  `S475` and `S476`, [ADR-0034](adr/0034-checkpoints-plugin.md)): the
  `servo-agent-plugin-checkpoints` crate (plugin id `checkpoints`, renamed from the
  spec's earlier `checkpoint`) snapshots the session's git checkout into a shadow
  repository the session owns, after each `bash` call and, on a turn's first call,
  for changes made between calls, and registers `/undo`. `/undo` lists the restore
  points newest first, restores the chosen one's before-state, names what it
  changed back, re-created, and removed, records itself as a restore point so it can
  be undone, and puts a short note in the next user message so the model's view
  matches the disk. It runs only inside a git checkout, never writes the checkout's
  refs, index, or config, and never captures or touches ignored files. The new
  `checkpoints.max_history` setting (1 to 1000, default 50) bounds the restore
  points, and a dropped point's content is pruned when the session ends.
  `checkpoints.exclude` skips gitignore-style patterns on top of the checkout's own
  ignores, and an undo never writes a file that `info/exclude`, the global ignore
  file, or a pattern skips now, even where an older restore point holds it. Plugins now
  get a per-session state directory, `<session>/plugins/<plugin id>/`
  (`PLUGIN_STATE_DIR`, `SessionHandle::dir` and `plugin_dir`,
  `SessionCtx::plugin_dir`; breaking for core, which builds `SessionSettings` with a
  new `session_dir`), the `macos` executor write-protects it
  (amending [ADR-0015](adr/0015-macos-containment-policy-and-egress.md)), and a fork
  does not copy it. Two more additive SDK seams: `SessionCtx::redact` scrubs
  text a hook keeps through the session's redaction boundary (restore point labels
  use it), and `SessionHandle::hooks_active` tells a command whether its plugin's
  hooks were switched off, so `/undo` refuses rather than change files the model is
  never told about. The crate is the fifteenth published one (amending
  [ADR-0013](adr/0013-publish-the-secrets-plugin.md)), and `S476` stays open until
  the next release publishes it. Corrected
  [ADR-0028](adr/0028-worktree-plugin.md), which called the worktree crate the ninth
  published crate published after `servo-agent-plugin-compaction`: it is the twelfth,
  after `servo-agent-plugin-mcp`, and the architecture crate table now lists the
  publish order the script uses. The M6 checkpoint-undo gate is met. Updated the
  roadmap, requirements, plugin system, extensions, executors, sessions, config,
  surfaces, and quality specs, the architecture, the ADR index, and the docs.
- Recorded the owner's decisions on the review's open drift in
  the 2026-12-19 code review. None is implemented yet.

## 2026-12-19

- Closed `S425`: the catalog's audio input fact now decides an undeclared
  `capabilities.parts`. A model the catalog lists with other inputs but not audio
  resolves to `text`, `image`, and `pdf`, so a recording is refused with a message that
  names the catalog and the declaration that overrides it; a model it lists with audio
  or says nothing about is sent every kind, and a declaration at either level always
  wins. This is [ADR-0041](adr/0041-capabilities-are-declared-or-read-from-the-catalog.md)
  as written, so the ADR's Decision is unchanged and only its Consequences note is
  updated. `F112` is complete.
- Shipped `F112`, Chat Completions field coverage, except one open slice. `S418`,
  `S419`, `S420`, `S421`, `S423`, `S424`, and `S426` are done and `S417` was already:
  refusals, `reasoning_tokens`, the served model and fingerprint warnings, the error
  envelope with the `quota` and `context_length` kinds, the three reasoning echo shapes
  and `reasoning_details`, the typed model `request` object, and `retry-after-ms` and
  HTTP-date pacing, with the `capabilities` keys and the catalog `facts` of
  [ADR-0041](adr/0041-capabilities-are-declared-or-read-from-the-catalog.md).
  `S425` stays open: `developer`, `name`, and wav and mp3 audio ship, but the catalog's
  audio input fact is cached and never read, so an undeclared `capabilities.parts` still
  sends audio to a model the catalog lists without it. Resolving it means either
  consulting the fact or amending the ADR. Corrected the specs against the code:
  the `dialect` on `model.request` is written whole, not member by member; `name` has no
  event field, so a rebuilt message has none; the served-model check also accepts a
  shortened id; and `--attach` and `capabilities.parts` take audio. `session inspect
  response` now carries `reasoning_tokens`.

- Implemented ephemeral side questions (`F55`: `S148`, `S149`, `S473`; `S474` waits for the next release,
  [ADR-0032](adr/0032-btw-plugin-and-ephemeral-forks.md)). `/btw <question>` asks the model about the conversation
  and shows the answer in a box over the terminal that closes with a key, while a running turn keeps drawing
  behind it. The question goes to an in-memory fork of the session (`SessionHandle::ephemeral_fork`), cut at the
  last point a message can follow, that keeps the session's tool schema so the provider's cache covers the
  transcript and refuses every call the model makes, so nothing runs. Nothing reaches the session's log, store,
  or the transcript, and closing the box before the answer lands cancels it. The box's keys are rows of the
  keymap table. The spec's `ForkSpec` is dropped: its durable half is `SessionManager::fork`, and a fork that
  runs tools would not be ephemeral. Added the `btw` plugin as the fourteenth published crate and the
  `FrontendServices::aside` seam, with `SlashCommand::echoed` so the line that asked stays off the screen
  (it is still kept for recall). A fork runs no hooks, so the budgeting plugin neither counts nor stops a side
  question; the budgets page lists it with the other limits. The loop's control flow did not change, which
  answers the open question about `/btw` fitting in a plugin.
- Removed every reference to the `Verification gate` CI job, which `ci.yml` no longer has,
  and recorded which checks the ruleset on `main` requires.
- Resolved the spec drift that the 2026-12-19 code review confirmed. Four slice
  IDs that were issued twice are unique again (`S469` to `S472`), `F48`, `F50`, `S467`,
  and three `M4` exit-gate items are checked against their evidence, the benches,
  testkit, `jobs`, hook-priority, and ADR-0022 lines now say what is built, and the
  drift that needs an owner decision is listed in the review.
- Delivered `F118`, automatic model pricing (`S447`, `S468`,
  [ADR-0031](adr/0031-price-from-config-then-catalog-and-price-the-cache.md)). A model
  with no explicit `pricing` is priced from the models.dev catalog the context-window
  fallback (`S456`) already caches: the same `<servo home>/cache/models-dev.json`, the
  same `SERVO_MODELS_DEV_URL`, the same once-a-day attempt bound and 16 MiB cap, with a
  `prices` key beside `windows` (`ContextWindows` became `ModelCatalog`, and
  `Config.context_windows` became `Config.catalog`). A price carries input, output,
  cache read, and cache write rates and context tiers, a request past a tier's
  `input_tokens` paying the tier's rates for every token. A tier that is malformed or
  not a `context` tier leaves the whole model unpriced, because a dropped tier would
  understate a cap. So does a model with no `cost` or a rate that is not a price, and
  each stays a listing in the cache, written as `null`: unpriced for its own provider,
  and no other provider's price for the same model id stands in for it under a provider
  name the catalog does not use. A cache written before prices existed is stale, a cache
  that cannot be read is an empty catalog, and a model the catalog lacks, an unreachable
  catalog, or the fetch turned off leaves cost unknown without failing a turn.
  The SDK's `PriceTable` resolves a price (the model's `pricing`, else the provider's,
  else the catalog's), and a stated price, a zero one included, replaces the catalog's
  for that model entirely, so a model priced in config is flat. `Pricing` is no longer
  `Copy` (breaking SDK change): it is a base `Rates` plus `Tier`s, with `CacheRates`
  and a shared `PriceCatalog` beside it.
  The cache rates `caching.read_per_mtok` and `caching.write_per_mtok` are now read on a
  provider and under a model, user-only like `pricing` and resolved per rate: they
  replace the catalog's cache rates in the base and every tier, and a rate left out is
  the catalog's when the price is the catalog's, else the input rate. The budget prices a
  reply as its fresh input at the input rate, its cached tokens at the cache read rate,
  its written tokens at the cache write rate, and its output at the output rate, at the
  tier its `input_tokens` falls in; the estimate before a request cannot know whether it
  hits, so it prices all of the input at the input rate. `servo usage` gains
  `CACHE READ`, `CACHE WRITE`, and `HIT RATE` columns and `cached_tokens`,
  `cache_write_tokens`, and `cache_hit_rate` in the JSON, additively, so `schema_version`
  stays 1; a bash tool call is shown `-` or null for them and a cost with all input at
  the input rate, so nothing the model reads depends on a cache hit (`S350`). Its note
  and the cost-limit warning for a model with no price now say "no known price" since
  the catalog can price one. A cost cap now binds for models that
  were unpriced before.
  The ceiling [ADR-0029](adr/0029-publish-the-budgeting-plugin.md) recorded for cache
  pricing is lifted, and its Known Ceilings now also list tiers on catalog prices only,
  reports repricing stored usage at the prices of now, a provider named like a catalog
  provider but pointed elsewhere, and inferred prices making caps bind. `/cost` and
  `/usage` (`S74`, `S330`) stay planned.
- Delivered `S71` and `S331` under `F26`: `/system-prompt` and `/inspect` in the TUI,
  both as pages. A page is a new surface object, `FrontendServices::page(Page)`
  (`Page::text`, `Page::table` whose `PageRow`s open to a detail), defaulted to a
  refusal so existing frontends compile, drawn over everything between the title and
  the status row in the picker's frame (now shared through `list::top` and
  `list::bottom`) and specified as the Page component in `DESIGN.md`. `open_view`
  stays the name reserved for canvases. Text on a page is drawn as given, wrapped and
  never cut, with escapes and bidirectional overrides spelled out. The session
  publishes its prompt report (`SessionHandle::system_prompt`) into the cell its
  hosted handle already shares for `context`, at start, after a reload, and when tools
  are turned off; `SessionHandle::inspect` is built from the fanout's committed
  events, and the line behind each record is read verbatim from `events.jsonl`
  without the lock (`Fanout::set_log` tells the fanout where its log is). The size of
  a message is one function, `fold::sized`, shared by `context` and `/inspect`.
  `S332` and `S333` (pruning from `/inspect`) are not built: the current-turn guard
  they need exists nowhere yet, and the contract for it has not been reviewed.

## 2026-12-18

- Planned the rest of `F112`, Chat Completions field coverage, and dropped its
  `(proposed)` marker. [ADR-0041](adr/0041-capabilities-are-declared-or-read-from-the-catalog.md)
  decides that a capability is declared in config, or read per model from the
  models.dev catalog cache (`S456`), and is never probed from the endpoint; unknown
  means sent and a declaration always wins. This replaces the "sniffed once per
  endpoint and cached" wording in `S421`, `S424`, and `S425` and the matching
  sentence of [ADR-0011](adr/0011-config-shape-and-trust.md), which it amends. Reworded
  `S417` to `S421` and `S423` to `S426` to the target behavior: reasoning tokens on the
  thought line and status readout, refusal as text plus finish reason `refusal`, an
  error envelope with `quota` and `context_length` kinds and a `ContextInfo` flag for
  the meter, served model and fingerprint warnings, three reasoning echo shapes plus
  `reasoning_details`, typed `request` knobs on the model profile, `developer` role,
  `name`, audio parts as wav and mp3, and `retry-after-ms` and HTTP-date pacing.
  Updated [config](tech/config.md) (new `capabilities` keys, the string form of
  `reasoning.echo`, the model `request` object, and a sample that no longer lists model
  roles as capabilities), [providers](tech/providers.md),
  [protocols](tech/protocols.md), and [agent loop](tech/agent-loop.md).

- Delivered `F27`, themes (`S75`, `S353`, `S76`, [ADR-0033](adr/0033-themes.md)).
  Servo's colours are selectable: five built-in themes (`dark`, the default;
  `light`, what `SERVO_THEME=light` selected; `dark-high-contrast` and
  `light-high-contrast`, holding 7:1 for text; and `ansi`, which asks the
  terminal for its own 16 colours everywhere and never paints a page), a user-only
  top-level `theme` key whose environment layer is `SERVO_THEME` (any theme name, so
  `SERVO_THEME=light` keeps working) and which `-c theme=...` overrides, a TUI
  `/theme [name]` that applies live and persists the key (with no name, a picker
  that previews each theme as the cursor moves and puts the original back on Esc),
  and user theme files at `$SERVO_HOME/themes/<name>.json` that extend a built-in
  and override any role tone, code-group tone, or the page. A user theme is not
  contrast-checked; the built-ins hold their floors in tests. Selection applies on
  `restart`, and an unknown or unloadable name is a configuration error with a hint
  listing the available names.
  The page is now a thirteenth role (`Role::Page`) that a theme may paint, which
  amends the Two Fill Rule: the turn band and the selected row are the two fills
  over the page, and the page is the theme's and optional. It is painted only on a
  24-bit terminal with colour on. Fenced code takes its fourteen group tones from the
  active theme, and on a terminal without 24-bit colour code groups now fall back to
  fixed 16-colour slots where exact tones were written before. `servo run` colours
  its stream from the active theme, with no page. Breaking SDK change:
  `Palette::detect` and `Palette::paper` are replaced by `Palette::for_terminal(theme)`
  and the `Theme` type, the palette no longer reads `SERVO_THEME`, `FrontendStart`
  gains `theme`, `FrontendServices` gains `theme`, `set_theme` and `pick_previewing`, and
  `SessionManager` gains `themes` and `theme` (all with defaults). Rewrote the
  DESIGN colour section and added its Themes subsection with the computed contrast,
  documented the key, the file format, and the environment layer in the config spec,
  `/theme` in the surfaces spec, the new contract methods in the plugin system spec,
  and added the Themes reference page and the `/theme` page to the docs. Corrected
  the DESIGN prose-on-band contrast (12.70, not 12.52) and the `FrontendStart`
  listing in the plugin system spec, which named a `warnings` field the SDK does
  not have.

- Delivered the `/keybinds` screen (`F93`/`S412`), the other way to write
  `keybinds.json`. `/keybinds [filter]` opens a screen between the title and the status
  row that lists every action with the keys that run it, the context it works in, and its
  label, in the status row's order, with `Fixed` on the actions that cannot move. Typing
  narrows it by key, context, action id, or label, and an argument starts it narrowed.
  Enter on a row waits for the next key and gives the action that key alone. A key the
  loader would refuse is refused with its reason, and a key another action of the same
  conflict set holds is named with that action and asked about before it moves (Enter
  moves it, Esc keeps it), never swapped. Ctrl+R puts a row back on its default keys and
  drops its entry. Every change is written at once to `~/.servo/keybinds.json`
  (`$SERVO_HOME/keybinds.json`) by a jsonc-parser edit that keeps every comment, every
  other entry, their order, and a byte-order mark, and the write is atomic. A file that is
  not valid JSONC is left untouched and the screen names the parse error's line. The file
  is then read back through the loader, and the keys the surface answers and the
  status-row hints change on the next keypress with no restart; the file is otherwise
  still read once at startup. Only the terminal has the screen: the surface runs the
  command itself, so `FrontendServices` is unchanged and another surface's `/keybinds`
  answers that the screen is the terminal's. `/keybinds [filter]` joins `/help` after
  `/effort`; the spec's `/help` order, which had fallen behind the code, names every
  built-in again. Modal editing (`S300`) is the part of `F93` still planned. See
  [surfaces](tech/surfaces.md#tui-keymap), [design](DESIGN.md), and
  [configuration](tech/config.md).

- Delivered keybinding overrides for the terminal (`F93`/`S299`). Every key the
  surface answers is now a row of one table in `plugins/tui/src/keymap.rs`, which the
  key handlers, the status-row hints, and the picker's key line all read.
  `~/.servo/keybinds.json` (`$SERVO_HOME/keybinds.json`) moves any action that is not
  fixed: it is read once at startup, before the startup question, in the config's JSONC
  dialect, with no config key and no project file, and an entry replaces an action's
  keys while `[]` leaves it with none. A bad file is a startup warning and never a
  refusal to start. A syntax error names its line and column and keeps every default;
  an unknown name, a fixed action, or an unusable key (`Esc`, `Ctrl+C`, a plain
  character where a line is typed, a key a fixed action holds) drops that entry or key;
  an override on a key a default holds wins and names both actions; and two overrides on
  one key leave it with neither. Two default behaviors changed: while an approval
  request is up every key of the transcript now scrolls it (it was `PageUp`, `PageDown`,
  `Home`, and `End`), and a modified Enter nothing is bound to, such as
  `Ctrl+Shift+Enter`, now does nothing instead of sending or inserting a newline. Modal
  editing (`S300`) is still planned. See [surfaces](tech/surfaces.md#tui-keymap) and
  [configuration](tech/config.md).

- Delivered `F28`, editing ergonomics (`S77`, `S78`, `S79`, `S230`, `S231`, `S293`,
  `S294`, `S295`, `S327`), ahead of `M10`. The composer now remembers which bytes were
  pasted: line breaks become `LF`, a paste over 10 lines or 1,000 characters is held
  behind one `[Pasted N lines]` placeholder and expanded where the line is sent, and
  pasted bytes never make a `/` or `!` command, open the list, or count as an `@`
  mention. One completion list reads the token at the cursor: command and skill names
  after a leading `/` (`Commands and skills`), and workspace files after a typed `@`
  (`Files`), from an index read on a background thread that honours `.gitignore`. A
  sent `@path` is read by the surface, not a hook, inside the workspace and outside the
  sandbox's protected paths, and follows the line as `<file path="...">` blocks the
  transcript parses back into one `File` row each; an unreadable mention is sent
  as typed with a warning. `Ctrl+E` (no longer end of line; `End` keeps that) writes the
  line in `$VISUAL` or `$EDITOR`. `/copy [n]` copies a reply as Markdown through the
  platform clipboard tool or OSC 52 over `ssh`, and `/clear` is an alias of `/new` that
  names the session it leaves. The inline viewport and tabs were evaluated and not
  adopted, and the mouse keeps only the wheel (`S78`, `S79`; [surfaces](tech/surfaces.md#evaluated-and-not-adopted)).
- Added person-run shell commands ([ADR-0030](adr/0030-person-run-shell-commands.md),
  `S294`). A typed `!command` runs through the session's executor for the person,
  outside any turn, by a new defaulted `SessionHandle::run_shell`. Three new events,
  `shell.started` and `shell.finished` (committed) and `shell.output` (transient), fold
  to one user message, `<shell command="...">` around the result, with its own message
  id so `context.edit` can drop or summarize it; no `ToolBefore` or `ToolAfter` hook
  runs, host redaction does, a sandbox denial asks through the same approval box, and a
  resume closes a start that never finished. A log holding the events does not open in
  an older build, the cost `ADR-0018` accepted for approval events.
- Delivered `F12`, the budgeting plugin (`S31`, `S32`, `S33`, `S328`, `S329`,
  [ADR-0029](adr/0029-publish-the-budgeting-plugin.md)), closing the `M15` exit-gate item
  that enforces a budget plugin. Config reads explicit `pricing` (USD per million input
  and output tokens, both required, user-only) under a provider and under a model, the
  model's winning; the host hands the table to plugins as `HostContext::pricing()` and
  the model in use as `SessionCtx::model()`. `servo-agent-plugin-budgeting`, the
  twelfth published crate, counts `turns`, `requests`, `tokens`, and `cost` over the
  whole session under `budgeting.limits`, rebuilding the totals from the session's own
  `events.jsonl` so a resume cannot reset a cap, and stops a turn or request from a
  hook. With `budgeting.predictive_stopping` (default on) a request whose estimated
  input would cross `tokens` or `cost` is refused before it is sent; output is
  unknowable, so a reply can still overshoot. A cost limit on a model with no price
  warns and leaves the other limits enforced, and a log the plugin cannot read stops
  the turn rather than lapsing the cap. A turn the plugin stops exits `4` from `servo run`
  and the headless frontend (`TurnOutcome` gained `stopped_by` and became
  `#[non_exhaustive]`), with the reason and how to resume on stderr. A trusted project
  may tighten a budget but not loosen it, as with `sandbox`. `servo usage` reports
  stored sessions by UTC day and model. A reminder that told the model what was left
  was dropped by owner decision, because budgets are for the user, not the model.
  Retargeted `S290` (`--max-turns`) to `budgeting.limits.requests`, since a headless
  run is one Servo turn; it stays open with `S74` and `S330`.
  Prompt caching (`F102`) reports cached tokens inside `input_tokens`, and the budget
  prices `input_tokens` in full at the input rate, so a cost cap overstates a provider
  that bills cache reads for less and understates one that bills cache writes above
  the input rate; cache
  rates (`caching.read_per_mtok`, `caching.write_per_mtok`) and the hit rate in
  `servo usage` moved to a new `S468` under `F118`, and the ceiling is recorded in
  [ADR-0029](adr/0029-publish-the-budgeting-plugin.md).
- Completed nested cancellation and recovery (`F6`, [ADR-0027](adr/0027-settle-descendants-on-resume.md)).
  Interruption propagates to the child turn a parent is waiting on (`S16`). A hosted
  command is now stopped when its call's turn is cancelled, not only when its shim hangs
  up, so a shim that ignores SIGINT or was put in the background no longer holds the
  child; an abandoned `ask` interrupts the turn it started (and one still queued behind
  another never starts), as a dropped `spawn` already did; and the rule repeats at every
  level because each child has its own dispatcher. The shim of an interrupted call is
  told "the call was interrupted". Replaced the stale known gap in the
  [plugin system](tech/plugin-system.md) with the rule and dropped the deferral in the
  interactive requirements.
  Resuming any session now settles the whole tree below it (`S17`). The resumed
  ancestor, not the child, stops the process groups every descendant left running before
  anything that can fail, records each in its own log as `command.reaped` with a new
  `session_id` (the descendant's own log keeps its own groups without one), and then
  closes each descendant's open turn, ancestor first, so a child a crash left no longer
  lists as `active`. The call that was waiting on a child says
  whether the child's work was stopped, could not be confirmed stopped, or only had its
  turn closed, instead of "may have finished". `servo run -r`, `servo session resume`,
  and the terminal's resume of the latest take the newest session a person started and
  skip every session that has a parent; children stay listed and resume by id while the
  session that started them is stored. Breaking: `Session::resume` takes a
  `ResumeFindings`, `recovery_with` takes the descendants, `StoreError::NothingToResume`
  is a struct variant, and `command.reaped` and `ReapedRecord` gain `session_id`. A
  resume of a user fork (`F7`) walks only the children the fork started itself, not the
  `child.spawned` records it copied from its source, which are the source's to settle.
  Amends [ADR-0008](adr/0008-reconcile-an-orphaned-command.md) and
  [ADR-0009](adr/0009-record-a-reaped-command-in-the-log.md).

- Delivered `F14`, image and document inputs. A person's message can carry PNG, JPEG,
  GIF, WebP, and PDF files: each is checked by its first bytes, stored as a blob before
  anything is committed, and cited by `user.message` as an `image` or `document` part
  ahead of the text. `ContentPart` is now non-exhaustive and `ModelRequest` carries the
  bytes beside the messages in a never-serialized `media` map (a breaking SDK change);
  `chat_completions` sends them as `image_url` and `file` data URLs with no new encoder
  version. `providers.<name>.capabilities.parts` and its per-model form (user-only) pull
  the `parts` declaration forward from `S425`: a kind it rules out refuses a new
  attachment, becomes a note for one already in the history, and earns one `attachments`
  warning per turn, while an undeclared model is sent everything and a refused request
  earns a hint naming the key. Replay reads attachments back by hash and a fork copies
  them. `servo run --attach` (`S471`) and a dim row per file in the TUI (`S472`) are the
  surfaces; attaching from the TUI stays in `S229`. Redaction is a text pass and never
  reads a file.

- Delivered `F105`, command surface conventions (`S377`, `S378`). `list` now answers
  wherever `ls` did alone (`servo session|skill|plugin`, `/plugin`, `/permissions`),
  and `ls` leads on every page, `servo config` included. Every command-line verb is
  declared once in `cli/src/verbs.rs` with its aliases and the help page it opens;
  the parser and `servo help <path>` resolve through that table, so a spelling the
  parser takes is one help can be held to. One inventory test fails a verb that lacks
  the whole of its `ls`/`list` or `rm`/`remove`/`delete` family, is not listed with a
  help line and its `(alias: ..)` note, or is listed with no table row, and it checks
  every slash command in the build for a summary and the `quit`/`exit` pair. A slash
  command's sub-verbs are matched inside its own `run`, so each command's tests pin
  them; a defaulted `SlashCommand::verbs()` is the upgrade path. No SDK, ADR, or
  config change.

- Delivered `F7`, durable user forks. `SessionStore::fork` copies a session's log up
  to a finished turn (any reason; the cut keeps what was committed after the turn
  until the next question) into a new depth-0 session in the same directory, with
  its own copies of the blobs and saved outputs the kept records cite and
  `forked_from` {`session_id`, `turn`, `seq`} on its `session.created` and in
  `meta.json`. The source is read without its lock and never written. `servo
  session fork <id> [--at <turn>]` and `/fork [turn]` (which switches to the fork)
  are its surfaces, through a new defaulted `SessionManager::fork`; a child session
  is refused so a fork can never run on a wider grant than its source.

- Added `/rename <name>` and `servo session rename <id> <name>` (`S470`, under `F7`;
  `S61` keeps archive and unarchive). A name is a committed `session.renamed`, a new
  event: the latest is the session's title, ahead of the first message, and a
  rebuilt `meta.json` reads it. `SessionHandle::rename` (defaulted, so a child
  refuses) commits it through the hosted handle without waiting for a running turn;
  `SessionStore::rename` opens a stored session under its lock and appends it. A
  name is not activity, so it moves neither `updated_at` nor the log tail that dates
  a session. A fork's listing mark is now `(forked)`, with the source and turn left
  to `forked_from` in `--json`.

- Added automatic session titles (`S458`, under `F7`). With `session.auto_title` (new,
  default on, the first key of the `session` root), the first message of a new session
  is sent as one tool-less request to the `model.summarizer` role (the default model
  when unset) and the answer is committed as a `session.renamed` with
  `generated: true`. It is a direct provider call from core, not a child session, so
  nothing is stored beyond its result; it runs beside the turn, gives up after 30
  seconds, and a failure is silent. A person's name always beats a generated one:
  `session.renamed` gained `generated?`, and `Providers::resolve_summarizer` and
  `Config::resolve_role` give a summarizer on another provider its own endpoint and
  key instead of the default role's overrides.

- Corrected the roadmap IDs in the unsupported `messages` api hint: it named `F13`/`S361`
  (secrets and the planned `/provider` command) where the Anthropic Messages provider is
  `F9`/`S23`, in the error text, `providers.md`, and `config.md`.

- Aligned `S362` (provider management) with the key sources config has today: a stored key
  lives under `provider/<name>` and config holds `api_key_env` or `api_key_secret`; the
  reported key source is keychain or environment, since no file source is defined.
- Implemented configuration commands (`F89`, `S285`, `S286`, `S287`, `S325`,
  [ADR-0023](adr/0023-config-commands-and-overrides.md)): `servo config
  get|set|list|unset|edit` reads and writes only the user config file, editing one
  key through jsonc-parser's CST so comments and formatting survive, validating
  the whole candidate file before a write, and reporting when a running servo
  applies each change (`after /reload`, `next session`, `restart`). A global
  `-c key=value` overrides a key for one invocation, above the environment and
  below the dedicated flags. Both are refused under `SERVO_BASH`. `servo sandbox
  status` now names the source of a config error. Updated the config, surfaces,
  and architecture specs and the roadmap.
- Added `/config` to the terminal surface (`S352`), closing `F89` and the `M5`
  exit-gate item for managing configuration from the CLI and slash surfaces: it
  lists, reads, sets, and unsets the user config through the session manager
  with the same validation and timing report as `servo config`, and never
  applies a change to the running session.

- Drew loaded skills as one row in the terminal (`F49`, `S462`): the turn a skill's
  slash command sends now opens with a `<skill name="...">` tag and shows as
  `Loaded 1 skill: <name>`, as does a successful `skill load <name>` the model
  runs, and a condensed group says `Thought for 10.0s, ran 4 commands, loaded 2
  skills`. The model still receives the whole skill.
- Fixed warnings from `/new` and `/resume` showing as plain output (`F49`, `S461`):
  a command gives warnings through the new `FrontendServices::warn`, which the TUI
  draws as a warning note, and the skipped-session text is bare so the surface adds
  the one label. The manager now says the process-wide warnings (plugins, config,
  prompt budget, shadowed commands) with the first session it opens only, so a new
  session does not repeat what the interface said when it opened.
- Tidied how skills and `/help` read in the terminal (`F49`, `S460`, `S439`, `S461`): a skill's slash command shows only its `argument-hint` (cut to 30
  characters) and no `[args]`, its description is cut at a word, it is a command of kind `Skill`
  (`SlashCommand::kind`, `CommandDoc::kind`) that the command list marks `[Skill]` and
  `/help` lists in a table of its own, `/help` keeps every row on one line (cutting the description to the terminal's
  width), `/plugin` is spelled `/plugin [command]`, and the warnings a session
  opened with clear when the first line is sent to the model. `session inspect
  --system-prompt` says the budget warning once and no longer repeats plugin load
  warnings.
- Added the `argument-hint`, `disable-model-invocation`, and `user-invocable`
  skill frontmatter fields (`F49`, `S459`): the hint is what `/help` shows after
  `/<name>`, a skill held back from the model is left out of the prompt block, the
  model's `skill ls`, and its `skill load` (refused with a pointer to the slash
  command), and a skill only the model may load gets no slash command. A value
  that is not true or false skips the skill and names the field. Updated the
  roadmap, ADR-0024, the extensions and surfaces specs, and the docs.

- Implemented automatic worktrees (`F101`: `S341`, `S342`, `S343`, `S344`, `S368`,
  `S369`, and the new `S457`, [ADR-0028](adr/0028-worktree-plugin.md)): the
  `servo-agent-plugin-worktree` crate joins the published set and registers
  `/worktree` and `/branch`; `servo run --worktree[=NAME]` and `--no-worktree`;
  `worktree.root` and `worktree.auto` replace the reserved `session.worktree_root`;
  `SessionManager` gains `CreateOpts::worktree`, `before_first_send`, `holder`, and
  `remove_worktree`, and `SessionHandle` gains `cwd`; the store probes a session's
  lock without waiting; a created worktree copies its source's trust decision;
  `servo session ls` gains a `BRANCH` column. `F101` no longer waits on `F8`, which
  now follows it. Updated the roadmap, architecture, config, surfaces, sessions,
  plugin, and quality specs, and the ADR index.

- A worktree Servo draws a name for now reads `<adjective>-<noun>-<3 lowercase hex
  characters>` from a fixed word list (`mechanical-dragon-7d2`) instead of eight
  random lowercase characters, and gets the new `worktree.default_prefix` setting
  (default `"agents"`) as a leading path segment, so the worktree and its branch
  land under `agents/` unless the setting is emptied. The prefix applies only to a
  drawn name, never one given explicitly, and is checked against the same
  character rules. Updated the config and surfaces specs.

- `/compact` can be cancelled: `SlashCommand::cancellable` (default `false`) lets a person
  cancel a slow command with Esc or Ctrl-C, the terminal surface races such a command
  against a wait that keeps drawing and drops it on a cancel (which stops the summarizer
  child), and other keys typed meanwhile are ignored.
- Implemented prompt caching (`F102`, `S346`–`S351`): `providers.<name>.caching.mode`
  and the model's own override choose how an endpoint's cache is fed (`prefix`,
  `markers`, `none`), `markers` puts `cache_control` breakpoints on at most three
  messages and `model.request.cache_markers` records the fact so a replay builds the
  same bytes, `Usage` gains `cache_write_tokens` read from the three spellings
  gateways use, and everything that rewrites the prefix says so where it happens
  unless the mode is `none`. The mock endpoint's `extends_previous` assertion holds
  every request to the previous one through tool rounds and a resume. Hit rate and
  discounted cost moved to the cost surfaces (`S74`, `S328`, `S330`, with the
  cache rates of `S468`), because a surface the model reads cannot show whether a request hit
  without breaking `S350`. The `messages` api hint now names `F9`/`S23`, and the
  prompt's `date` is documented as the day it was rendered, which a resume renders
  again.

## 2026-12-17

- Added the MCP client (`F50`, `S134`-`S136`, `S241`, `S306`-`S308`, `S357`,
  `S465`-`S467`, [ADR-0025](adr/0025-mcp-client.md),
  [ADR-0026](adr/0026-publish-the-mcp-plugin.md), [MCP client](tech/mcp.md)): the
  `mcp` plugin (`servo-agent-plugin-mcp`) turns each server in the top-level
  `mcp.servers` map, which replaces the config spec's array placeholder, into one
  `mcp-<server>` command with the server's tools as subcommands. It connects over
  stdio, Streamable HTTP, and legacy SSE through `rmcp`, and runs the OAuth flow
  for remote servers, keeping credentials in the secret `mcp/<server>`. Servers
  run on the host, outside the sandbox: user config and a trusted project's config
  are the boundary, and the nearest definition of a name wins whole. Four additive
  SDK seams carry it (`Command::help`, `PluginConfig::layers`,
  `Registry::secrets`, `SessionManager::edit_plugin_setting`). The `add` and `rm`
  verbs of `servo mcp` and `/mcp` may write a trusted project's `.servo.json`
  (amending [ADR-0011](adr/0011-config-shape-and-trust.md)), and the `macos`
  executor write-protects every `.servo.json` under the working directory and from
  the project root down to it (amending
  [ADR-0015](adr/0015-macos-containment-policy-and-egress.md)). That protection is
  defense in depth with a known limit: a sandboxed command can build a directory
  tree outside the workspace and rename it in, as it can with the `.git`
  protections. `servo-agent-plugin-mcp` becomes the eleventh published crate, and
  `scripts/publish-crates.sh` and the release skill gain it. Updated the plugin
  system, config, extensions, and agent loop specs, the architecture, the ADR
  index, and the roadmap.
- Implemented skills (`F49`, `S133`, `S240`, `S305`, `S463`, `S460`,
  [ADR-0024](adr/0024-publish-the-skills-plugin.md)): the `skills` plugin finds
  `SKILL.md` directories per the Agent Skills specification in configurable
  global and project directories (project ones only for a trusted project), lists
  them in the prompt, and adds the `skill` command (`skill load <name>` prints the
  first 200 lines, the path, and the other files; `skill ls` reports what was
  found, shadowed, and skipped), a yielding `/<name> [args]` slash command per
  skill, and `servo skill [ls|load]`. Plugins now register with a `HostContext`,
  can report warnings, and slash commands can yield and submit a turn. Agent
  definitions moved from `S305` to new `S464` under `F54`, and
  `servo-agent-plugin-skills` is the tenth published crate. Updated the
  roadmap, architecture, plugin system, configuration, surfaces, extensions, and
  quality specs, and the docs.
- Renamed `F48` to "Context files" and specified the `context_files` plugin: the
  top-level config entry replaces `agent-files`, the default root files gain
  `CONTEXT.md`, `nested` becomes `read_nested`, `S442` moves under
  `context_files.instruction_files`, and new `S469` adds Cursor-style `*.mdc`
  rule files under `context_files.rule_files` in four modes (always, glob,
  described, manual). Context files load even when project trust is declined.
- Made config keys and plugin ids underscore-joined
  ([ADR-0021](adr/0021-underscore-config-keys-and-plugin-ids.md)): the id shape
  in `Manifest::is_valid_id` is a breaking SDK contract change that affected no
  shipped id; command, slash, and frontend names stay hyphenated.
- Made `servo-agent-plugin-context-files` the ninth published crate
  ([ADR-0022](adr/0022-publish-the-context-files-plugin.md)), between
  `servo-agent-plugin-compaction` and `servo-agent` in the publish order.
- Fixed review findings on model-managed context and compaction: a summary is redacted
  before it is committed; a child role on another provider keeps that provider's own
  endpoint and key; `ChildSpec::without_tools` offers the summarizer no tool and
  `Spawned::end` says whether its reply was cut off or interrupted, both of which now
  refuse a compaction; abandoning a `spawn` interrupts the child; a second compaction
  folds the earlier summary into the new one (`servo_agent_sdk::summaries`); `context
  usage` shows `pinned, out of view` and lists the edits with their summary text; the
  meter and the compaction reading are dropped when they no longer describe the context;
  the last usage reading survives a reply that reports none; and the models.dev fetch
  streams under its size limit, records each attempt so an unreachable catalog is tried
  once a day, saves through a unique temp file, and refreshes a stale cached window.
- Closed `M3`: the last two exit-gate items, the approval-gated escalation and
  plugin enable/disable with reload, are checked against the real-binary TUI
  E2E tests, and the milestone drops its `proposed` marker.
- The `macos` executor lets a linked worktree commit (its own git directory and
  the shared objects, refs, logs, and packed refs), and write-denies every
  other worktree's configuration and pointers. Updated
  [ADR-0015](adr/0015-macos-containment-policy-and-egress.md) and the executors
  spec.
- Implemented sandbox escalation and approvals (`F36`, `S102`, `S103`, `S104`,
  `S370`, `S73`, [ADR-0018](adr/0018-sandbox-escalation-in-the-tool-path.md)):
  a command the sandbox refused is recorded as `approval.requested` and
  `approval.resolved`, answered by the person or the headless policy
  (`permissions.approval.headless`, `servo run --approve`), and rerun at most
  once with a narrow grant or unsandboxed. The `macos` executor reads refusals
  from the kernel log, the TUI adds the approval box and `/permissions`, and
  `sandbox.network.mode = "open"` now resolves host names. Updated the
  executors, protocols, plugin, sessions, agent loop, config, surfaces, quality,
  and extensions specs, the PRD, architecture, and roadmap.
- Implemented model-managed context (`F10`, [ADR-0019](adr/0019-model-managed-context-by-edits-and-priority-selection.md)):
  `context.edit` is a committed event folded onto `SessionSnapshot.edits`; the SDK's
  `core.edits` policy applies it live and after a resume; the removable
  `servo-agent-plugin-context` plugin adds `context usage|drop|summarize|pin|unpin`
  and a `[context <percent>%]` meter on tool results (first reached at 50%, then every 10%); `SessionHandle::context` and
  `edit_context` let a command read and edit the context; and
  `providers.<name>.models.<id>.context_window` states the model's window. Host
  context-policy selection now takes the highest manifest priority instead of
  preferring `identity`, so disabling the plugin that supplies the policy in use is
  no longer refused. Recorded in the protocols, plugin-system, config, sessions,
  architecture, and quality specs.
- Implemented compaction (`F11`): the removable `servo-agent-plugin-compaction`
  plugin adds `/compact`, a `compaction` policy that wraps `core.edits`, and optional
  automatic compaction (`compaction.auto`, `compaction.auto_threshold_percent`) that a
  `TurnStart` hook starts when the last reply came within the threshold of the model's
  window. A summarizer child on the new `ChildSpec::model_role` summarizer role writes the
  summary; a failure commits nothing. Supporting contracts: `SessionCtx::session()` and
  `warn()` give a hook the session's handle and a warning channel, `Manifest::hook_timeout_s`
  lets a plugin declare a longer default hook timeout, and `SessionHandle::context_text`
  reads messages as text. A model's context window now falls back to a cached models.dev
  catalog (`S456`, moved forward from `F118`/`S447`) when `context_window` is unset.
- Made `servo-agent-plugin-context` and `servo-agent-plugin-compaction` the seventh and eighth published crates
  ([ADR-0020](adr/0020-publish-the-context-and-compaction-plugins.md)): the CLI links
  them unconditionally, so they set `publish = true`, ship their own `LICENSE.md`, and
  join `scripts/publish-crates.sh` and the `release` skill between
  `servo-agent-plugin-sandbox` and `servo-agent`. Updated the published-set records and the
  architecture, quality, and roadmap specs.
- Tightened the roadmap's wording without changing any ID, status, or
  dependency: the preamble became a short reading guide, and the long delivered
  slices keep their contract and drop rationale that `DESIGN.md` and the
  surfaces spec already carry.
- Split two slices that held delivered or near-term features open behind later
  work: `S100` now covers only the command path and is checked, closing `F35`,
  with the job path verified by new `S455` under `F33` and persistent shells by
  `S97`; `S202` (native Windows packaging) moved from `F75` to new `F120`, an
  optional feature beside `F41`.
- Corrected roadmap drift: `S213` and `F81` are checked because all six crates
  are on crates.io as of `0.3.0`, the trust and secret-redaction exit-gate items
  cite their end-to-end evidence, `S372` no longer pins `0.1.0`, the Deferred
  note places `F12` in `M15`, and closed features no longer carry a priority.
- Added end-to-end coverage of reasoning effort (`F87`) to the quality spec and
  corrected `S277`, which named a thinking budget no encoder sends.
- Made `servo-agent-plugin-sandbox` the sixth published crate
  ([ADR-0016](adr/0016-publish-the-sandbox-plugin.md)): the CLI links it
  unconditionally, so it sets `publish = true`, ships its own `LICENSE.md`, and
  joins `scripts/publish-crates.sh` and the `release` skill between
  `servo-agent-plugin-secrets` and `servo-agent`. Updated the published-set
  records, architecture table, quality spec, roadmap, and docs.

## 2026-12-16

- Implemented secrets (`F13`): the removable `servo-agent-plugin-secrets` plugin
  contributes an OS keychain store, redactor, and redaction hooks, `servo secret [ls|set|get|rm]`
  manages stored names, `api_key_secret` and the default `provider/<name>` name
  resolve provider keys, and `secrets.disabled` turns the plugin off. Provider
  references and commands spawned by the bash tool are guarded by `SERVO_BASH`
  (`S454`). The [config](tech/config.md), [surfaces](tech/surfaces.md),
  [quality](tech/quality.md), and [plugin](tech/plugin-system.md) specs record
  the contract. Review fixes moved the index to user-scoped
  `~/.servo/secrets-index.json`, made host boundaries enforce redaction
  independently of hooks (including child spawn specs and cancellation), and
  added rollback, concurrency, terminal-restore, and fixture-isolation guards.
- Merged `origin/main` (`3d6c1a7`) into the secrets branch. Adopted top-level
  plugin config entries (`tui.disabled`, `secrets.disabled`), the fixture
  binary in `servo-agent-e2e`, the versioned documentation site, and the
  OIDC crates.io release workflow. Added
  [ADR-0013](adr/0013-publish-the-secrets-plugin.md) to publish
  `servo-agent-plugin-secrets` as the fifth crate.
## 2026-12-14

- Implemented macOS containment (`F35`, `S98`/`S99`/`S101`/`S303`/`S304`/`S354`, [ADR-0015](adr/0015-macos-containment-policy-and-egress.md)): The base `servo-agent-plugin-sandbox` (plugin id `sandbox`) registers the `macos` executor (`sandbox-exec` Seatbelt profiles with protected credential paths, workspace/session/temp writes, network `off`/`allowlist`/`open`, and the session's dispatcher Unix socket), selected through registry executor factories and defaulting to `macos` on macOS and `none` elsewhere. `sandbox.network` allowlists use a loopback HTTP/CONNECT broker with per-command credentials and metadata-only denial audit (`plugin.event` plus `0600` `network-denials.jsonl`). A project `.servo.json` may narrow but never widen the effective sandbox. `servo sandbox status [--json]`, TUI `/sandbox`, and `SessionHandle::sandbox` report posture, including that hosted commands run outside containment. `S100` stays open until job and persistent-shell paths ship. Updated `ADR-0007`/`ADR-0008`, the executors/config/protocols/plugin/sessions/quality/architecture specs, and the roadmap.
- Reconciled the milestone gates with feature commitment status: kept the
  uncommitted session RPC (`F65`) and editing ergonomics (`F28`) assigned to
  `M10` without gating it, dropped the stale `proposed` marker from gate feature
  `F71`, and marked the deferred Harbor benchmark and FreeHand parity features
  (`F62`, `F63`) as deferred.
- Merged `main` into the roadmap rework. Kept the delivered `F114` (transcript
  holding still) and `S433` (fast-streaming transcript readability) from main,
  renumbered the proposed plan-mode feature to `F116`, and assigned the coverage
  slice the next free ID, `S445`.
- Split every milestone exit gate into nested checklist items under its
  milestone bullet. The delivered `M1` and `M2` gates are checked; proposed
  milestones are unchecked, and the milestone intro now reads the exit gate as
  a checklist.
- Moved the CLI-versus-slash command structure rules out of the roadmap and into
  [`tech/surfaces.md`](tech/surfaces.md#command-structure): the pairing policy,
  the ship-once exceptions, `/theme` as a convenience over
  `/config set theme`, and the alias convention. The roadmap now points at that
  contract, and `S269`, `S353`, and `S377` keep only their delivery outcomes.
- Applied owner priorities `(P1)`–`(P5)` to every open feature and split the proposed milestones into 13 smaller outcome groups: `M3`–`M10` and `M13`–`M17` (`M11` and `M12` remain retired and unused). Ordered by priority: `M3` trusted core including `F81`; `M4` context and instructions; `M5` configuration, distribution, and performance; `M6` turn control and recovery; `M7` delegation and fork isolation with `F7`/`F8` pulled forward for `F101` and `F54` after `F6`; `M8` providers and inputs; `M9` extensions and policy with `F53` after `F81`; `M10` session operations and controls; `M13` automation and review; `M14` desktop surface and review; `M15` quality, diagnostics, and coverage; `M16` portability and language SDKs with `F80` pulled forward for `F82`/`F83`; and `M17` optional clients and surfaces. Milestone **Requires** gate only core outcomes; proposed, conditional, or ADR-first features keep a primary home without gating. Features under epics are sorted by milestone. Moved `S214` to `F53`, made `F65` precede `F61`/`S168`, and moved the persistent-shell latency metric to `F34` as `S444`.
- Reorganized the roadmap (`spec/ROADMAP.md`) and closed `M2`: deferred the first live Harbor baseline (`S173`) and FreeHand parity (`F63`), made `M2` require only `F15` and `F22`, and recorded the deferral. Committed the remaining gate features by dropping the `proposed` marker from `F7`, `F11`, `F12`, and `F71`; `F112` remains a separate proposal. Briefly split overloaded `M4` into `M11` (providers and context) and `M12` (SDK distribution), an interim split later retired when the priority pass regrouped the milestones as `M3`–`M10` and `M13`–`M17`; moved `F9`, `F10`, `F102`, `F103`, `F94`, and `F81`–`F83` with their dependencies, and moved `F47`, `F87`, and `F104` earlier into `M3`. Resolved duplicate slice IDs by assigning `S433`–`S440` to the later copies, updated stale references, and ordered features under each epic by milestone.
- Implemented local diagnostic log (`F104`, `S374`–`S375`): `logging.level`
  (default `info`) and `logging.include_content` (default `false`) form a
  user-only config block, with `SERVO_LOG_LEVEL` overriding only the local level.
  `<servo_home>/logs/servo.log` records one line per committed event and hook
  boundary after the durable write succeeds, using the shared F16 redaction
  policy and content allowlist. Files rotate by local date under an advisory
  lock into `servo.log.YYYY-MM-DD` and retain the active file plus six newest
  archives. A logging failure latches the file sink and reports the fixed
  `logging.file` warning once without failing a turn; `S376` remains deferred to
  `F90`. The [config](tech/config.md), [sessions](tech/sessions.md), and
  [quality](tech/quality.md) specs record the contract.
- Automated crates.io publishing for GitHub Releases (`F81`, `S452`, `S453`): only the
  four crates named in [ADR-0010](adr/0010-publishable-crates.md) set
  `publish = true`; `servo-agent` is now a library plus thin `servo` binary with
  no test-only dependencies, and the fixture-enabled `servo-fixture` binary
  moved to the unpublished `servo-agent-e2e` crate. The new release workflow uses
  a protected `release` environment and GitHub OIDC exchanged for a short-lived
  crates.io token instead of a stored secret, and `scripts/publish-crates.sh`
  publishes the four crates in dependency order, skipping versions already in
  the sparse index and waiting for each to appear. The crate version comes from
  the release tag (`vX.Y.Z`, or `vX.Y.Z-rc.N` for a GitHub prerelease) through
  `scripts/set-release-version.py`, which rewrites the workspace version,
  internal dependency constraints, and lockfile before publishing and extracts
  the released `## [<version>]` section of `CHANGELOG.md` into
  `cli/changelog/<version>.md` for the binary's embedded `/changelog` snapshot. The `0.1.0`
  bootstrap remains a manual owner step because Trusted Publishing requires each
  crate to exist; [ADR-0012](adr/0012-publish-releases-with-oidc.md) records the
  decision and the release specs record the setup steps.
- Resolved the review on stored-request replay. `model.request` now carries
  `messages_blob` and `tools_blob` when a `ModelRequest` hook rewrote the message
  list or the tool list, and replay sends those instead of the transcript and the
  built-in schema, so a hook-rewritten request re-encodes instead of failing
  verification: "including hook changes" now holds for every input a hook can
  change. A blob reference is checked to be sixty-four lowercase hex digits
  before it is joined to `blobs/`, so a hand-edited record cannot point a reader
  at a path outside the session (`/dev/zero`, a FIFO, another file) where a read
  could hang or exhaust memory before any hash was compared. The inspector escapes
  control characters in the metadata it prints and in a refusal's two lines, with
  the verified body still verbatim, and the loop now strips escape sequences from
  the tool-result notes it writes itself — a shell error naming a path with a
  carriage return, an argument parse failure — so the live transcript and the fold
  agree and the next request replays. The [sessions](tech/sessions.md),
  [protocols](tech/protocols.md), and [agent loop](tech/agent-loop.md) specs state
  each of those contracts.
- Implemented stored-request replay (`F22`, `S57`–`S59`):
  `servo session inspect request <session> <seq>` reads the committed
  `model.request`, rebuilds the request from the recorded inputs (prompt from the
  blob `system_prompt_sha256` names, messages from the fold of the earlier log
  checked against `message_ids`, the `bash` tool, and the recorded `params`),
  re-encodes it, and prints the wire body with the recorded and recomputed
  fingerprints only when the bytes and length agree. Every way the record can
  fail to replay is its own refusal with no body printed: no event at that `seq`,
  an event that is not a `model.request`, an `api` this build has no encoder for,
  an `encoder_version` it has no frozen encoder for, a missing, altered, or non-text prompt
  blob, a cite the log disagrees with, and a fingerprint or length mismatch. The
  reading takes no writer lock and leaves a torn tail alone, so a session another
  process is running is inspectable; the encoder's `extra_body` is the one input
  the recipe does not carry, which surfaces as a mismatch rather than a verified
  body. The replay lives in `servo-agent-core` and the binary arm only resolves
  the session and prints it; an end-to-end test holds a live writer with `flock`
  and inspects its request while the turn is still in flight, and the [sessions
  spec](tech/sessions.md), [surfaces](tech/surfaces.md), and
  [inspectability requirements](product/requirements.md#inspectability) carry the
  contract.

- Implemented full response inspection (`F84`, `S222`–`S223`):
  `servo session inspect response <session> <seq> [--json]` reads the committed
  `model.response` without the writer lock, requires a valid `sha256:` blob
  reference, verifies the blob hash and parsed-reply parse, and reconciles text,
  reasoning, tool calls, finish reason, and usage against the event before
  printing anything. The report states parsed-reply fidelity explicitly and that
  provider wire bytes are not stored; `raw_blob` remains the legacy wire key for
  the parsed reply. New parsed-reply blobs record reasoning when present and the
  effective finish reason, while verification keeps compatibility with older
  blobs and interrupted replies whose stored finish was null. Malformed, missing,
  altered, mismatched, or non-response targets are refused with a two-line
  failure and no output. The lookup lives in `servo-agent-core`, the CLI only
  resolves the session and renders text or JSON, and end-to-end coverage inspects
  a stored response from a real `servo run`. The [sessions spec](tech/sessions.md),
  [surfaces](tech/surfaces.md), [protocols](tech/protocols.md), and
  [inspectability requirements](product/requirements.md#inspectability) carry the
  contract, and the response-fidelity open question is resolved and removed.

## 2026-12-13

- Decoded the deprecated Chat Completions `function_call` reply (`S422`). An
  older vLLM, Ollama, or LM Studio that answers with `message.function_call` or
  `delta.function_call` and ends with `finish_reason: "function_call"` now
  yields the same tool-call delta as `tool_calls`, under the stable id
  `call_legacy_0`, so the loop executes the call instead of ending the turn with
  an unexecuted one. Modern `tool_calls` wins when one reply carries both; a
  mixed stream follows the shape that carried the first call. The deprecated
  ending is recorded as `tool_calls`, while other unknown reasons stay verbatim.
  The encoder and its version are unchanged. This completes `M1`'s last exit
  gate, so the milestone is checked in the roadmap.

- `servo --version` (and `-V`) prints `0.1.0 (aarch64-apple-darwin)` from a
  `cli/build.rs` that records the compiled-for triple at build time, so the line
  costs nothing at run time and never consults config, credentials, or the
  network (S372). The version comes first, with no program name in front of it,
  so `servo --version | cut -d' ' -f1` is the version to compare. This is the one
  version string `/changelog` and `servo doctor` report.

- Prepared the crates for crates.io ([ADR-0010](adr/0010-publishable-crates.md)):
  everything is prefixed `servo-agent` because `servo` belongs to Mozilla, so the
  CLI crate is `servo-agent` while its `[[bin]]` stays `servo`, and
  `cargo install servo-agent` installs the whole thing — the TUI is now a
  default-on feature of the CLI rather than a required dependency, so a build
  without it compiles neither ratatui nor crossterm. The two MIT crates merged
  into `servo-agent-sdk` at [`sdk/`](../sdk), with the protocol modules under
  `servo_agent_sdk::protocol` and re-exported at the root; they share no public
  name, so one crate is one import path instead of two names versioned in
  lockstep. The palette moved from the TUI into the SDK and dropped its ratatui
  dependency, which relicenses it MIT: it describes the wire's roles and a
  second frontend needs it as much as the first. Versions are `0.1.0`
  workspace-wide with matching requirements on the path dependencies, nothing
  flips `publish`, and `task check` now type-checks the CLI with
  `--no-default-features` so frontend removability is held by the gate rather
  than by reading manifests.

- Added line coverage to the gate (`F107`). `cargo llvm-cov nextest` runs the
  same selector as `task test:unit` and [`check-coverage.py`](../scripts/check-coverage.py)
  gates each crate against its own floor — 95% for `servo-agent-core`, 85% for the
  rest — because a workspace total lets one crate's loss hide behind another's
  growth. `servo-agent-fixture-plugin` is reported without a floor: it exists to be
  installed by tests, so its lines are the fakes its own tests have to declare
  and its real behaviour belongs to the end-to-end suite. The report goes to the
  run summary and an artifact rather than to a third-party service, and
  `task coverage` reproduces it locally. The measurement replaced the plain test
  job instead of joining it: it runs the suite the `Test` job already ran, so a
  separate uninstrumented job would build the workspace twice to run the same
  assertions. The run leaves profile data and a separate step writes the reports
  from it, so a failing test still lands a table and an artifact.

- Answered the PR review on the delivery checklist: `/theme` is described as a
  slash convenience over `/config set theme <value>`, `M10` requires `F11` and
  `F12`, the config commands write every user-config key including the ones `S43`
  refuses in a project override, the turn limit is the budgeting plugin's
  (`F12`, exit code `4`) rather than a core cap, `Ctrl+Enter` is the inverse-mode
  submit while `Shift+Enter` keeps inserting a newline, and `F78`/`S206` are
  checked with the [CI workflow](../.github/workflows/ci.yml) as evidence.
- Corrected four technical claims: the dispatcher is one socket per session that
  hosts commands (a child gets its own, or none), the
  [config](tech/config.md) example no longer configures the uninstalled `jobs`
  plugin, `meta.json` is the rebuildable cache while blobs and spill files hold
  the only copy of their content, and [`tool.finished`](tech/agent-loop.md) carries
  the inline result rather than the whole output. [ADR-0007](adr/0007-sandbox-as-pluggable-executor.md)
  cites `F35`, `F39`, `F40`, and `F36` instead of milestone numbers.
- Fixed the surface conventions that the review caught: `task spec:validate` now
  forwards `{{.CLI_ARGS}}`, and the [README](../README.md) separates frontends
  from model-facing commands, calls the key handling environment filtering rather
  than a boundary, and records the vendored `scripts/okf/` Apache-2.0 exception.
- Applied the spec audit. Sandboxing is M3, never the MVP: [ADR-0007](adr/0007-sandbox-as-pluggable-executor.md)
  places `seatbelt` in M3 and Linux and containers in M7, and
  [M1](ROADMAP.md#milestones) still gates on an unsandboxed local executor.
- Remapped ADR milestone references onto the current plan and replaced the ones
  that read as commitments with a deliverable ID. [The index](adr/index.md)
  records how to read them.
- Deferred spend limits and automatic compaction out of the daily-driver gate
  into the plugins `F12` and `F11` under a new `M10`, with no default cap and no
  automatic compaction in core. `M3` no longer requires `F12`.
- Added the missing deliverables the audit exposed: `F104` (local diagnostic log
  and rotation) and `F105` (command surface conventions), plus `S373`–`S378`.
- Split the [config](tech/config.md) example into what loads today and the keys
  the schema still refuses, softened [inspectability](product/requirements.md#inspectability)
  to the stored parsed reply, marked `logs/servo.log` planned, and fixed the
  remaining `servo`-in-prose capitalizations.
- Split `product-spec.md` and `tech-spec.md` into a [PRD](PRD.md), an
  [architecture](ARCHITECTURE.md) overview, and topic files under
  [`product/`](product/index.md) and [`tech/`](tech/index.md). No content was
  removed; sections moved to the topic that owns the contract.
- Converted the tree to an Open Knowledge Format v0.3 bundle: root
  [index](index.md), per-directory indexes, a [roadmap](ROADMAP.md) concept, and
  frontmatter on every concept including the [ADRs](adr/index.md). Replaced
  `spec/README.md` with `spec/index.md` and `spec/adr/README.md` with
  `spec/adr/index.md`.
- Every concept is `status: draft` and unverified. Nothing was added to
  `verified`: the split was a move, not a review.

## 2026-12-12

- Replaced the roadmap's dual-surface rule with a pattern. CLI-plus-slash
  delivery is for operations that manage persistent state a frontend must reach
  (plugins, MCP servers, automations, providers); most commands ship once.
- Capitalized the product name to **Servo** in prose across the bundle, the
  root README, and `AGENTS.md`. Command names, paths, crate names, and code
  spans stay lowercase, because those are the binary and filesystem identifiers.
