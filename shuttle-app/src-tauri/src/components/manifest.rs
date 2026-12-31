use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestArtifact {
    pub url: String,
    pub sha256: String,
    #[serde(default)]
    pub size: u64,
    /// Per-artifact version, when the publisher records one. Older manifests leave it out and
    /// the installer falls back to `Manifest::shuttle_version`.
    #[serde(default)]
    pub version: Option<String>,
    /// SHA-256 of the installed file inside the archive, so an unchanged component is not
    /// downloaded again when a release repacks it. Older manifests leave it out.
    #[serde(default)]
    pub payload_sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub schema: u32,
    pub shuttle_version: String,
    pub platforms: HashMap<String, HashMap<String, ManifestArtifact>>,
}

impl Manifest {
    pub fn load(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path).map_err(|e| e.to_string())?;
        serde_json::from_str(&raw).map_err(|e| format!("Invalid manifest: {e}"))
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let raw = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(path, raw).map_err(|e| e.to_string())
    }

    pub fn artifact(&self, platform: &str, component_id: &str) -> Option<&ManifestArtifact> {
        self.platforms
            .get(platform)
            .and_then(|p| p.get(component_id))
    }
}

/// The published set of native libraries this build uses. Upstream has none for every version
/// (0.12.0 is missing), and the connector scripts come from this build, so the two are separate.
pub const COMPONENTS_VERSION: &str = "0.11.0";

pub fn manifest_url() -> Option<String> {
    // Unit tests never read the published manifest: its contents change with every release.
    let base = if cfg!(test) {
        "http://127.0.0.1:1".to_string()
    } else {
        crate::env::components_base_url()?
    };
    let trimmed = base.trim();
    if trimmed.is_empty() {
        return None;
    }
    let version = COMPONENTS_VERSION;
    Some(format!(
        "{}/v{}/manifest.json",
        trimmed.trim_end_matches('/'),
        version
    ))
}

pub fn platform_key() -> &'static str {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        return "linux-x86_64";
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        return "linux-arm64";
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        return "macos-x86_64";
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        return "macos-arm64";
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        return "windows-x86_64";
    }
    #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
    {
        return "windows-arm64";
    }
    #[allow(unreachable_code)]
    "unknown"
}

pub fn manifest_cache_path(components_root: &Path) -> PathBuf {
    components_root.join("manifest.json")
}
