//! A host for linked notes over a knowledge graph.
//!
//! A scaffold. The host will be a thin binary: it binds the doors, reads its configuration, and
//! mounts the modules that do the work (knowledge, vector, the Markdown and org lifts, note,
//! runtime, ui and the store). Sources, mappings, lenses, workspaces and screens are data it
//! loads, never code in this crate. The only names the host itself answers for are its file
//! roots.
#![forbid(unsafe_code)]

pub mod person;
