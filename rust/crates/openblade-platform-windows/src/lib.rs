//! Windows platform adapters for the current-user desktop.
#![cfg(windows)]

pub mod agent_diagnostics;
pub mod application;
pub mod battery_report;
pub mod brightness;
pub mod color_profile;
#[cfg(feature = "control-hid-feature-report")]
pub mod control_hid;
pub mod controller_presence;
#[cfg(any(
    feature = "lighting-input",
    feature = "default-render-output",
    feature = "special-key-actions"
))]
#[cfg_attr(not(feature = "lighting-input"), allow(dead_code))]
mod core_audio;
#[cfg(feature = "default-render-output")]
pub mod default_render_output;
pub mod display;
#[cfg(feature = "dynamic-lighting")]
pub mod dynamic_lighting;
#[cfg(feature = "fan-stop-admission")]
pub mod fan_stop_admission;
#[cfg(feature = "fan-stop-port")]
pub mod fan_stop_port;
pub mod function_row_hook;
pub mod gpu_apps;
#[cfg(feature = "key-input")]
pub mod key_input;
#[cfg(feature = "lighting-input")]
pub mod lighting_input;
#[cfg(feature = "special-key-actions")]
pub mod microphone_toggle;
mod process_query;
pub mod process_snapshot;
#[cfg(feature = "lighting-reactive-input")]
pub mod reactive_input;
#[cfg(feature = "special-key-actions")]
pub mod shell_launch;
pub mod snap_tap;
#[cfg(feature = "special-key-hook")]
pub mod special_key_hook;
#[cfg(feature = "tray-message")]
pub mod tray_message;
