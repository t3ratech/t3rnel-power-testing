//! Core domain types, typed identifiers, blackboard event envelopes,
//! journey AST, task payloads, configuration loader, and cryptographic primitives.

pub mod config;
pub mod crypto;
pub mod enums;
pub mod events;
pub mod ids;
mod mcp_args;
pub mod mcp_catalog;
pub mod mcp_routes;
pub mod model;
pub mod net;
pub mod tasks;
pub mod telemetry;

pub use config::*;
pub use crypto::*;
pub use enums::*;
pub use events::*;
pub use ids::*;
pub use mcp_catalog::*;
pub use mcp_routes::*;
pub use model::*;
pub use tasks::*;
pub use telemetry::*;

/// Schema version of the core payload set.
pub const SCHEMA_VERSION: u32 = 1;
