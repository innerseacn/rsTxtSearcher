//! Extension plugin host (#315 contract, #319 host seam, #324 derive ruling).
//!
//! Plugins are first-party sidecars discovered under <RSTXT_HOME>/plugins/<id>/.
//! The injected format table carries claim-only path predicates so
//! is_extractable stays the single admission source; derived text comes from the separate
//! PluginHost::derive seam and is aggregated into FileShards by the scanner.

pub mod claim;
pub mod host;
pub mod manifest;

pub use claim::PluginClaim;
pub use host::{DerivedSegment, PluginConfig, PluginHost, PluginStats};
pub use manifest::{discover, Discovered, PluginManifest};