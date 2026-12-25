//! `servo run --detach`: hand the run to a process of its own, and return once it has begun.

use serde_json::json;
use servo_agent_core::{ConfigOverride, ProjectWalk};
use servo_agent_sdk::{RunTerms, SessionId, Warning};
use tokio_util::sync::CancellationToken;

use super::{Chosen, INTERRUPTED, read_text, warn, watch_interrupt};
use crate::answer::AnswerSchema;
use crate::args::{Access, Fail, Resume, RunArgs};
use crate::assemble::{self, OpenError};
use crate::host::{self, Asked, Run, Start};
use crate::out::Out;
use crate::sessions;
use crate::style;
use crate::verbs::Verb;

/// Begin the run that `args` ask for, and print the ID of its session.
pub(super) async fn run(
    args: RunArgs,
    access: Access,
    verb: &Verb,
    overrides: Vec<ConfigOverride>,
) -> Result<u8, Fail> {
    // Before standard input is read, which can take as long as whatever writes to it.
    let mut skipped = Vec::new();
    let resumed = args.resume.as_ref();
    let resumed = resumed.map(|resume| stored(resume, &mut skipped));
    let resumed = resumed.transpose()?;
    skipped.iter().for_each(warn);
    let task = read_text(args.task, "task")?;
    let schema = args.output_schema.as_ref().map(AnswerSchema::read);
    let schema = schema.transpose()?;
    let project = verb.needs.policy()?;
    let mut limits = args.limits;
    let mut chosen = Chosen {
        model: args.model,
        effort: args.effort,
        worktree: args.worktree,
        limits,
    };
    let mut run_as = None;
    if let Some(name) = &args.agent {
        let mut spec = chosen.following(name, resumed.is_some(), project, &overrides, access)?;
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
    let start = Start {
        session: match resumed {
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
        },
        overrides,
        project,
        walk: ProjectWalk::default(),
        permissions: args.permissions,
        effort: chosen.effort,
        run: Some(Run {
            task,
            attach: args.attach,
            terms,
            run_as,
            name: args.name,
            no_stream: args.no_stream,
        }),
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
        return Err(taken(&start, args.resume.as_ref(), access));
    };
    if !args.quiet {
        for note in &begun.notes {
            eprintln!("{}", style::stderr(note));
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
