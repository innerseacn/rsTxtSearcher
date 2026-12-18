//! Claim-only admission: it exists so the injected registry can answer
//! is_extractable for plugin-owned paths without becoming an Extractor.
//! Derived text comes from PluginHost::derive and is aggregated by the
//! scanner (#324).

use std::path::Path;

use rstxt_core::category::category_for_path;
use rstxt_parsers::PathClaim;

use crate::manifest::PluginManifest;

#[derive(Debug, Clone)]
pub struct PluginClaim {
    id: String,
    extensions: Vec<String>,
    categories: Vec<String>,
    no_text_layer: bool,
}

impl PluginClaim {
    pub fn new(manifest: &PluginManifest) -> Self {
        Self {
            id: manifest.id.clone(),
            extensions: manifest
                .claims
                .extensions
                .iter()
                .map(|e| e.trim_start_matches('.').to_ascii_lowercase())
                .collect(),
            categories: manifest
                .claims
                .categories
                .iter()
                .map(|c| c.trim().to_ascii_lowercase())
                .collect(),
            no_text_layer: manifest.claims.no_text_layer,
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn no_text_layer(&self) -> bool {
        self.no_text_layer
    }

    pub fn claims(&self, path: &Path) -> bool {
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            let ext = ext.to_ascii_lowercase();
            if self.extensions.iter().any(|e| e == &ext) {
                return true;
            }
        }
        !self.categories.is_empty()
            && self
                .categories
                .iter()
                .any(|c| c == category_for_path(path).as_str())
    }
}

impl PathClaim for PluginClaim {
    fn handles(&self, path: &Path) -> bool {
        self.claims(path)
    }
}
