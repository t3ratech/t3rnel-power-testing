//! A quick audit of one public website: open it in a real browser, measure what a visitor would run into, and
//! report each problem as soon as two separate loads of the page have shown it.
//!
//! It only looks. It opens pages and asks for the addresses they link to; it never logs in, fills in a form, clicks,
//! downloads or attacks. Every check is a fixed rule, and a rule that is not sure says nothing.

pub mod address;
pub mod audit;
mod board;
mod browser;
mod cdp;
pub mod extension;
mod facts;
mod judge;
mod links;
mod loadlog;
pub mod model;
mod robots;
pub mod service;
mod site;
mod text;
mod write;

pub use address::AddressPolicy;
pub use audit::{run, Options, Reporter};
pub use browser::find_chrome;
pub use model::{Finish, Job, Kind, Problem, State, StoppedBy};

/// How this program names itself to the sites it visits.
pub const PRODUCT: &str = concat!(
    "t3pt-audit/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/t3ratech/t3rnel-power-testing)"
);
