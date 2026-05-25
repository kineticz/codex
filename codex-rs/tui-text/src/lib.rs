//! Low-level text rendering primitives extracted from `codex-tui`.
//!
//! This crate intentionally has no dependency on the rest of the workspace
//! beyond `codex-utils-string`; it is a leaf so that edits here only require
//! recompiling this crate (rather than the much larger `codex-tui` library).
//!
//! Modules are exposed at the top level and re-exported back into `codex-tui`
//! at their original `crate::*` paths to keep call sites stable.
#![deny(clippy::print_stdout, clippy::print_stderr)]

pub mod color;
pub mod highlight;
pub mod line_truncation;
pub mod line_utils;
pub mod markdown;
pub mod markdown_render;
pub mod markdown_stream;
pub mod table_detect;
pub mod terminal_palette;
pub mod terminal_probe;
pub mod wrapping;
