//! Reading a web page: which addresses are opened, how, and what the model gets of them.

#[cfg(test)]
pub(crate) use address::Address;
pub(crate) use command::{Fetch, Place, Typed};
#[cfg(test)]
pub(crate) use command::{Served, Service};
pub(crate) use known::Known;
pub(crate) use service::Pages;

mod address;
mod command;
mod known;
mod markdown;
mod open;
mod page;
mod service;
mod store;
