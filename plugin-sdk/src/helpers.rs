//! Small tools for the work that Servo itself does on files and with other programs.
//!
//! Core, the CLI and every plugin use the same ones, so that a file is replaced, a program is
//! found and git is run in one way. They are no part of the plugin contract, and can change
//! with any release.
//!
//! - [`files`]: write a private file whole, read one so that "missing" is not "unreadable",
//!   lock one, and open one without following a link.
//! - [`program`]: find a program that no command of the model could have put there, and run
//!   it for a limited time.
//! - [`groups`]: record the programs that would outlive Servo, and end those that did.
//! - [`flags`]: the flags and the help that a JSON Schema comes to on a command line.
//! - [`git`]: run git over a folder without running what the repository names.
//! - [`words`]: text cut to one line, and whether a command is asked for its help.
//! - [`headings`]: a page of rows under headings.
//! - [`http`]: read and write the lines in front of a body, for a proxy.
//! - `front_matter`: cut and read the YAML at the top of a file (feature `front-matter`).

pub mod files;
pub mod flags;
#[cfg(feature = "front-matter")]
pub mod front_matter;
pub mod git;
pub mod groups;
pub mod headings;
pub mod http;
pub mod program;
pub mod words;
