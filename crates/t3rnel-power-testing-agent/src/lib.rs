//! Agent runtime: role definitions, bounded prompt context assembly,
//! tool execution mapping, and iterative tool-calling loop.

#![warn(clippy::too_many_lines)]

pub mod context;
pub mod loop_;
pub mod prompts;
pub mod roles;
pub mod runtime;
pub mod tools;

pub use context::*;
pub use loop_::*;
pub use prompts::*;
pub use roles::*;
pub use runtime::*;
pub use tools::*;
