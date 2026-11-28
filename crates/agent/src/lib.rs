//! `rstxt-agent`: read-only CLI + MCP (stdio) over the rsTxtSearcher index
//! (票 #106).
//!
//! Both entry points share [`params`] (arguments), [`ops`] (behaviour) and
//! [`model`] (JSON shape). `rstxt-core::agent_api` supplies the only index /
//! registry access, and it is read-only by construction: no writer, no
//! migration, no config write, no scanner.

pub mod cli;
pub mod error;
pub mod filters;
pub mod mcp;
pub mod model;
pub mod ops;
pub mod params;
