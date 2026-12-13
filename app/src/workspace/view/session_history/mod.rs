//! Lists Claude Code and Codex sessions on this Mac (`specs/session-history.md`).

pub(crate) mod actions;
pub(crate) mod archive_store;
pub(crate) mod model;
pub(crate) mod parse;
pub(crate) mod records;
pub(crate) mod view;

pub(crate) use view::{SessionHistoryView, SessionHistoryViewEvent};
