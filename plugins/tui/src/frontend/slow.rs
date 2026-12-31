//! The surface over a host that is stuck.
//!
//! The rule these tests hold the loop to: whatever the harness is doing, frames go on
//! and a key that is typed shows. Each test makes one call that never comes back
//! ([`Gates::hold`]), asks for both while it is out ([`Desk::stays_up_during`]), and then
//! lets the call go and looks for what it came to, once.
//!
//! The whole surface runs, from the opening on, and is driven only by keys: nothing here
//! says how the loop keeps the rule. A test of the loop's own functions is in
//! `frontend/tests.rs`.
//!
//! Time is paused, so a wait costs nothing and a slow machine changes no result: a loop
//! that is held is one that draws nothing in a few passes of its own clock. Only a call
//! that blocks its thread needs others, and a real clock with them ([`Desk::on_threads`]).
//!
//! [`Desk`]: desk::Desk
//! [`Desk::on_threads`]: desk::Desk::on_threads
//! [`Desk::stays_up_during`]: desk::Desk::stays_up_during
//! [`Gates::hold`]: host::Gates::hold

mod actions;
mod command;
mod cut_off;
mod desk;
mod handoff;
mod host;
mod late;
mod moved;
mod pages;
mod switching;
mod waits;
