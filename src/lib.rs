//! Glance. Platform adapters feed observations into deterministic domain modules.
#![deny(unsafe_code)]

#[cfg(any(windows, test))]
pub mod apply_trial;
pub mod bolt;
#[cfg(any(windows, test))]
pub mod bolt_device;
pub mod bragi;
pub mod config;
pub mod conflict;
#[cfg(any(windows, test))]
pub mod desk_trial;
#[cfg(any(windows, test))]
mod desktop_trial;
pub mod devices;
pub mod diagnostics;
#[cfg(any(windows, test))]
mod endpoint;
pub mod events;
#[cfg(any(windows, test))]
pub mod focus_trial;
pub mod ime_trial;
pub mod input;
#[cfg(any(windows, test))]
mod instance_trial;
#[cfg(any(windows, test))]
pub mod key_trial;
pub mod light_trial;
pub mod lights;
#[cfg(any(windows, test))]
pub mod live_trial;
#[cfg(any(windows, test))]
mod login;
pub mod metrics;
#[cfg(any(windows, test))]
pub mod mix_trial;
pub mod mocks;
pub mod mode;
#[cfg(any(windows, test))]
pub mod mx;
#[cfg(any(windows, test))]
mod mx_actions;
#[cfg(any(windows, test))]
mod mx_batch;
#[cfg(any(windows, test))]
mod mx_input;
#[cfg(any(windows, test))]
pub mod mx_probe;
#[cfg(any(windows, test))]
mod mx_repeat;
#[cfg(any(windows, test))]
mod mx_reports;
#[cfg(any(windows, test))]
mod mx_scroll;
#[cfg(any(windows, test))]
mod mx_signals;
#[cfg(any(windows, test))]
mod mx_wheel;
pub mod output;
#[cfg(any(windows, test))]
pub mod pane_trial;
#[cfg(any(windows, test))]
#[cfg_attr(windows, allow(unsafe_code))]
pub mod pilot_metrics;
#[cfg(any(windows, test))]
pub mod pilot_trial;
pub mod probe;
pub mod properties;
pub mod reachability;
#[cfg(any(windows, test))]
mod resident;
pub mod rgb;
pub mod session;
#[cfg(any(windows, test))]
mod settings_cycle;
#[cfg(any(windows, test))]
pub mod settings_trial;
#[cfg(any(windows, test))]
#[cfg_attr(windows, allow(unsafe_code))]
mod shortcuts;
#[cfg(any(windows, test))]
pub mod stability;
#[cfg(any(windows, test))]
mod startup_check;
#[cfg(any(windows, test))]
pub mod status_trial;
#[cfg(any(windows, test))]
pub mod tray_trial;
#[cfg(any(windows, test))]
pub mod tune_trial;
#[cfg(any(windows, test))]
mod volume_feedback;
#[cfg(windows)]
#[allow(unsafe_code)]
pub mod windows;

#[cfg(all(test, not(windows)))]
#[path = "windows/tray_access.rs"]
mod tray_access;
#[cfg(all(test, not(windows)))]
#[path = "windows/tray_panel.rs"]
mod tray_panel;
#[cfg(all(test, not(windows)))]
#[path = "windows/tray_pixels.rs"]
mod tray_pixels;

#[cfg(all(test, not(windows)))]
#[path = "windows/key_apps.rs"]
mod key_apps;

#[cfg(all(test, not(windows)))]
#[path = "windows/chat_package.rs"]
mod chat_package;

#[cfg(any(windows, test))]
#[path = "windows/crown_link.rs"]
#[cfg_attr(windows, allow(unsafe_code))]
mod crown_link;
