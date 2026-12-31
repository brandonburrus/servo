//! `servo doctor`: read-only environment diagnostics.

mod checks;

pub(crate) use checks::{ProbeOutcome, run_bounded, terminal_size};
mod render;
mod report;

use std::io::Write;

use servo_agent_core::{ConfigOverride, ProjectRoot, Sources, diagnose_config, diagnose_plugins};

use crate::args::{DoctorArgs, Fail};
use crate::doctor::checks::{
    automations_check, automations_probe, capture_terminal, config_check, credentials_check,
    current_install, git_check, git_probe, install_check, log_check, log_probe, logout_check,
    permissions_check, plugins_check, sandbox_check, storage_check, terminal_check, trust_check,
    trust_probe,
};
use crate::doctor::render::{HomeNormalization, render_bundle, render_human, render_json};
use crate::doctor::report::DoctorReport;
pub(crate) use crate::doctor::report::Status;
use crate::verbs::Verb;

/// Run the requested doctor output format and return the process exit code.
pub(crate) fn run(mode: DoctorArgs, verb: &Verb, overrides: &[ConfigOverride]) -> Result<u8, Fail> {
    let sources = crate::app::sources_for(verb.needs, overrides)?;
    let (output, exit_code) = report_on(mode, &sources)?;
    write_output(&output)?;
    Ok(exit_code)
}

/// The report over sources that are already read, rendered as `mode` asks, with
/// the exit code it calls for.
fn report_on(mode: DoctorArgs, sources: &Sources) -> Result<(String, u8), Fail> {
    let sources = &mut sources.clone();
    let report = examine(sources);
    let output = match mode {
        DoctorArgs::Human => render_human(&report),
        DoctorArgs::Json => render_json(&report).map_err(|error| {
            Fail::new(
                format!("could not encode the doctor report: {error}"),
                "this is a bug in servo; report it with the command you ran",
            )
        })?,
        DoctorArgs::Diagnostic => render_bundle(&report, &HomeNormalization::from_sources(sources)),
    };
    Ok((output, report.exit_code()))
}

/// Make every check over `sources`.
pub(crate) fn examine(sources: &mut Sources) -> DoctorReport {
    let mut config = diagnose_config(sources);
    let plugin_diagnosis = config.settings.as_ref().map(|settings| {
        crate::blocking::block_on(diagnose_plugins(
            &crate::plugins::builtins(),
            &settings.plugins,
            crate::plugins::REQUIRED,
            crate::plugins::program(),
            &crate::app::host_context(sources),
        ))
    });
    if let (Some(settings), Some(plugins)) = (&mut config.settings, &plugin_diagnosis)
        && !plugins.reviews
    {
        settings.permissions.without_reviewer();
    }
    let repository_root = if servo_agent_core::in_repository(&sources.cwd) {
        ProjectRoot::resolve(&sources.cwd)
            .ok()
            .map(|root| root.as_path().to_path_buf())
    } else {
        None
    };

    let mut checks = vec![
        install_check(&current_install()),
        config_check(&config),
        plugins_check(plugin_diagnosis.as_ref()),
        credentials_check(&config, plugin_diagnosis.as_ref(), &sources.env),
        trust_check(trust_probe(sources)),
        permissions_check(&config),
        sandbox_check(&config),
        terminal_check(&capture_terminal(&sources.env)),
        git_check(&git_probe(&sources.cwd), repository_root.as_deref()),
        storage_check(
            config
                .settings
                .is_some()
                .then(|| crate::storage::health(sources)),
        ),
        log_check(log_probe(sources)),
    ];
    checks.extend(automations_check(automations_probe()));
    checks.extend(logout_check(crate::login::ends()));
    DoctorReport::new(crate::version::line(), checks)
}

fn write_output(text: &str) -> Result<(), Fail> {
    let mut stdout = std::io::stdout().lock();
    stdout.write_all(text.as_bytes()).map_err(|error| {
        Fail::new(
            format!("could not write the doctor report: {error}"),
            "check that standard output is writable",
        )
    })
}

#[cfg(test)]
mod tests;
