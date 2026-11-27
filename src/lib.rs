//! Rust Axum Pastebin: paste sharing with a JSON API and a server-rendered web UI.

pub mod config;
pub mod id;
pub mod password;
pub mod paste;
pub mod ratelimit;
pub mod store;
pub mod sweeper;
pub mod web;

pub use config::Config;
pub use web::{AppState, router};
