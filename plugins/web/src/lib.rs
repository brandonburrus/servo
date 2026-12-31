//! Web: Servo's interface in a browser.
//!
//! Whoever is let in can run commands as the owner, so a browser is let in once, with a code
//! that works one time, and is known from then on by a signature. There is no cookie and no
//! token, because every other port of this machine would be sent those too. The design is
//! `spec/tech/web.md`.

mod base64;
mod browsers;
mod code;
#[cfg(unix)]
mod control;
mod door;
mod listen;
mod page;
mod passkey;
mod password;
mod rooms;
mod server;
mod signed;

pub use browsers::{Browser, Browsers};
#[cfg(unix)]
pub use control::{Control, Link, Reply, Request, tell};
pub use door::{Answer, Asked, Refused};
pub use listen::{Listeners, listen};
pub use page::PAGE;
pub use passkey::Passkey;
pub use password::{PASSWORD_LEAST, Password};
pub use server::{File, Pipe, Seen, Web};
