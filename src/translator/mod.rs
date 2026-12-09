//! The translator: turns a React app's TypeScript, TSX and JavaScript into the program the logic runtime runs.
//!
//! This is `lyite build`, in the same binary as the server: no Node, no npm. Its input is a build file (or the
//! same described in a [`BuildConfig`]) and its output is a [`Built`] program in the format `program.rs` reads.

pub mod config;
pub mod json;
pub mod resolve;
pub mod source;
pub mod store;
pub mod tsconfig;
