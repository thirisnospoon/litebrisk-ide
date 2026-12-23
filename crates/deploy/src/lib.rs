//! Deployment: a project's files on a server, over SFTP through the system's `ssh` (so
//! `~/.ssh/config`, keys and the agent work as in a terminal; Litebrisk IDE never asks for a
//! password or reads a key).
//!
//! Nothing is overwritten unseen: a [`Plan`] says first what a transfer would do, with the
//! files that changed on the other side since the last one ([`Memory`]). Each file goes under
//! a temporary name and is renamed when it is complete.

pub mod browse;
mod config;
pub mod copies;
mod server;
pub mod sftp;
mod transfer;

pub use config::{Config, Memory, Pair, Stamp};
pub use server::Server;
pub use transfer::{local_files, Direction, Item, Outcome, Plan, Status};

#[cfg(test)]
mod live_tests;
#[cfg(test)]
mod tests;
