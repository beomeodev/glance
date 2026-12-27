//! Glance. Platform adapters feed observations into deterministic domain modules.
#![deny(unsafe_code)]

pub mod config;
pub mod devices;
pub mod diagnostics;
pub mod input;
pub mod lights;
pub mod metrics;
pub mod mocks;
pub mod output;
pub mod properties;
pub mod reachability;
pub mod session;
#[cfg(windows)]
#[allow(unsafe_code)]
pub mod windows;
