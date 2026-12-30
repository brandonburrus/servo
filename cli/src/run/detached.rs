//! `servo run --detach`: hand the run to a process of its own, and return once it has begun.

use std::path::PathBuf;

use serde_json::json;
use servo_agent_sdk::{RunTerms, SessionId, Warning};
use tokio_util::sync::CancellationToken;

use super::{
    Chosen, INTERRUPTED, Left, definition, forked, read_text, trusted_for_this_run, warn,
    watch_interrupt,
};
use crate::answer::{AnswerSchema, SchemaSource};
use crate::app::Given;
use crate::args::{Access, Fail, Resume, RunArgs};
use crate::assemble::{self, OpenError};
use crate::host::{self, Asked, Run, Start};
use crate::out::Out;
use crate::plugins;
use crate::sessions;
use crate::style;
use crate::verbs::Verb;

/// Begin the run that `args` ask for, and print the ID of its session.
pub(super) async fn run(
    args: RunArgs,
    access: Access,
    verb: &Verb,
    mut given: Given,
    left: &mut Left,
) -> Result<u8, Fail> {
    // Before standard input is read, which can take as long as whatever writes to it.
    let mut skipped = Vec::new();
    let resume = match args.resume {
        Some(target) if args.fork => Some(forked(&target, left, &given)?),
        resume => resume,
    };
    let resumed = resume.as_ref();
    let resumed = resumed.map(|resume| stored(resume, &mut skipped));
    let resumed = resumed.transpose()?;
    skipped.iter().for_each(warn);
    if args.simple {
        style::say(style::stderr(plugins::SIMPLE_NOTICE));
    }
    let folder = resumed
        .as_ref()
        .filter(|_| args.trust || args.agent.is_some());
    let folder = folder.map(folder_of).transpose()?;
    if args.trust {
        given.trust = Some(trusted_for_this_run(folder.as_deref())?);
    }
    let from_stdin = args.output_schema == Some(SchemaSource::Stdin);
    let task = read_text(args.task, "task", !from_stdin)?;
    let schema = args.output_schema.as_ref().map(AnswerSchema::read);
    let schema = schema.transpose()?;
    let project = verb.needs.policy()?;
    let mut limits = args.limits;
    let mut chosen = Chosen {
        model: args.model,
        effort: args.effort,
        worktree: args.worktree,
        limits,
        read_only: args.read_only,
    };
    let mut run_as = None;
    if let Some(name) = &args.agent {
        let model = chosen.model.take();
        let spec = definition(name, model, folder.as_deref(), project, &given)?;
        let mut spec = chosen.following(spec, resumed.is_some(), access)?;
        // They hold as long as the run does, as those of the command line do.
        let defined = std::mem::take(&mut spec.limits);
        limits.requests = limits.requests.or(defined.requests);
        limits.tokens = limits.tokens.or(defined.tokens);
        limits.cost_micros = limits.cost_micros.or(defined.cost_micros);
        run_as = Some(spec);
    }
    let most = args.max_time.map(|limit| limit.after.as_millis());
    let terms = RunTerms::default()
        .with_limits(limits)
        .with_max_time_ms(most.map(|most| u64::try_from(most).unwrap_or(u64::MAX)))
        .with_output_schema(schema.map(|schema| schema.schema().clone()))
        .with_on_ask(args.on_ask)
        .with_approve(args.approve)
        .with_from(args.from);
    let session = match resumed {
        Some(id) => Asked::Stored {
            id,
            model: chosen.model,
        },
        None => Asked::New {
            cwd: None,
            model: chosen.model,
            worktree: chosen.worktree,
            unsaved: false,
        },
    };
    let start = Start {
        permissions: args.permissions,
        effort: chosen.effort,
        read_only: args.read_only,
        name: args.name,
        base: args.base,
        run: Some(Run {
            workflow: None,
            task,
            attach: args.attach,
            terms,
            run_as,
            no_stream: args.no_stream,
            from_screen: false,
            started_by: None,
        }),
        ..Start::plain(session, given, project)
    };

    let interrupted = CancellationToken::new();
    watch_interrupt(interrupted.clone());
    let hosts = host::for_script()?;
    let begun = tokio::select! {
        biased;
        begun = hosts.begin(&start) => begun?,
        // The process is ended with the future that started it.
        () = interrupted.cancelled() => return Ok(INTERRUPTED),
    };
    let Some(begun) = begun else {
        return Err(taken(&start, resume.as_ref(), access));
    };
    left.fork = None;
    if !args.quiet {
        for note in &begun.notes {
            style::say(style::stderr(note));
        }
    }
    begun.warnings.iter().for_each(warn);
    let id = begun.session;
    Out::stdout().line(match args.json {
        true => json!({ "session_id": id }).to_string(),
        false => id.to_string(),
    })?;
    Ok(0)
}

/// The stored session that `resume` names.
fn stored(resume: &Resume, skipped: &mut Vec<Warning>) -> Result<SessionId, Fail> {
    let (store, cwd) = sessions::store()?;
    assemble::resolve(&store, resume, &cwd, skipped).map_err(OpenError::into_fail)
}

/// The folder that the stored session `id` works in, whose project is the one to trust.
fn folder_of(id: &SessionId) -> Result<PathBuf, Fail> {
    let listed = sessions::store()?.0.list(None).map_err(sessions::fail)?;
    let mut stored = listed.entries.into_iter();
    let stored = stored.find(|stored| stored.id == *id);
    stored.map(|stored| stored.cwd.into()).ok_or_else(|| {
        Fail::new(
            format!("the folder of session {id} is not known"),
            "resume it once without --trust, which writes its entry again",
        )
    })
}

/// Why there is no run in a session that another process has.
fn taken(start: &Start, resume: Option<&Resume>, access: Access) -> Fail {
    let held = Fail::new(
        "the session is in use by another process",
        "wait until that has ended, then try again",
    );
    match (&start.session, resume) {
        (Asked::Stored { id, .. }, Some(_)) => {
            sessions::resuming::refused(&Resume::Id(id.to_string()), held, access)
        }
        _ => held,
    }
}
