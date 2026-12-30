//! Shared building blocks for the Harmion MCP server.
//!
//! Step 1 provides credentials/connection handling, deterministic Interpreter
//! tool naming, and the synchronized Interpreter catalog. The Streamable HTTP
//! endpoint and tool dispatch live in Step 2.

pub mod auth;
pub mod catalog;
pub mod connect;
pub mod naming;
