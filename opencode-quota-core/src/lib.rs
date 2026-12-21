//! Core of the OpenCode Go quota apps: the usage API client and the local credential lookup.
//!
//! The crate knows about the OpenCode Go endpoint and the local OpenCode data files only, so it
//! builds and tests without a user interface on every desktop.

pub mod api;
pub mod creds;
