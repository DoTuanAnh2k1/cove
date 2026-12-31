mod install;
mod manifest;
mod python;
mod registry;

pub use manifest::{platform_key, Manifest};
pub use registry::InstalledComponent;

use crate::connectors::AppEvent;
use install::{
    download_file, extract_archive, finalize_native_layout, find_installed_native,
    install_path_for_component, normalize_python_runtime, remove_path, sha256_file, swap_in_dir,
    verify_sha256,
};
use manifest::{manifest_cache_path, manifest_url, ManifestArtifact, COMPONENTS_VERSION};
use parking_lot::Mutex;
use python::{
    detect_system_python, find_managed_python, python_deps_dir, python_version,
};
use registry::Registry as ComponentRegistry;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::broadcast;

#[derive(Debug, Clone, serde::Serialize)]
pub struct ComponentRequirement {
    pub id: String,
    pub label: String,
    pub size: u64,
    pub installed: bool,
    pub optional: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ConnectorRequirements {
    pub connector_id: String,
    pub components: Vec<ComponentRequirement>,
    pub total_download_bytes: u64,
}

/// One connector network and the components it needs. The constructor of installs and the
/// About page both read this table, so a new network gets its row in one place.
struct ConnectorComponents {
    id: &'static str,
    label: &'static str,
    components: &'static [&'static str],
}

const CONNECTORS: &[ConnectorComponents] = &[
    ConnectorComponents {
        id: "whatsapp",
        label: "WhatsApp",
        components: &[
            "script:whatsapp",
            "script:shuttle_ipc",
            "python-runtime",
            "native:gowa",
        ],
    },
    ConnectorComponents {
        id: "telegram",
        label: "Telegram",
        components: &[
            "script:telegram",
            "script:shuttle_ipc",
            "python-runtime",
            "native:tdlib",
            "python:deps:telegram-calls",
        ],
    },
    ConnectorComponents {
        id: "signal",
        label: "Signal",
        components: &[
            "script:signal",
            "script:shuttle_ipc",
            "python-runtime",
            "native:signal-cli",
        ],
    },
    ConnectorComponents {
        id: "messenger",
        label: "Messenger",
        components: &[
            MESSENGER_PROGRAM,
        ],
    },
    ConnectorComponents {
        id: "zalo",
        label: "Zalo",
        components: &[ZALO_PROGRAM],
    },
    ConnectorComponents {
        id: "instagram",
        label: "Instagram",
        components: &[INSTAGRAM_PROGRAM],
    },
    ConnectorComponents {
        id: "workai",
        label: "WorkAI",
        components: &["script:workai", "script:shuttle_ipc", "python-runtime"],
    },
    ConnectorComponents {
        id: "email",
        label: "Email",
        components: &["native:email"],
    },
];

/// The connector scripts of this build, carried in the binary. Upstream publishes its own copies
/// for download; those lack WorkAI and the changes made here, so they are never fetched.
const BUNDLED_SCRIPTS: &[(&str, &str)] = &[
    ("script:shuttle_ipc", include_str!("../../../../connectors/shuttle_ipc.py")),
    ("script:whatsapp", include_str!("../../../../connectors/whatsapp-connector.py")),
    ("script:telegram", include_str!("../../../../connectors/telegram-connector.py")),
    ("script:signal", include_str!("../../../../connectors/signal-connector.py")),
    ("script:workai", include_str!("../../../../connectors/workai-connector.py")),
];

/// The Messenger, Zalo and Instagram connectors are programs of their own (Go, in the folders of
/// those names under `connectors`), shipped in the same folder as the app.
const MESSENGER_PROGRAM: &str = "program:messenger";
const ZALO_PROGRAM: &str = "program:zalo";
const INSTAGRAM_PROGRAM: &str = "program:instagram";

/// The file of a connector that is a program beside the app.
fn program_file(connector_id: &str) -> Option<&'static str> {
    match connector_id {
        "messenger" if cfg!(windows) => Some("hop-thu-messenger.exe"),
        "messenger" => Some("hop-thu-messenger"),
        "zalo" if cfg!(windows) => Some("hop-thu-zalo.exe"),
        "zalo" => Some("hop-thu-zalo"),
        "instagram" if cfg!(windows) => Some("hop-thu-instagram.exe"),
        "instagram" => Some("hop-thu-instagram"),
        _ => None,
    }
}

fn shipped_program(file: &str) -> Result<PathBuf, String> {
    let app = std::env::current_exe().map_err(|e| e.to_string())?;
    program_beside(&app, file)
}

fn program_beside(app: &Path, file: &str) -> Result<PathBuf, String> {
    let program = app.with_file_name(file);
    if program.is_file() {
        return Ok(program);
    }
    Err(format!("The file {file} is missing. Put it in the same folder as the app."))
}

/// Components a network can run without. A platform with no build leaves them out of the
/// manifest (ntgcalls has no wheel for macOS Intel or Windows arm64), and the connector installs
/// and starts anyway: only the feature that needs the pack reports itself unavailable. A
/// download that fails here is logged and skipped, never allowed to stop the network.
const BEST_EFFORT_COMPONENTS: &[&str] = &["python:deps:telegram-calls"];

/// How long connector start waits before it tries a failed manifest fetch again.
const MANIFEST_RETRY: Duration = Duration::from_secs(300);

/// A manifest is a small JSON file; a stalled request must not hold up a connector start.
const MANIFEST_TIMEOUT: Duration = Duration::from_secs(10);

/// One component row of the About page. `size` stays `None` when the manifest is out of reach,
/// so an offline machine still gets a full list instead of an error page.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ComponentStatus {
    pub id: String,
    pub label: String,
    pub installed: bool,
    pub optional: bool,
    pub version: Option<String>,
    pub size: Option<u64>,
    pub source: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ConnectorComponentStatus {
    pub connector_id: String,
    pub connector_label: String,
    pub components: Vec<ComponentStatus>,
}

/// What is on disk for a native component, judged against the manifest for this app version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ComponentPresence {
    /// Nothing at the install location.
    Missing,
    /// A file is here, but it is not the build this version publishes.
    Stale,
    /// The published build, or nothing to compare against (offline, or not published for this
    /// platform), so the connector can use it.
    Ready,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ComponentsOverview {
    pub platform: String,
    /// Version the app expects its manifest to match.
    pub expected_version: String,
    pub manifest_version: Option<String>,
    pub manifest_available: bool,
    pub connectors: Vec<ConnectorComponentStatus>,
}

pub struct ComponentManager {
    components_root: PathBuf,
    registry_path: PathBuf,
    registry: Mutex<ComponentRegistry>,
    /// Last hash computed for an installed file, keyed by path and the stamp it was read at, so
    /// a component that stays stale (a download that keeps failing) is not re-hashed on every
    /// connector start.
    file_hashes: Mutex<HashMap<String, (u128, u64, String)>>,
    http: reqwest::Client,
    cancel_flag: Arc<AtomicBool>,
    /// When a manifest fetch failed, connector start keeps using the files on disk and waits
    /// before trying again instead of stalling every account.
    manifest_retry_at: Mutex<Option<Instant>>,
    /// This version's manifest is fetched once per run: the URL carries the app version, so a
    /// later fetch returns the same file.
    manifest_fresh: AtomicBool,
    event_tx: broadcast::Sender<AppEvent>,
}

impl ComponentManager {
    pub fn new(data_dir: &Path, event_tx: broadcast::Sender<AppEvent>) -> Self {
        let components_root = data_dir.join("components");
        std::fs::create_dir_all(&components_root).ok();
        std::fs::create_dir_all(components_root.join("scripts")).ok();
        std::fs::create_dir_all(components_root.join("native")).ok();
        let registry_path = components_root.join("installed.json");
        let registry = ComponentRegistry::load(&registry_path);
        Self {
            components_root,
            registry_path,
            registry: Mutex::new(registry),
            file_hashes: Mutex::new(HashMap::new()),
            http: reqwest::Client::new(),
            cancel_flag: Arc::new(AtomicBool::new(false)),
            manifest_retry_at: Mutex::new(None),
            manifest_fresh: AtomicBool::new(false),
            event_tx,
        }
    }

    /// Write this build's connector scripts where the connectors run from. Called at every
    /// start, so an app update brings its own scripts along.
    pub fn install_bundled_scripts(&self) -> Result<(), String> {
        for (id, source) in BUNDLED_SCRIPTS {
            let path = install::install_path_for_component(&self.components_root, id);
            if std::fs::read(&path).ok().as_deref() != Some(source.as_bytes()) {
                std::fs::write(&path, source).map_err(|e| format!("{}: {e}", path.display()))?;
            }
            self.registry.lock().mark(
                id,
                path,
                None,
                None,
                "bundled",
                Some(env!("CARGO_PKG_VERSION").to_string()),
            );
        }
        self.registry.lock().save(&self.registry_path)
    }

    pub fn root(&self) -> &Path {
        &self.components_root
    }

    pub fn scripts_dir(&self) -> PathBuf {
        self.root().join("scripts")
    }

    pub fn cancel_install(&self) {
        self.cancel_flag.store(true, Ordering::SeqCst);
    }

    pub fn clear_cancel(&self) {
        self.cancel_flag.store(false, Ordering::SeqCst);
    }

    pub fn installed_components(&self) -> Vec<InstalledComponent> {
        self.registry.lock().components.values().cloned().collect()
    }

    pub fn connector_component_ids(connector_id: &str) -> Vec<&'static str> {
        Self::connector_row(connector_id)
            .map(|row| row.components.to_vec())
            .unwrap_or_default()
    }

    fn connector_row(connector_id: &str) -> Option<&'static ConnectorComponents> {
        CONNECTORS.iter().find(|row| row.id == connector_id)
    }

    fn is_best_effort(id: &str) -> bool {
        BEST_EFFORT_COMPONENTS.contains(&id)
    }

    fn component_label(id: &str) -> String {
        match id {
            "python-runtime" => "Python runtime".into(),
            "native:email" => "Email (Pimalaya)".into(),
            "native:gowa" => "WhatsApp helper (GOWA)".into(),
            "native:tdlib" => "Telegram library (TDLib)".into(),
            "native:signal-cli" => "Signal CLI".into(),
            MESSENGER_PROGRAM => "Messenger connector".into(),
            ZALO_PROGRAM => "Zalo connector".into(),
            INSTAGRAM_PROGRAM => "Instagram connector".into(),
            "python:deps:telegram-calls" => "Telegram call libraries".into(),
            id if id.starts_with("script:") => {
                let name = id.strip_prefix("script:").unwrap_or(id);
                format!("{} connector", capitalize(name))
            }
            other => other.to_string(),
        }
    }

    /// The manifest cached for this exact app version. An update leaves the old one behind until
    /// something fetches the new one.
    fn cached_manifest(&self) -> Option<Manifest> {
        let manifest = Manifest::load(&manifest_cache_path(&self.components_root)).ok()?;
        (manifest.shuttle_version == COMPONENTS_VERSION).then_some(manifest)
    }

    /// Connector start is where an update has to catch a native binary the connector needs
    /// (GOWA must encrypt), so the cached manifest is refreshed before the fast path runs.
    /// Offline, the files on disk keep starting connectors and the next try waits.
    fn refresh_manifest_sync(&self) {
        if !self.should_refresh_manifest() {
            return;
        }
        match self.load_manifest_sync() {
            Ok(_) => self.manifest_fetched(),
            Err(_) => self.manifest_fetch_failed(),
        }
    }

    async fn refresh_manifest_async(&self) {
        if !self.should_refresh_manifest() {
            return;
        }
        match self.fetch_manifest().await {
            Ok(_) => self.manifest_fetched(),
            Err(_) => self.manifest_fetch_failed(),
        }
    }

    fn should_refresh_manifest(&self) -> bool {
        !self.manifest_fresh.load(Ordering::SeqCst)
            && !self
                .manifest_retry_at
                .lock()
                .is_some_and(|at| at > Instant::now())
    }

    fn manifest_fetched(&self) {
        self.manifest_fresh.store(true, Ordering::SeqCst);
        *self.manifest_retry_at.lock() = None;
    }

    fn manifest_fetch_failed(&self) {
        *self.manifest_retry_at.lock() = Some(Instant::now() + MANIFEST_RETRY);
    }

    fn connector_has_native_component(&self, connector_id: &str) -> bool {
        Self::connector_component_ids(connector_id)
            .iter()
            .any(|id| id.starts_with("native:") && !dev_component_exists(id))
    }

    /// A native component matches when the record says its bytes are the ones this version
    /// publishes. The archive hash catches a different build; the payload hash catches a
    /// binary that a new release only repacked. An install from before either was recorded is
    /// hashed once and adopted when it matches, so only a build that actually changed, such as
    /// a stock GOWA that cannot encrypt, downloads again.
    fn native_presence(&self, id: &str, manifest: Option<&Manifest>) -> ComponentPresence {
        let entry = self.registry.lock().components.get(id).cloned();
        let Some(path) = entry
            .as_ref()
            .map(|c| PathBuf::from(&c.path))
            .filter(|p| p.exists())
            .or_else(|| find_installed_native(&self.components_root, id))
        else {
            return ComponentPresence::Missing;
        };
        let Some(manifest) = manifest else {
            return ComponentPresence::Ready;
        };
        let Some(artifact) = manifest.artifact(platform_key(), id) else {
            return ComponentPresence::Ready;
        };
        if let (Some(recorded), Some(published)) = (
            entry.as_ref().and_then(|c| c.payload_sha256.as_deref()),
            artifact.payload_sha256.as_deref(),
        ) {
            return if hashes_match(recorded, published) {
                ComponentPresence::Ready
            } else {
                ComponentPresence::Stale
            };
        }
        let archive_matches = entry
            .as_ref()
            .and_then(|c| c.sha256.as_deref())
            .is_some_and(|recorded| hashes_match(recorded, &artifact.sha256));
        if archive_matches {
            if artifact.payload_sha256.is_some() {
                self.adopt_native(id, &path, artifact, manifest);
            }
            return ComponentPresence::Ready;
        }
        let Ok(actual) = self.hash_installed(&path) else {
            return ComponentPresence::Stale;
        };
        let expected = artifact
            .payload_sha256
            .as_deref()
            .unwrap_or(&artifact.sha256);
        if hashes_match(&actual, expected) {
            self.adopt_native(id, &path, artifact, manifest);
            ComponentPresence::Ready
        } else {
            ComponentPresence::Stale
        }
    }

    /// A native binary is tens of megabytes, so its hash is remembered until the file changes.
    fn hash_installed(&self, path: &Path) -> Result<String, String> {
        let metadata = std::fs::metadata(path).map_err(|e| e.to_string())?;
        let stamp = metadata
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        let key = path.to_string_lossy().into_owned();
        if let Some((cached_stamp, cached_len, hash)) = self.file_hashes.lock().get(&key) {
            if *cached_stamp == stamp && *cached_len == metadata.len() {
                return Ok(hash.clone());
            }
        }
        let hash = sha256_file(path)?;
        self.file_hashes
            .lock()
            .insert(key, (stamp, metadata.len(), hash.clone()));
        Ok(hash)
    }

    /// Records an install the manifest just confirmed, so the next check compares strings.
    fn adopt_native(
        &self,
        id: &str,
        path: &Path,
        artifact: &ManifestArtifact,
        manifest: &Manifest,
    ) {
        let mut registry = self.registry.lock();
        registry.mark(
            id,
            path.to_path_buf(),
            Some(artifact.sha256.clone()),
            artifact.payload_sha256.clone(),
            "managed",
            managed_version(artifact, &manifest.shuttle_version),
        );
        // A check that cannot write the record only repeats the hash next time.
        let _ = registry.save(&self.registry_path);
    }

    fn resolve_requirements(&self, connector_id: &str) -> Result<ConnectorRequirements, String> {
        if let Some(file) = program_file(connector_id) {
            return shipped_program(file).map(|_| ConnectorRequirements {
                connector_id: connector_id.to_string(),
                components: Vec::new(),
                total_download_bytes: 0,
            });
        }
        if dev_has_connector(connector_id) {
            return Ok(ConnectorRequirements {
                connector_id: connector_id.to_string(),
                components: Self::connector_component_ids(connector_id)
                    .into_iter()
                    .map(|id| ComponentRequirement {
                        id: id.to_string(),
                        label: Self::component_label(id),
                        size: 0,
                        installed: true,
                        optional: false,
                    })
                    .collect(),
                total_download_bytes: 0,
            });
        }
        let ids = Self::connector_component_ids(connector_id);
        let only_bundled = !ids.is_empty()
            && ids
                .iter()
                .all(|id| *id == "python-runtime" || id.starts_with("script:"));
        if only_bundled && self.nothing_to_install(connector_id) {
            return Ok(ConnectorRequirements {
                connector_id: connector_id.to_string(),
                components: Vec::new(),
                total_download_bytes: 0,
            });
        }
        let manifest = self.load_manifest_sync()?;
        let platform = platform_key();
        let mut components = Vec::new();
        let mut total_download_bytes = 0u64;
        for id in Self::connector_component_ids(connector_id) {
            let optional = id == "python-runtime" && detect_system_python().is_some();
            let installed = if id == "python-runtime" {
                self.python_runtime_ready()
            } else if id.starts_with("native:") {
                self.native_presence(id, Some(&manifest)) == ComponentPresence::Ready
            } else {
                self.registry.lock().is_installed(id)
            };
            let (size, label) = if installed {
                (0, Self::component_label(id))
            } else if optional {
                (0, Self::component_label(id))
            } else if let Some(artifact) = manifest.artifact(platform, id) {
                total_download_bytes += artifact.size;
                (artifact.size, Self::component_label(id))
            } else if dev_component_exists(id) {
                (0, Self::component_label(id))
            } else if Self::is_best_effort(id) {
                (0, Self::component_label(id))
            } else {
                return Err(format!(
                    "Component {id} not available for platform {platform}"
                ));
            };
            let missing_here = manifest.artifact(platform, id).is_none();
            components.push(ComponentRequirement {
                id: id.to_string(),
                label,
                size,
                installed: installed
                    || optional
                    || dev_component_exists(id)
                    || (missing_here && Self::is_best_effort(id)),
                optional: optional || (missing_here && Self::is_best_effort(id)),
            });
        }
        Ok(ConnectorRequirements {
            connector_id: connector_id.to_string(),
            components,
            total_download_bytes,
        })
    }

    pub fn get_connector_requirements(
        &self,
        connector_id: &str,
    ) -> Result<ConnectorRequirements, String> {
        self.resolve_requirements(connector_id)
    }

    /// Every connector's components with what the About page shows. Never fails on a missing
    /// manifest: sizes and manifest version read as unknown instead.
    pub async fn components_overview(&self) -> ComponentsOverview {
        let platform = platform_key();
        let manifest = self.fetch_manifest().await.ok();
        let registry = self.registry.lock().clone();
        let python_ready = self.python_runtime_ready();
        // A usable system Python stands in for the managed runtime, so it is not "missing".
        let python_system = !python_ready && detect_system_python().is_some();
        let connectors = CONNECTORS
            .iter()
            .map(|row| ConnectorComponentStatus {
                connector_id: row.id.to_string(),
                connector_label: row.label.to_string(),
                components: row
                    .components
                    .iter()
                    .map(|id| {
                        let artifact = manifest.as_ref().and_then(|m| m.artifact(platform, id));
                        let optional = (*id == "python-runtime" && !python_ready && !python_system)
                            || (artifact.is_none() && Self::is_best_effort(id));
                        let managed = registry.components.get(*id);
                        let installed = if *id == "python-runtime" {
                            python_ready || python_system
                        } else if id.starts_with("native:") {
                            dev_component_exists(id)
                                || self.native_presence(id, manifest.as_ref())
                                    == ComponentPresence::Ready
                        } else {
                            registry.is_installed(id)
                                || dev_component_exists(id)
                        };
                        ComponentStatus {
                            id: (*id).to_string(),
                            label: Self::component_label(id),
                            installed,
                            optional,
                            version: managed
                                .and_then(|c| c.version.clone())
                                .or_else(|| artifact.and_then(|a| a.version.clone())),
                            size: artifact.map(|a| a.size).filter(|size| *size > 0),
                            source: if *id == "python-runtime" && python_system {
                                Some("system".to_string())
                            } else {
                                managed.map(|c| c.source.clone())
                            },
                        }
                    })
                    .collect(),
            })
            .collect();
        ComponentsOverview {
            platform: platform.to_string(),
            expected_version: COMPONENTS_VERSION.to_string(),
            manifest_version: manifest.as_ref().map(|m| m.shuttle_version.clone()),
            manifest_available: manifest.is_some(),
            connectors,
        }
    }

    /// Every component of the network is already here and matches this version's manifest, so it
    /// can start without fetching one: offline, or when nothing changed. Reads the cached
    /// manifest only; connector start refreshes an outdated cache before it lands here.
    fn nothing_to_install(&self, connector_id: &str) -> bool {
        let ids = Self::connector_component_ids(connector_id);
        if ids.is_empty() {
            return false;
        }
        let manifest = if ids
            .iter()
            .any(|id| id.starts_with("native:") || Self::is_best_effort(id))
        {
            self.cached_manifest()
        } else {
            None
        };
        ids.into_iter().all(|id| {
            if id == "python-runtime" {
                self.python_runtime_ready() || detect_system_python().is_some()
            } else if id.starts_with("native:") {
                dev_component_exists(id)
                    || self.native_presence(id, manifest.as_ref()) == ComponentPresence::Ready
            } else if Self::is_best_effort(id) {
                // Offline with no cached manifest, a pack this platform may not publish must not
                // hold the network back; with one, its absence means a download is waiting.
                self.registry.lock().is_installed(id)
                    || dev_component_exists(id)
                    || manifest
                        .as_ref()
                        .is_none_or(|m| m.artifact(platform_key(), id).is_none())
            } else {
                self.registry.lock().is_installed(id)
                    || dev_component_exists(id)
            }
        })
    }

    pub fn ensure_connector_installed(&self, connector_id: &str) -> Result<(), String> {
        if let Some(file) = program_file(connector_id) {
            return shipped_program(file).map(drop);
        }
        if dev_has_connector(connector_id) {
            return Ok(());
        }
        if self.connector_has_native_component(connector_id) {
            self.refresh_manifest_sync();
        }
        if self.nothing_to_install(connector_id) {
            return Ok(());
        }
        // Several accounts on one network start together; let one of them download, the rest then
        // find everything installed.
        static INSTALL_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _installing = INSTALL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let requirements = match self.resolve_requirements(connector_id) {
            Ok(requirements) => requirements,
            // Offline with everything on disk: start with it rather than refuse to connect.
            Err(_) if self.nothing_to_install(connector_id) => return Ok(()),
            Err(e) => return Err(e),
        };
        for component in requirements.components {
            if component.installed {
                continue;
            }
            if component.optional {
                self.ensure_system_python_registered()?;
                continue;
            }
            if let Err(e) = self.install_component(&component.id) {
                if !Self::is_best_effort(&component.id) {
                    return Err(e);
                }
                tracing::warn!("{} stays unavailable: {e}", component.id);
            }
        }
        Ok(())
    }

    pub async fn ensure_connector_installed_async(&self, connector_id: &str) -> Result<(), String> {
        if let Some(file) = program_file(connector_id) {
            return shipped_program(file).map(drop);
        }
        if dev_has_connector(connector_id) {
            return Ok(());
        }
        if self.connector_has_native_component(connector_id) {
            self.refresh_manifest_async().await;
        }
        if self.nothing_to_install(connector_id) {
            return Ok(());
        }
        let requirements = match self.resolve_requirements(connector_id) {
            Ok(requirements) => requirements,
            Err(_) if self.nothing_to_install(connector_id) => return Ok(()),
            Err(e) => return Err(e),
        };
        for component in requirements.components {
            if self.cancel_flag.load(Ordering::SeqCst) {
                return Err("Component install cancelled".into());
            }
            if component.installed {
                continue;
            }
            if component.optional {
                self.ensure_system_python_registered()?;
                continue;
            }
            if let Err(e) = self.install_component_async(&component.id).await {
                if !Self::is_best_effort(&component.id) {
                    return Err(e);
                }
                tracing::warn!("{} stays unavailable: {e}", component.id);
            }
        }
        Ok(())
    }

    fn ensure_system_python_registered(&self) -> Result<(), String> {
        if self.python_runtime_ready() {
            return Ok(());
        }
        let Some((bin, args)) = detect_system_python() else {
            return Err("Compatible system Python 3.12+ not found".into());
        };
        let mut path = PathBuf::from(&bin);
        if !args.is_empty() {
            // Store launcher info in registry path field as bin|arg1|arg2
            path = PathBuf::from(format!("{}|{}", bin, args.join("|")));
        }
        let mut registry = self.registry.lock();
        registry.mark(
            "python-runtime",
            path,
            None,
            None,
            "system",
            python_version(&bin, &args),
        );
        registry.save(&self.registry_path)?;
        Ok(())
    }

    fn python_runtime_ready(&self) -> bool {
        if self.registry.lock().is_installed("python-runtime") {
            return true;
        }
        find_managed_python(&self.components_root.join("python")).is_some()
    }

    fn load_manifest_sync(&self) -> Result<Manifest, String> {
        if let Some(manifest) = self.cached_manifest() {
            return Ok(manifest);
        }
        let url = manifest_url().ok_or_else(|| {
            "Component manifest URL not configured (SHUTTLE_COMPONENTS_BASE_URL)".to_string()
        })?;
        let response = block_on_anywhere(async {
            self.http
                .get(&url)
                .timeout(MANIFEST_TIMEOUT)
                .send()
                .await
                .map_err(|e| format!("Failed to fetch manifest: {e}"))
        })?;
        if !response.status().is_success() {
            return Err(format!(
                "Failed to fetch manifest: HTTP {}",
                response.status().as_u16()
            ));
        }
        let body = block_on_anywhere(async { response.text().await.map_err(|e| e.to_string()) })?;
        let manifest: Manifest =
            serde_json::from_str(&body).map_err(|e| format!("Invalid manifest JSON: {e}"))?;
        if manifest.schema != 1 {
            return Err(format!("Unsupported manifest schema {}", manifest.schema));
        }
        if manifest.shuttle_version != COMPONENTS_VERSION {
            return Err(format!(
                "Manifest version {} does not match app version {}",
                manifest.shuttle_version,
                COMPONENTS_VERSION
            ));
        }
        manifest.save(&manifest_cache_path(&self.components_root))?;
        Ok(manifest)
    }

    async fn fetch_manifest(&self) -> Result<Manifest, String> {
        if let Some(manifest) = self.cached_manifest() {
            return Ok(manifest);
        }
        let url = manifest_url().ok_or_else(|| {
            "Component manifest URL not configured (SHUTTLE_COMPONENTS_BASE_URL)".to_string()
        })?;
        let response = self
            .http
            .get(&url)
            .timeout(MANIFEST_TIMEOUT)
            .send()
            .await
            .map_err(|e| format!("Failed to fetch manifest: {e}"))?;
        if !response.status().is_success() {
            return Err(format!(
                "Failed to fetch manifest: HTTP {}",
                response.status().as_u16()
            ));
        }
        let body = response.text().await.map_err(|e| e.to_string())?;
        let manifest: Manifest =
            serde_json::from_str(&body).map_err(|e| format!("Invalid manifest JSON: {e}"))?;
        if manifest.schema != 1 {
            return Err(format!("Unsupported manifest schema {}", manifest.schema));
        }
        if manifest.shuttle_version != COMPONENTS_VERSION {
            return Err(format!(
                "Manifest version {} does not match app version {}",
                manifest.shuttle_version,
                COMPONENTS_VERSION
            ));
        }
        manifest.save(&manifest_cache_path(&self.components_root))?;
        Ok(manifest)
    }

    fn install_component(&self, component_id: &str) -> Result<(), String> {
        block_on_anywhere(self.install_component_async(component_id))
    }

    async fn install_component_async(&self, component_id: &str) -> Result<(), String> {
        if component_id == "python-runtime" && detect_system_python().is_some() {
            return self.ensure_system_python_registered();
        }
        if !component_id.starts_with("native:")
            && self.registry.lock().is_installed(component_id)
        {
            return Ok(());
        }
        if dev_component_exists(component_id) {
            return Ok(());
        }

        let manifest = self.fetch_manifest().await?;
        if component_id.starts_with("native:")
            && self.native_presence(component_id, Some(&manifest)) == ComponentPresence::Ready
        {
            return Ok(());
        }
        let platform = platform_key();
        let artifact = manifest
            .artifact(platform, component_id)
            .ok_or_else(|| format!("Component {component_id} missing for {platform}"))?
            .clone();

        self.install_artifact(component_id, &artifact, &manifest.shuttle_version)
            .await?;
        Ok(())
    }

    /// Downloads, verifies and installs one artifact. A native component is staged beside its
    /// install directory and swapped in, so the file that is already running stays put until the
    /// new one is verified and extracted.
    async fn install_artifact(
        &self,
        component_id: &str,
        artifact: &ManifestArtifact,
        manifest_version: &str,
    ) -> Result<(), String> {
        self.emit_progress(component_id, 0, artifact.size, "starting");

        let temp_dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        let filename = artifact
            .url
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("artifact");
        let archive_path = temp_dir.path().join(filename);
        let component_id_owned = component_id.to_string();
        let cancel = self.cancel_flag.clone();
        let event_tx = self.event_tx.clone();
        let client = self.http.clone();

        download_file(&client, artifact, &archive_path, move |update| {
            if cancel.load(Ordering::SeqCst) {
                return;
            }
            let _ = event_tx.send(AppEvent {
                kind: "component.install.progress".into(),
                payload: serde_json::json!({
                    "component_id": component_id_owned,
                    "bytes_done": update.bytes_done,
                    "bytes_total": update.bytes_total,
                    "phase": update.phase,
                }),
            });
        })
        .await?;

        if self.cancel_flag.load(Ordering::SeqCst) {
            return Err("Component install cancelled".into());
        }

        verify_sha256(&archive_path, &artifact.sha256)?;
        self.emit_progress(component_id, artifact.size, artifact.size, "extracting");

        let dest = install_path_for_component(&self.components_root, component_id);
        if component_id.starts_with("native:") {
            let parent = dest
                .parent()
                .ok_or_else(|| format!("No install directory for {component_id}"))?;
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            let staging = tempfile::Builder::new()
                .prefix(".component-")
                .tempdir_in(parent)
                .map_err(|e| e.to_string())?;
            extract_archive(&archive_path, staging.path())?;
            let staged = finalize_native_layout(component_id, staging.path())?;
            let relative = staged
                .strip_prefix(staging.path())
                .map_err(|e| e.to_string())?
                .to_path_buf();
            let staging_path = staging.keep();
            if let Err(e) = swap_in_dir(&staging_path, &dest) {
                remove_path(&staging_path).ok();
                return Err(e);
            }
            let final_path = if relative.as_os_str().is_empty() {
                dest
            } else {
                dest.join(relative)
            };
            self.record_install(component_id, final_path, artifact, manifest_version)?;
            self.emit_progress(component_id, artifact.size, artifact.size, "complete");
            return Ok(());
        }

        if dest.exists() {
            remove_path(&dest).ok();
        }

        if component_id.starts_with("script:") {
            match dest.parent() {
                Some(parent) => extract_archive(&archive_path, parent)?,
                None => extract_archive(&archive_path, &dest)?,
            }
        } else {
            extract_archive(&archive_path, &dest)?;
            if component_id == "python-runtime" {
                normalize_python_runtime(&dest)?;
            }
        }

        let installed_path = if component_id == "python-runtime" {
            find_managed_python(&dest).unwrap_or(dest)
        } else {
            dest
        };

        self.record_install(component_id, installed_path, artifact, manifest_version)?;
        self.emit_progress(component_id, artifact.size, artifact.size, "complete");
        Ok(())
    }

    fn record_install(
        &self,
        component_id: &str,
        path: PathBuf,
        artifact: &ManifestArtifact,
        manifest_version: &str,
    ) -> Result<(), String> {
        let mut registry = self.registry.lock();
        registry.mark(
            component_id,
            path,
            Some(artifact.sha256.clone()),
            artifact.payload_sha256.clone(),
            "managed",
            managed_version(artifact, manifest_version),
        );
        registry.save(&self.registry_path)
    }

    fn emit_progress(&self, component_id: &str, done: u64, total: u64, phase: &str) {
        let _ = self.event_tx.send(AppEvent {
            kind: "component.install.progress".into(),
            payload: serde_json::json!({
                "component_id": component_id,
                "bytes_done": done,
                "bytes_total": total,
                "phase": phase,
            }),
        });
    }

    pub fn gowa_binary(&self) -> PathBuf {
        if let Ok(p) = std::env::var("SHUTTLE_GOWA_BIN") {
            return PathBuf::from(p);
        }
        // `tauri dev` runs the repo's patched GOWA, even beside a native:gowa component
        // an installed build downloaded earlier (like connector_script above). Without
        // this, a dev build kept starting the old component and new GOWA routes 404'd.
        if cfg!(all(debug_assertions, not(test))) {
            let dev = dev_path(&["gowa", "whatsapp"]);
            if dev.is_file() {
                return dev;
            }
        }
        if let Some(path) = self.registry.lock().path_for("native:gowa") {
            return path;
        }
        let bundled = self.components_root.join("native/gowa/whatsapp");
        if bundled.exists() {
            return bundled;
        }
        dev_path(&["gowa", "whatsapp"])
    }

    pub fn tdlib_path(&self) -> PathBuf {
        if let Ok(p) = std::env::var("SHUTTLE_TDLIB") {
            return PathBuf::from(p);
        }
        if let Some(path) = self.registry.lock().path_for("native:tdlib") {
            return path;
        }
        for name in tdlib_names() {
            let bundled = self.components_root.join("native/tdlib").join(name);
            if bundled.exists() {
                return bundled;
            }
        }
        dev_path(&["tdlib", tdlib_names()[0]])
    }

    pub fn signal_cli(&self) -> PathBuf {
        if let Ok(p) = std::env::var("SHUTTLE_SIGNAL_CLI") {
            return PathBuf::from(p);
        }
        if let Some(path) = self.registry.lock().path_for("native:signal-cli") {
            return path;
        }
        for rel in ["signal-cli", "signal-cli.exe", "runtime/bin/signal-cli"] {
            let candidate = self.components_root.join("native/signal").join(rel);
            if candidate.exists() {
                return candidate;
            }
        }
        dev_path(&["signal", "signal-cli"])
    }

    pub fn connector_script(&self, connector_id: &str) -> Result<PathBuf, String> {
        if connector_id == "email" {
            if dev_component_exists("native:email") {
                return Ok(dev_email());
            }
            return find_installed_native(&self.components_root, "native:email")
                .ok_or_else(|| "Install the native email connector first".into());
        }
        if let Some(file) = program_file(connector_id) {
            return shipped_program(file);
        }
        let script_name = format!("{connector_id}-connector.py");
        // `tauri dev` runs the repo's connectors, even beside scripts an installed build downloaded.
        let dev = dev_path(&[&script_name]);
        if cfg!(all(debug_assertions, not(test))) && dev.exists() {
            return Ok(dev);
        }
        let managed = self.scripts_dir().join(&script_name);
        if managed.exists() {
            return Ok(managed);
        }
        if let Some(path) = self
            .registry
            .lock()
            .path_for(&format!("script:{connector_id}"))
        {
            if path.exists() {
                return Ok(path);
            }
        }
        if dev.exists() {
            return Ok(dev);
        }
        Err(format!(
            "Connector script not found for {connector_id}. Install components first."
        ))
    }

    pub fn shuttle_ipc_script(&self) -> Option<PathBuf> {
        if cfg!(debug_assertions) {
            let dev = dev_path(&["shuttle_ipc.py"]);
            if dev.exists() {
                return Some(dev);
            }
        }
        let managed = self.scripts_dir().join("shuttle_ipc.py");
        if managed.exists() {
            return Some(managed);
        }
        let dev = dev_path(&["shuttle_ipc.py"]);
        if dev.exists() {
            return Some(dev);
        }
        None
    }

    pub fn python_launcher(&self) -> (String, Vec<String>) {
        if let Ok(p) = std::env::var("SHUTTLE_PYTHON") {
            return (p, Vec::new());
        }
        if let Some(entry) = self.registry.lock().components.get("python-runtime") {
            if entry.source == "system" {
                let parts: Vec<&str> = entry.path.split('|').collect();
                if !parts.is_empty() {
                    let bin = parts[0].to_string();
                    let args = parts.iter().skip(1).map(|s| (*s).to_string()).collect();
                    return (bin, args);
                }
            }
            if PathBuf::from(&entry.path).exists() {
                return (entry.path.clone(), Vec::new());
            }
        }
        if let Some(path) = find_managed_python(&self.root().join("python")) {
            return (path.to_string_lossy().into_owned(), Vec::new());
        }
        if let Some((bin, args)) = detect_system_python() {
            return (bin, args);
        }
        if cfg!(windows) {
            ("py".into(), vec!["-3".into()])
        } else {
            ("python3".into(), Vec::new())
        }
    }

    pub fn pythonpath_for_connector(
        &self,
        connector_id: &str,
        script_dir: &Path,
    ) -> Option<std::ffi::OsString> {
        let mut paths = vec![script_dir.to_path_buf()];
        if let Some(ipc) = self
            .shuttle_ipc_script()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        {
            if ipc != script_dir.to_path_buf() {
                paths.push(ipc);
            }
        }
        if let Some(deps) = python_deps_dir(&self.components_root, connector_id) {
            paths.push(deps);
        }
        std::env::join_paths(paths).ok()
    }
}

fn hashes_match(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

fn managed_version(artifact: &ManifestArtifact, manifest_version: &str) -> Option<String> {
    artifact
        .version
        .clone()
        .or_else(|| Some(manifest_version.to_string()))
}

fn tdlib_names() -> &'static [&'static str] {
    if cfg!(windows) {
        &["tdjson.dll", "libtdjson.dll"]
    } else if cfg!(target_os = "macos") {
        &["libtdjson.dylib", "tdjson.dylib"]
    } else {
        &["libtdjson.so", "tdjson.so"]
    }
}

/// Runs a future to completion from sync code. Connector start-up reaches the download code from
/// inside the async runtime, where `block_on` panics, so the future runs on its own short-lived thread.
fn block_on_anywhere<F>(future: F) -> F::Output
where
    F: std::future::Future + Send,
    F::Output: Send,
{
    std::thread::scope(|scope| {
        scope
            .spawn(|| tauri::async_runtime::block_on(future))
            .join()
            .unwrap_or_else(|_| panic!("component download thread panicked"))
    })
}

fn dev_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../connectors")
}

fn dev_path(parts: &[&str]) -> PathBuf {
    let mut path = dev_root();
    for part in parts {
        path.push(part);
    }
    path
}

fn dev_email() -> PathBuf {
    let name = format!("shuttle-email-connector{}", std::env::consts::EXE_SUFFIX);
    let root = dev_path(&["email-native", "target"]);
    let debug = root.join("debug").join(&name);
    if debug.is_file() {
        debug
    } else {
        root.join("release").join(name)
    }
}

fn dev_component_exists(component_id: &str) -> bool {
    if let Some(file) = component_id.strip_prefix("program:").and_then(program_file) {
        return shipped_program(file).is_ok();
    }
    if !cfg!(all(debug_assertions, not(test))) {
        return false;
    }
    match component_id {
        "python-runtime" => {
            detect_system_python().is_some() || dev_path(&["python-runtime/current"]).exists()
        }
        "native:email" => dev_email().is_file(),
        "native:gowa" => dev_path(&["gowa", "whatsapp"]).exists(),
        "native:tdlib" => tdlib_names()
            .iter()
            .any(|n| dev_path(&["tdlib", n]).exists()),
        "native:signal-cli" => dev_path(&["signal", "signal-cli"]).exists(),
        "python:deps:telegram-calls" => {
            dev_path(&["python-runtime/current"]).exists()
        }
        id if id.starts_with("script:") => {
            let name = id.strip_prefix("script:").unwrap_or(id);
            let path = if name == "shuttle_ipc" {
                dev_root().join("shuttle_ipc.py")
            } else {
                dev_root().join(format!("{name}-connector.py"))
            };
            path.exists()
        }
        _ => false,
    }
}

fn dev_has_connector(connector_id: &str) -> bool {
    if !cfg!(all(debug_assertions, not(test))) {
        return false;
    }
    ComponentManager::connector_component_ids(connector_id)
        .iter()
        .all(|id| dev_component_exists(id))
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manager(dir: &Path) -> ComponentManager {
        let (event_tx, _) = broadcast::channel(16);
        ComponentManager::new(dir, event_tx)
    }

    fn write_registry(dir: &Path, id: &str, version: Option<&str>, path: &Path) {
        std::fs::create_dir_all(dir.join("components")).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"installed").unwrap();
        let entry = serde_json::json!({
            "id": id,
            "version": version,
            "sha256": null,
            "path": path.to_string_lossy(),
            "source": "managed",
        });
        let raw = serde_json::json!({ "components": { id: entry } });
        std::fs::write(
            dir.join("components").join("installed.json"),
            serde_json::to_string(&raw).unwrap(),
        )
        .unwrap();
    }

    fn row<'a>(overview: &'a ComponentsOverview, connector: &str) -> &'a ConnectorComponentStatus {
        overview
            .connectors
            .iter()
            .find(|c| c.connector_id == connector)
            .expect("connector row")
    }

    /// Adds an installed script or runtime to the registry, leaving native components out.
    fn write_installed(dir: &Path, id: &str, relative: &str) {
        let registry_path = dir.join("components/installed.json");
        let mut registry: serde_json::Value = std::fs::read_to_string(&registry_path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_else(|| serde_json::json!({ "components": {} }));
        let path = dir.join("components").join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"installed").unwrap();
        registry["components"][id] = serde_json::json!({
            "id": id,
            "version": "0.9.0",
            "sha256": null,
            "path": path.to_string_lossy(),
            "source": "managed",
        });
        std::fs::create_dir_all(dir.join("components")).unwrap();
        std::fs::write(registry_path, registry.to_string()).unwrap();
    }

    fn sha256_hex(bytes: &[u8]) -> String {
        use sha2::{Digest, Sha256};
        format!("{:x}", Sha256::digest(bytes))
    }

    fn native_manifest(id: &str, archive_sha: &str, payload_sha: Option<&str>) -> Manifest {
        let mut artifacts = std::collections::HashMap::new();
        artifacts.insert(
            id.to_string(),
            ManifestArtifact {
                url: "https://example.invalid/native.tar.gz".into(),
                sha256: archive_sha.into(),
                size: 1,
                version: None,
                payload_sha256: payload_sha.map(str::to_string),
            },
        );
        let mut platforms = std::collections::HashMap::new();
        platforms.insert(platform_key().to_string(), artifacts);
        Manifest {
            schema: 1,
            shuttle_version: COMPONENTS_VERSION.to_string(),
            platforms,
        }
    }

    fn native_file(dir: &Path, relative: &str, bytes: &[u8]) -> PathBuf {
        let path = dir.join("components").join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn write_native_record(
        dir: &Path,
        id: &str,
        path: &Path,
        sha256: Option<&str>,
        payload_sha256: Option<&str>,
    ) {
        let components = dir.join("components");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"installed").unwrap();
        let entry = serde_json::json!({
            "id": id,
            "version": "0.9.0",
            "sha256": sha256,
            "payload_sha256": payload_sha256,
            "path": path.to_string_lossy(),
            "source": "managed",
        });
        let raw = serde_json::json!({ "components": { id: entry } });
        std::fs::create_dir_all(&components).unwrap();
        std::fs::write(
            components.join("installed.json"),
            serde_json::to_string(&raw).unwrap(),
        )
        .unwrap();
    }

    fn native_archive(path: &str, payload: &[u8]) -> Vec<u8> {
        let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut builder = tar::Builder::new(encoder);
        let mut header = tar::Header::new_gnu();
        header.set_size(payload.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        builder
            .append_data(&mut header, path, payload)
            .unwrap();
        builder.into_inner().unwrap().finish().unwrap()
    }

    /// Serves one HTTP response so an install test runs the real download path.
    fn serve_once(body: Vec<u8>) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut request = [0u8; 1024];
                let _ = stream.read(&mut request);
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        format!("http://{addr}/native-gowa.tar.gz")
    }

    #[test]
    fn a_legacy_native_file_the_manifest_does_not_publish_is_reinstalled() {
        let dir = tempfile::tempdir().unwrap();
        let components = manager(dir.path());
        native_file(dir.path(), "native/gowa/whatsapp", b"stock gowa");
        let manifest = native_manifest(
            "native:gowa",
            "archive-sha",
            Some(&sha256_hex(b"patched gowa")),
        );
        assert_eq!(
            components.native_presence("native:gowa", Some(&manifest)),
            ComponentPresence::Stale
        );
        assert!(
            components.registry.lock().components.is_empty(),
            "a check does not invent a record for a file it rejected"
        );
    }

    #[test]
    fn a_legacy_native_file_that_matches_the_manifest_is_adopted_without_a_download() {
        let dir = tempfile::tempdir().unwrap();
        let components = manager(dir.path());
        let payload = sha256_hex(b"patched gowa");
        let file = native_file(dir.path(), "native/gowa/whatsapp", b"patched gowa");
        let manifest = native_manifest("native:gowa", "archive-sha", Some(&payload));
        assert_eq!(
            components.native_presence("native:gowa", Some(&manifest)),
            ComponentPresence::Ready
        );
        let registry = components.registry.lock();
        let record = registry.components.get("native:gowa").expect("adopted");
        assert_eq!(Path::new(&record.path), file); // Windows takes either slash
        assert_eq!(record.payload_sha256.as_deref(), Some(payload.as_str()));
        assert_eq!(record.sha256.as_deref(), Some("archive-sha"));
    }

    #[test]
    fn a_recorded_payload_that_differs_from_the_manifest_is_reinstalled() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("components/native/gowa/whatsapp");
        write_native_record(
            dir.path(),
            "native:gowa",
            &file,
            Some("old-archive"),
            Some(&sha256_hex(b"stock gowa")),
        );
        let components = manager(dir.path());
        let manifest = native_manifest(
            "native:gowa",
            "new-archive",
            Some(&sha256_hex(b"patched gowa")),
        );
        assert_eq!(
            components.native_presence("native:gowa", Some(&manifest)),
            ComponentPresence::Stale
        );
    }

    #[test]
    fn the_same_payload_under_a_new_archive_is_not_downloaded_again() {
        // A release repacks every native archive, which moves its hash without changing bytes.
        let dir = tempfile::tempdir().unwrap();
        let payload = sha256_hex(b"patched gowa");
        let file = dir.path().join("components/native/gowa/whatsapp");
        write_native_record(
            dir.path(),
            "native:gowa",
            &file,
            Some("archive-0.9.0"),
            Some(&payload),
        );
        let components = manager(dir.path());
        let manifest = native_manifest("native:gowa", "archive-0.9.1", Some(&payload));
        assert_eq!(
            components.native_presence("native:gowa", Some(&manifest)),
            ComponentPresence::Ready
        );
    }

    #[test]
    fn an_unchanged_archive_keeps_a_record_that_predates_payload_hashes() {
        let dir = tempfile::tempdir().unwrap();
        let payload = sha256_hex(b"patched gowa");
        let file = dir.path().join("components/native/gowa/whatsapp");
        write_native_record(dir.path(), "native:gowa", &file, Some("archive-sha"), None);
        let components = manager(dir.path());
        let manifest = native_manifest("native:gowa", "archive-sha", Some(&payload));
        assert_eq!(
            components.native_presence("native:gowa", Some(&manifest)),
            ComponentPresence::Ready
        );
        let registry = components.registry.lock();
        let record = registry.components.get("native:gowa").expect("record");
        assert_eq!(record.payload_sha256.as_deref(), Some(payload.as_str()));
    }

    #[test]
    fn a_missing_native_file_reads_as_missing_and_an_unreachable_manifest_keeps_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let components = manager(dir.path());
        assert_eq!(
            components.native_presence("native:gowa", None),
            ComponentPresence::Missing
        );
        native_file(dir.path(), "native/gowa/whatsapp", b"stock gowa");
        assert_eq!(
            components.native_presence("native:gowa", None),
            ComponentPresence::Ready
        );
    }

    #[test]
    fn email_download_installs_a_verified_standalone_binary() {
        let dir = tempfile::tempdir().unwrap();
        let components = manager(dir.path());
        let payload = b"email executable";
        let name = format!("email/shuttle-email-connector{}", std::env::consts::EXE_SUFFIX);
        let archive = native_archive(&name, payload);
        let artifact = ManifestArtifact {
            url: serve_once(archive.clone()),
            sha256: sha256_hex(&archive),
            size: archive.len() as u64,
            version: Some("0.1.0".into()),
            payload_sha256: Some(sha256_hex(payload)),
        };
        tauri::async_runtime::block_on(components.install_artifact(
            "native:email",
            &artifact,
            COMPONENTS_VERSION,
        ))
        .unwrap();
        let path = find_installed_native(&components.components_root, "native:email").unwrap();
        assert_eq!(std::fs::read(path).unwrap(), payload);
    }

    #[test]
    fn installing_a_stale_native_replaces_it_and_records_both_hashes() {
        let dir = tempfile::tempdir().unwrap();
        let components = manager(dir.path());
        let legacy = native_file(dir.path(), "native/gowa/whatsapp", b"stock gowa");
        let payload = b"patched gowa";
        let archive = native_archive("gowa/whatsapp", payload);
        let artifact = ManifestArtifact {
            url: serve_once(archive.clone()),
            sha256: sha256_hex(&archive),
            size: archive.len() as u64,
            version: Some("v9.12.0".into()),
            payload_sha256: Some(sha256_hex(payload)),
        };
        tauri::async_runtime::block_on(components.install_artifact(
            "native:gowa",
            &artifact,
            COMPONENTS_VERSION,
        ))
        .unwrap();

        let record = components
            .registry
            .lock()
            .components
            .get("native:gowa")
            .cloned()
            .expect("record");
        assert_eq!(record.sha256.as_deref(), Some(artifact.sha256.as_str()));
        assert_eq!(
            record.payload_sha256.as_deref(),
            Some(sha256_hex(payload).as_str())
        );
        assert_eq!(record.version.as_deref(), Some("v9.12.0"));
        assert_eq!(std::fs::read(&record.path).unwrap(), payload);
        assert!(!legacy.exists(), "the stock binary is replaced, not merged");
        assert_eq!(
            components.native_presence(
                "native:gowa",
                Some(&native_manifest(
                    "native:gowa",
                    &artifact.sha256,
                    artifact.payload_sha256.as_deref(),
                ))
            ),
            ComponentPresence::Ready
        );
    }

    #[test]
    fn a_failed_download_leaves_the_installed_native_usable() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("components/native/gowa/whatsapp");
        write_native_record(
            dir.path(),
            "native:gowa",
            &file,
            Some("stock-archive"),
            Some("stock-payload"),
        );
        let components = manager(dir.path());
        let artifact = ManifestArtifact {
            url: "http://127.0.0.1:1/native-gowa.tar.gz".into(),
            sha256: "00".into(),
            size: 4,
            version: None,
            payload_sha256: None,
        };
        let result = tauri::async_runtime::block_on(components.install_artifact(
            "native:gowa",
            &artifact,
            COMPONENTS_VERSION,
        ));
        assert!(result.is_err(), "the download had to fail");
        assert_eq!(std::fs::read(&file).unwrap(), b"installed");
        let registry = components.registry.lock();
        let record = registry.components.get("native:gowa").expect("record");
        assert_eq!(record.sha256.as_deref(), Some("stock-archive"));
    }

    #[test]
    fn a_stock_gowa_shows_as_missing_on_the_about_page_and_starts_a_download() {
        let dir = tempfile::tempdir().unwrap();
        native_file(dir.path(), "native/gowa/whatsapp", b"stock gowa");
        write_installed(dir.path(), "script:whatsapp", "whatsapp-connector.py");
        write_installed(dir.path(), "script:shuttle_ipc", "shuttle_ipc.py");
        write_installed(dir.path(), "python-runtime", "python/bin/python3");
        let manifest = native_manifest(
            "native:gowa",
            "archive-sha",
            Some(&sha256_hex(b"patched gowa")),
        );
        manifest
            .save(&dir.path().join("components/manifest.json"))
            .unwrap();

        let components = manager(dir.path());
        let overview = tauri::async_runtime::block_on(components.components_overview());
        let gowa = row(&overview, "whatsapp")
            .components
            .iter()
            .find(|c| c.id == "native:gowa")
            .expect("gowa row");
        assert!(
            !gowa.installed,
            "the stock binary must not count as installed"
        );
        let requirements = components.resolve_requirements("whatsapp").unwrap();
        let gowa = requirements
            .components
            .iter()
            .find(|c| c.id == "native:gowa")
            .expect("gowa requirement");
        assert!(!gowa.installed);
        assert_eq!(gowa.size, 1, "the download size comes from the manifest");
        assert_eq!(requirements.total_download_bytes, 1);
    }

    #[test]
    fn a_stale_native_is_not_rehashed_until_its_file_changes() {
        let dir = tempfile::tempdir().unwrap();
        let file = native_file(dir.path(), "native/gowa/whatsapp", b"stock gowa");
        let components = manager(dir.path());
        let stale = native_manifest("native:gowa", "archive-sha", Some(&sha256_hex(b"patched")));
        assert_eq!(
            components.native_presence("native:gowa", Some(&stale)),
            ComponentPresence::Stale
        );
        assert_eq!(components.file_hashes.lock().len(), 1);
        components.native_presence("native:gowa", Some(&stale));
        assert_eq!(
            components.file_hashes.lock().len(),
            1,
            "the second check reads the remembered hash"
        );

        // A file that changes is hashed again, so a swapped-in build is picked up.
        std::fs::write(&file, b"patched gowa").unwrap();
        let ready = native_manifest(
            "native:gowa",
            "archive-sha",
            Some(&sha256_hex(b"patched gowa")),
        );
        assert_eq!(
            components.native_presence("native:gowa", Some(&ready)),
            ComponentPresence::Ready
        );
    }

    #[test]
    fn a_build_swap_never_loses_the_previous_install_on_a_failure() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("native/gowa");
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::write(dest.join("whatsapp"), b"stock").unwrap();
        let staging = dir.path().join(".component-staged");
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(staging.join("whatsapp"), b"patched").unwrap();

        swap_in_dir(&staging, &dest).unwrap();
        assert_eq!(std::fs::read(dest.join("whatsapp")).unwrap(), b"patched");
        assert!(!staging.exists(), "the staged copy is moved into place");
        assert!(
            !dir.path().join("native/.gowa.previous").exists(),
            "the replaced copy is cleaned up"
        );

        // A destination that cannot be replaced keeps both the old build and the staged one.
        let missing_parent = dir.path().join("absent/gowa");
        assert!(swap_in_dir(&staging, &missing_parent).is_err());
    }

    #[test]
    fn an_offline_install_keeps_starting_connectors_and_retries_later() {
        // A failed manifest fetch used to make every account start fail, so WhatsApp never came
        // up offline even with all of its files on disk.
        let dir = tempfile::tempdir().unwrap();
        write_installed(dir.path(), "script:whatsapp", "whatsapp-connector.py");
        write_installed(dir.path(), "script:shuttle_ipc", "shuttle_ipc.py");
        write_installed(dir.path(), "python-runtime", "python/bin/python3");
        native_file(dir.path(), "native/gowa/whatsapp", b"patched gowa");
        let components = manager(dir.path());
        components.manifest_fetch_failed();

        assert!(!components.should_refresh_manifest(), "the retry waits");
        components.ensure_connector_installed("whatsapp").unwrap();
        assert!(dir.path().join("components/native/gowa/whatsapp").exists());
    }

    /// Everything Telegram needs except the call library, so each test only has to decide whether
    /// the manifest carries `python:deps:telegram-calls` for this platform.
    fn telegram_fixture(dir: &Path) {
        write_installed(dir, "script:telegram", "telegram-connector.py");
        write_installed(dir, "script:shuttle_ipc", "shuttle_ipc.py");
        write_installed(dir, "python-runtime", "python/bin/python3");
        native_file(dir, &format!("native/tdlib/{}", tdlib_names()[0]), b"tdjson");
    }

    fn telegram_manifest(call_pack: Option<u64>) -> Manifest {
        let mut artifacts = std::collections::HashMap::new();
        if let Some(size) = call_pack {
            artifacts.insert(
                "python:deps:telegram-calls".to_string(),
                ManifestArtifact {
                    url: "https://example.invalid/telegram-calls.tar.gz".into(),
                    sha256: "11".into(),
                    size,
                    version: None,
                    payload_sha256: None,
                },
            );
        }
        let mut platforms = std::collections::HashMap::new();
        platforms.insert(platform_key().to_string(), artifacts);
        Manifest {
            schema: 1,
            shuttle_version: COMPONENTS_VERSION.to_string(),
            platforms,
        }
    }

    #[test]
    fn a_platform_without_the_call_pack_still_installs_telegram() {
        // ntgcalls has no wheel for macOS Intel or Windows arm64, so those manifests carry no
        // pack. Telegram must install and start there; only calls report themselves unavailable.
        let dir = tempfile::tempdir().unwrap();
        telegram_fixture(dir.path());
        telegram_manifest(None)
            .save(&dir.path().join("components/manifest.json"))
            .unwrap();

        let components = manager(dir.path());
        let requirements = components.resolve_requirements("telegram").unwrap();
        let calls = requirements
            .components
            .iter()
            .find(|c| c.id == "python:deps:telegram-calls")
            .expect("call pack row");
        assert!(calls.installed, "nothing to install, so the network starts");
        assert!(calls.optional, "the About page shows it as optional");
        assert_eq!(calls.size, 0);
        assert_eq!(requirements.total_download_bytes, 0);
        components.ensure_connector_installed("telegram").unwrap();
    }

    #[test]
    fn the_call_pack_downloads_with_telegram_when_the_manifest_has_it() {
        let dir = tempfile::tempdir().unwrap();
        telegram_fixture(dir.path());
        telegram_manifest(Some(4096))
            .save(&dir.path().join("components/manifest.json"))
            .unwrap();

        let components = manager(dir.path());
        let requirements = components.resolve_requirements("telegram").unwrap();
        let calls = requirements
            .components
            .iter()
            .find(|c| c.id == "python:deps:telegram-calls")
            .expect("call pack row");
        assert!(!calls.installed);
        assert!(!calls.optional);
        assert_eq!(calls.size, 4096, "the size comes from the manifest");
        assert_eq!(requirements.total_download_bytes, 4096);
    }

    #[test]
    fn an_offline_telegram_start_does_not_wait_for_the_call_pack() {
        // The pack may not exist for this platform at all, so an unreachable manifest must not
        // stop Telegram from starting when everything else is on disk.
        let dir = tempfile::tempdir().unwrap();
        telegram_fixture(dir.path());
        let components = manager(dir.path());
        components.manifest_fetch_failed();

        components.ensure_connector_installed("telegram").unwrap();
    }

    #[test]
    fn overview_lists_every_network_with_its_components() {        let dir = tempfile::tempdir().unwrap();
        let overview = tauri::async_runtime::block_on(manager(dir.path()).components_overview());
        let ids: Vec<&str> = overview
            .connectors
            .iter()
            .map(|c| c.connector_id.as_str())
            .collect();
        assert_eq!(
            ids,
            vec![
                "whatsapp",
                "telegram",
                "signal",
                "messenger",
                "zalo",
                "instagram",
                "workai",
                "email"
            ]
        );
        let telegram: Vec<&str> = row(&overview, "telegram")
            .components
            .iter()
            .map(|c| c.id.as_str())
            .collect();
        assert_eq!(
            telegram,
            vec![
                "script:telegram",
                "script:shuttle_ipc",
                "python-runtime",
                "native:tdlib",
                "python:deps:telegram-calls"
            ]
        );
        assert_eq!(row(&overview, "telegram").connector_label, "Telegram");
    }

    #[test]
    fn an_unreachable_manifest_leaves_sizes_unknown_without_failing() {
        let dir = tempfile::tempdir().unwrap();
        let overview = tauri::async_runtime::block_on(manager(dir.path()).components_overview());
        assert!(!overview.manifest_available);
        assert!(overview.manifest_version.is_none());
        assert_eq!(overview.expected_version, COMPONENTS_VERSION);
        for connector in &overview.connectors {
            for component in &connector.components {
                assert!(component.size.is_none(), "{} has a size", component.id);
            }
        }
    }

    #[test]
    fn an_installed_component_reports_its_recorded_version() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("scripts").join("whatsapp-connector.py");
        write_registry(dir.path(), "script:whatsapp", Some("0.6.1"), &script);
        let overview = tauri::async_runtime::block_on(manager(dir.path()).components_overview());
        let whatsapp = row(&overview, "whatsapp");
        let installed = whatsapp
            .components
            .iter()
            .find(|c| c.id == "script:whatsapp")
            .unwrap();
        assert!(installed.installed);
        assert_eq!(installed.version.as_deref(), Some("0.6.1"));
        assert_eq!(installed.source.as_deref(), Some("managed"));
    }

    #[test]
    fn a_component_installed_before_versions_were_recorded_still_reads_as_installed() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("scripts").join("telegram-connector.py");
        write_registry(dir.path(), "script:telegram", None, &script);
        let overview = tauri::async_runtime::block_on(manager(dir.path()).components_overview());
        let telegram = row(&overview, "telegram")
            .components
            .iter()
            .find(|c| c.id == "script:telegram")
            .unwrap();
        assert!(telegram.installed);
        assert!(telegram.version.is_none());
    }

    #[test]
    fn installed_components_start_without_a_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let ids = ComponentManager::connector_component_ids("whatsapp");
        for (n, id) in ids.iter().enumerate() {
            write_registry(
                dir.path(),
                id,
                Some("0.1.0"),
                &dir.path().join(format!("part{n}")),
            );
            // `write_registry` replaces the file, so collect the entries as they are written.
            let registry = dir.path().join("components").join("installed.json");
            std::fs::copy(&registry, dir.path().join(format!("entry{n}.json"))).unwrap();
        }
        let mut merged = serde_json::json!({ "components": {} });
        for n in 0..ids.len() {
            let raw = std::fs::read_to_string(dir.path().join(format!("entry{n}.json"))).unwrap();
            let entry: serde_json::Value = serde_json::from_str(&raw).unwrap();
            for (key, value) in entry["components"].as_object().unwrap() {
                merged["components"][key] = value.clone();
            }
        }
        std::fs::write(
            dir.path().join("components").join("installed.json"),
            merged.to_string(),
        )
        .unwrap();
        assert!(manager(dir.path()).nothing_to_install("whatsapp"));
    }

    #[test]
    fn the_shipped_programs_are_looked_for_beside_the_app() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("hop-thu");
        for (id, component) in [("messenger", MESSENGER_PROGRAM), ("zalo", ZALO_PROGRAM), ("instagram", INSTAGRAM_PROGRAM)] {
            let file = program_file(id).unwrap();
            assert!(program_beside(&app, file).unwrap_err().contains(file));
            std::fs::write(dir.path().join(file), b"x").unwrap();
            assert_eq!(program_beside(&app, file).unwrap(), dir.path().join(file));
            // Nothing of it is ever downloaded.
            assert_eq!(ComponentManager::connector_component_ids(id), [component]);
        }
    }

    #[test]
    fn block_on_anywhere_works_inside_the_async_runtime() {
        // Connector start-up calls the sync download helpers from a tokio task; a plain
        // `block_on` there panics and left every account stuck on "connecting".
        let out = tauri::async_runtime::block_on(async {
            tauri::async_runtime::spawn(async { super::block_on_anywhere(async { 41 + 1 }) })
                .await
                .unwrap()
        });
        assert_eq!(out, 42);
    }

    #[test]
    fn email_requires_the_native_payload_even_with_an_old_script() {
        let dir = tempfile::tempdir().unwrap();
        write_installed(dir.path(), "script:email", "email-connector.py");
        let components = manager(dir.path());
        assert!(components.connector_script("email").is_err());
        let rel = format!("native/email/email/shuttle-email-connector{}", std::env::consts::EXE_SUFFIX);
        let path = native_file(dir.path(), &rel, b"mail");
        assert_eq!(components.connector_script("email").unwrap(), path);
    }

    #[test]
    fn every_connector_script_ships_with_its_ipc_helper_and_python() {
        // Each *-connector.py imports shuttle_ipc and runs under Python; a list missing either
        // crashed the connector on a clean install ("No module named 'shuttle_ipc'").
        for row in CONNECTORS {
            if row.id == "email" {
                assert_eq!(row.components, &["native:email"]);
                continue;
            }
            if program_file(row.id).is_some() {
                assert_eq!(row.components, &[format!("program:{}", row.id).as_str()]);
                continue;
            }
            assert!(
                row.components.contains(&"script:shuttle_ipc"),
                "{} lacks shuttle_ipc",
                row.id
            );
            assert!(
                row.components.contains(&"python-runtime"),
                "{} lacks python-runtime",
                row.id
            );
        }
    }
}
