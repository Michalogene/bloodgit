//! BloodGit core: a thin, typed layer over the installed `git.exe`.
//!
//! Shared by the desktop app and the `bgit` CLI / MCP server so both behave identically.

pub mod diff;
pub mod git;
pub mod highlight;
pub mod json;
pub mod mcp;
pub mod ops;
pub mod settings;
pub mod util;

pub use diff::{Diff, DiffLine, Hunk, LineKind};
pub use git::{Error, Git, Repo, Result};
pub use ops::*;
