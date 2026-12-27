//! Glance. Platform adapters feed observations into deterministic domain modules.
#![deny(unsafe_code)]

pub mod diagnostics;
pub mod config;
pub mod reachability;
pub mod devices;
pub mod input;
pub mod session;
pub mod lights;
pub mod mocks;
pub mod output;
pub mod metrics;
