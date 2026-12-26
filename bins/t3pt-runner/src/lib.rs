//! The program a customer runs next to their own code. It checks the code out with the customer's own
//! Git access, scans it, and sends back counts and a result sealed to the project's key. The code and
//! the readable findings never leave the machine.

pub mod checkout;
pub mod keys;
pub mod pipeline;
pub mod scan;
pub mod service;
pub mod worker;
