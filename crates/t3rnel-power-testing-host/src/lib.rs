//! What the engine asks of its host: a model provider, the operator inbox, notifications and, inside T3rnel, the plugin services.

#[cfg(feature = "t3rnel-plugin")]
pub mod plugin;
#[cfg(feature = "t3rnel-plugin")]
pub mod plugin_sdk;
pub mod notifications;
pub mod ports;
pub mod runtime;
pub mod tier0;

pub use notifications::*;
pub use ports::*;
pub use runtime::*;
