//! CoMind central server: a Streamable HTTP MCP endpoint plus a small REST API,
//! backed by PostgreSQL with row-level security.

pub mod api;
pub mod app;
pub mod auth;
pub mod config;
pub mod db;
pub mod error;
pub mod events;
pub mod mcp;
pub mod ratelimit;
pub mod services;

pub use app::{AppState, router, serve};
pub use config::Config;
