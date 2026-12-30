//! Shared building blocks for the Harmion MCP server.
//!
//! Step 1 provides credentials/connection handling, deterministic Interpreter
//! tool naming, and the synchronized Interpreter catalog. Step 2a adds the
//! standard `harmion_*` tools, dynamic Interpreter tool execution, result and
//! error mapping, and the thin [`service::McpService`] dispatcher. The
//! Streamable HTTP endpoint (`POST` / `GET` / `DELETE /mcp`, sessions, SSE
//! notifications) lives in [`server`].

pub mod adapters;
pub mod auth;
pub mod catalog;
pub mod connect;
pub mod error;
pub mod naming;
pub mod server;
pub mod service;
pub mod tools;

#[cfg(test)]
pub(crate) mod test_support;
