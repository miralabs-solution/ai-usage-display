//! Mac-side collector for the AI usage display.
//!
//! Serves 5-hour and weekly quota % for Claude Code, Codex and Antigravity (agy) as JSON
//! on the LAN, and pushes the same snapshot over USB serial to the CYD display.

pub mod collector;
pub mod probe;
pub mod providers;
pub mod usb;
pub mod util;
