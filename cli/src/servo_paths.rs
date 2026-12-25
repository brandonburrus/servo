//! The variables Servo finds its own files by, when they are relative paths.
//!
//! A relative one names a place under whichever folder the process stands in, so it
//! means something else once the process moves.

use std::ffi::OsString;
use std::io;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::Command;

use crate::args::Fail;

/// Those of the variables that are set to a relative path. An empty one is unset.
pub(crate) fn relative(
    var: impl Fn(&str) -> Option<OsString>,
) -> impl Iterator<Item = (&'static str, OsString)> {
    ["SERVO_HOME", "SERVO_CONFIG"]
        .into_iter()
        .filter_map(move |name| Some((name, var(name)?)))
        .filter(|(_, value)| !value.is_empty() && Path::new(value).is_relative())
}

/// Hold the relative ones to the folder this process stands in, before it moves.
///
/// Core, the terminal, and the commands a session starts each read these variables
/// for themselves, and changing them in place is unsafe. So this process is replaced
/// by itself with the paths made absolute, and does not come back here: the next one
/// finds nothing relative.
pub(crate) fn fix() -> Result<(), Fail> {
    let relative: Vec<_> = relative(|name| std::env::var_os(name)).collect();
    if relative.is_empty() {
        return Ok(());
    }
    Err(restart(relative)).map_err(|error| {
        Fail::new(
            format!("SERVO_HOME and SERVO_CONFIG could not be resolved: {error}"),
            "set them to absolute paths",
        )
    })
}

/// Start this command line again in this process. Returns only when that failed.
fn restart(relative: Vec<(&str, OsString)>) -> io::Error {
    let absolute: io::Result<Vec<_>> = relative
        .into_iter()
        .map(|(name, value)| Ok((name, std::path::absolute(value)?)))
        .collect();
    let (absolute, program) = match (absolute, std::env::current_exe()) {
        (Ok(absolute), Ok(program)) => (absolute, program),
        (Err(error), _) | (_, Err(error)) => return error,
    };
    let mut args = std::env::args_os();
    let mut command = Command::new(program);
    // The name it was started by says whether it is servo or a command's shim.
    if let Some(name) = args.next() {
        command.arg0(name);
    }
    command.args(args).envs(absolute).exec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_relative_path_that_is_set_is_named() {
        let named = |home: Option<&'static str>, config: Option<&'static str>| {
            relative(move |name| match name {
                "SERVO_HOME" => home.map(OsString::from),
                _ => config.map(OsString::from),
            })
            .map(|(name, _)| name)
            .collect::<Vec<_>>()
        };
        assert_eq!(
            named(Some("state"), Some("/etc/servo.json")),
            ["SERVO_HOME"]
        );
        assert_eq!(
            named(Some("./state"), Some("../c.json")),
            ["SERVO_HOME", "SERVO_CONFIG"]
        );
        assert!(named(None, Some("")).is_empty());
        assert!(named(Some("/state"), None).is_empty());
    }
}
