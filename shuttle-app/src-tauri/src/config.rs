use crate::db::Database;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub appearance: AppearanceConfig,
    #[serde(default)]
    pub notifications: NotificationConfig,
    #[serde(default)]
    pub privacy: PrivacyConfig,
    #[serde(default)]
    pub sleep: SleepConfig,
    #[serde(default)]
    pub channel_styles: HashMap<String, ChannelStyle>,
    #[serde(default)]
    pub media: MediaConfig,
    #[serde(default)]
    pub ai: AiConfig,
    #[serde(default)]
    pub integrations: IntegrationsConfig,
    #[serde(default)]
    pub performance: PerformanceConfig,
    /// Seconds the composer holds an email before sending, so it can be undone. 0 is off.
    #[serde(default = "default_undo_send_seconds")]
    pub email_undo_send_seconds: u32,
}

fn default_undo_send_seconds() -> u32 {
    5
}

pub const UNDO_SEND_CHOICES: [u32; 5] = [0, 5, 10, 20, 30];

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            appearance: AppearanceConfig::default(),
            notifications: NotificationConfig::default(),
            privacy: PrivacyConfig::default(),
            sleep: SleepConfig::default(),
            channel_styles: default_channel_styles(),
            media: MediaConfig::default(),
            ai: AiConfig::default(),
            integrations: IntegrationsConfig::default(),
            performance: PerformanceConfig::default(),
            email_undo_send_seconds: default_undo_send_seconds(),
        }
    }
}

/// Runtime tuning for the WebView process. Editing `config.json` is the only way to change it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PerformanceConfig {
    /// Linux: shrink WebKit's caches and drop WebGL (nothing in the UI uses it). On by default.
    #[serde(default = "default_true")]
    pub low_memory_webview: bool,
    /// Destroy the main window's WebView once it has sat hidden in the tray, so its renderer
    /// process exits and most of the app's memory comes back. Showing the window again rebuilds
    /// it, which takes a moment, so it only happens after a long while.
    #[serde(default = "default_true")]
    pub unload_hidden_window: bool,
    /// How long it stays hidden before that happens, in seconds.
    #[serde(default = "default_unload_hidden_after_secs")]
    pub unload_hidden_after_secs: u32,
}

impl Default for PerformanceConfig {
    fn default() -> Self {
        Self {
            low_memory_webview: true,
            unload_hidden_window: true,
            unload_hidden_after_secs: default_unload_hidden_after_secs(),
        }
    }
}

/// The user's own OpenRouter account, used for translation and later AI features.
/// An empty `api_key` = AI is off and no text leaves the device.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AiConfig {
    /// Lives in the OS keyring (see `secrets.rs`). Never serialized: only the legacy-config
    /// migration reads it from JSON, and the frontend sees `openrouter_key_hint` instead.
    #[serde(default, skip_serializing)]
    pub openrouter_api_key: String,
    /// First and last three characters of the key, for the Settings screen. Derived, not stored.
    #[serde(default)]
    pub openrouter_key_hint: String,
    /// OpenRouter model id such as `google/gemini-2.5-flash`.
    #[serde(default)]
    pub model: String,
}

/// Keys for optional third-party services the user brings.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IntegrationsConfig {
    /// Enables GIF and sticker search.
    /// Lives in the OS keyring, like the OpenRouter key.
    #[serde(default, skip_serializing)]
    pub giphy_api_key: String,
    /// First and last three characters of the key, for the Settings screen. Derived, not stored.
    #[serde(default)]
    pub giphy_key_hint: String,
}

/// Keyring entry id for the app-level API keys (no `:` so the 0600 fallback file name is valid on Windows).
const SECRETS_ID: &str = "app-api-keys";

/// `sk-…xyz` style hint so a user can check which key is saved. Keys shorter than 12 characters
/// are fully hidden, since showing six of them would leak most of the key.
pub fn key_hint(key: &str) -> String {
    let key = key.trim();
    let chars: Vec<char> = key.chars().collect();
    if chars.is_empty() {
        return String::new();
    }
    if chars.len() < 12 {
        return "••••••".into();
    }
    let head: String = chars[..3].iter().collect();
    let tail: String = chars[chars.len() - 3..].iter().collect();
    format!("{head}…{tail}")
}

impl AppConfig {
    /// The copy sent to the frontend: no key material, hints filled in.
    pub fn public_view(&self) -> AppConfig {
        let mut out = self.clone();
        out.ai.openrouter_key_hint = key_hint(&out.ai.openrouter_api_key);
        out.integrations.giphy_key_hint = key_hint(&out.integrations.giphy_api_key);
        out.ai.openrouter_api_key.clear();
        out.integrations.giphy_api_key.clear();
        out
    }
}

/// Where saved media goes and how long the app-private download cache is kept.
///
/// Downloads (auto or on demand) live in `<data_dir>/media_cache`; only a file the user
/// explicitly saves ends up in `save_dir`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaConfig {
    /// Folder for explicit saves. `None` = `<Documents>/shuttle`.
    #[serde(default)]
    pub save_dir: Option<String>,
    /// Show the native save dialog for every save instead of using `save_dir`.
    #[serde(default)]
    pub ask_each_time: bool,
    /// Delete cached downloads unused for this many days. `None` = keep forever.
    #[serde(default = "default_keep_days")]
    pub keep_days: Option<u32>,
}

pub const DEFAULT_MEDIA_KEEP_DAYS: u32 = 60;

fn default_keep_days() -> Option<u32> {
    Some(DEFAULT_MEDIA_KEEP_DAYS)
}

impl Default for MediaConfig {
    fn default() -> Self {
        Self {
            save_dir: None,
            ask_each_time: false,
            keep_days: default_keep_days(),
        }
    }
}

fn default_channel_styles() -> HashMap<String, ChannelStyle> {
    let mut m = HashMap::new();
    m.insert(
        "whatsapp".into(),
        ChannelStyle {
            tag: Some("#25D366".into()),
            background: None,
            font: None,
        },
    );
    m.insert(
        "telegram".into(),
        ChannelStyle {
            tag: Some("#2AABEE".into()),
            background: None,
            font: None,
        },
    );
    m.insert(
        "signal".into(),
        ChannelStyle {
            tag: Some("#3A76F0".into()),
            background: None,
            font: None,
        },
    );
    m.insert(
        "messenger".into(),
        ChannelStyle {
            tag: Some("#0084FF".into()),
            background: None,
            font: None,
        },
    );
    m.insert(
        "zalo".into(),
        ChannelStyle {
            tag: Some("#0068FF".into()),
            background: None,
            font: None,
        },
    );
    m.insert(
        "workai".into(),
        ChannelStyle {
            tag: Some("#7C3AED".into()),
            background: None,
            font: None,
        },
    );
    m.insert(
        "instagram".into(),
        ChannelStyle {
            tag: Some("#E1306C".into()),
            background: None,
            font: None,
        },
    );
    m.insert(
        "email".into(),
        ChannelStyle {
            tag: Some("#EA4335".into()),
            background: None,
            font: None,
        },
    );
    m
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppearanceConfig {
    /// `system`, `light`, or `dark`
    #[serde(default = "system_scheme")]
    pub color_scheme: String,
    #[serde(default = "default_theme")]
    pub theme_id: String,
    #[serde(default = "default_datetime_format")]
    pub datetime_format: String,
    #[serde(default = "default_font_scale")]
    pub font_scale: f64,
    #[serde(default)]
    pub tweakcn_css: Option<String>,
    #[serde(default)] pub dark_schedule: Option<String>,
    #[serde(default)] pub dark_from: Option<String>,
    #[serde(default)] pub dark_to: Option<String>,
    #[serde(default)] pub dark_location: Option<String>,
    #[serde(default)] pub dark_latitude: Option<f64>,
    #[serde(default)] pub dark_longitude: Option<f64>,
}

fn system_scheme() -> String {
    "light".into()
}
fn default_theme() -> String {
    "shuttle".into()
}
fn default_datetime_format() -> String {
    "24h_full".into()
}
fn default_font_scale() -> f64 {
    1.0
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            color_scheme: "dark".into(),
            theme_id: default_theme(),
            datetime_format: default_datetime_format(),
            font_scale: default_font_scale(),
            tweakcn_css: None,
            dark_schedule: None,
            dark_from: None, dark_to: None, dark_location: None, dark_latitude: None, dark_longitude: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub quiet_hours_enabled: bool,
    #[serde(default = "default_quiet_start")]
    pub quiet_hours_start: String,
    #[serde(default = "default_quiet_end")]
    pub quiet_hours_end: String,
}

/// Ferdium-style hibernation: stop idle sidecars, optionally wake to poll.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SleepConfig {
    #[serde(default)]
    pub enabled: bool,
    /// Idle minutes before a non-active account is stopped.
    #[serde(default = "default_sleep_after")]
    pub after_minutes: u32,
    /// While sleeping, wake this often to sync. `0` = only when the user opens the account.
    #[serde(default = "default_sleep_check")]
    pub check_minutes: u32,
}

impl Default for SleepConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            after_minutes: default_sleep_after(),
            check_minutes: default_sleep_check(),
        }
    }
}

fn default_sleep_after() -> u32 {
    5
}
fn default_sleep_check() -> u32 {
    15
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivacyConfig {
    /// Send anonymous crash reports via PostHog when enabled.
    #[serde(default)]
    pub crash_reports: bool,
    /// Send anonymous usage and performance diagnostics via PostHog when enabled.
    #[serde(default)]
    pub usage_diagnostics: bool,
    /// Fetch a title, description and image for the first link in a message. The site sees
    /// this device's IP address when a message is opened.
    #[serde(default = "default_true")]
    pub link_previews: bool,
    /// Fetch a small OpenStreetMap image for shared locations. OpenStreetMap sees roughly
    /// where the shared point is, and this device's IP address.
    #[serde(default = "default_true")]
    pub map_tiles: bool,
    /// Load remote images in HTML email. Off blocks every remote image and background URL
    /// until the person chooses to show images for one message.
    #[serde(default)]
    pub email_remote_images: bool,
    /// Lowercase sender addresses whose remote images always load.
    #[serde(default)]
    pub email_image_senders: Vec<String>,
}

impl Default for PrivacyConfig {
    fn default() -> Self {
        Self {
            crash_reports: false,
            usage_diagnostics: false,
            link_previews: true,
            map_tiles: true,
            email_remote_images: false,
            email_image_senders: Vec::new(),
        }
    }
}

fn default_true() -> bool {
    true
}
fn default_unload_hidden_after_secs() -> u32 {
    600
}
fn default_quiet_start() -> String {
    "22:00".into()
}
fn default_quiet_end() -> String {
    "08:00".into()
}

impl Default for NotificationConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            quiet_hours_enabled: false,
            quiet_hours_start: default_quiet_start(),
            quiet_hours_end: default_quiet_end(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ChannelStyle {
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub font: Option<String>,
}

pub struct ConfigStore {
    data_dir: PathBuf,
    legacy_path: PathBuf,
    db: Arc<Database>,
    inner: Mutex<AppConfig>,
}

impl ConfigStore {
    pub fn open(data_dir: &Path, db: Arc<Database>) -> Self {
        let legacy_path = data_dir.join("config.json");
        let mut cfg = load_config(&db, &legacy_path);
        let store_dir = data_dir.to_path_buf();
        if cfg.ai.openrouter_api_key.is_empty() && cfg.integrations.giphy_api_key.is_empty() {
            load_keys(&store_dir, &mut cfg);
        } else {
            // Old versions kept the keys in config.json and SQLite: move them to the keyring,
            // then rewrite both copies without them.
            match save_keys(&store_dir, &cfg) {
                Ok(()) => {
                    let store = Self {
                        data_dir: store_dir,
                        legacy_path,
                        db,
                        inner: Mutex::new(cfg.clone()),
                    };
                    if store.persist(&cfg).is_ok() {
                        store.db.scrub_deleted_data();
                        tracing::info!("moved API keys from settings to the OS keyring");
                    }
                    return store;
                }
                Err(err) => tracing::warn!("could not move API keys to the keyring: {err}"),
            }
        }
        Self {
            data_dir: store_dir,
            legacy_path,
            db,
            inner: Mutex::new(cfg),
        }
    }

    /// The full config including API keys. Rust-side use only; never hand this to the frontend.
    pub fn get(&self) -> AppConfig {
        self.inner.lock().clone()
    }

    /// Saves settings. The API keys in `cfg` are ignored: the frontend never holds them, so the
    /// stored ones are kept. Change a key with [`ConfigStore::set_api_key`].
    pub fn save(&self, mut cfg: AppConfig) -> Result<AppConfig, String> {
        {
            let current = self.inner.lock();
            cfg.ai.openrouter_api_key = current.ai.openrouter_api_key.clone();
            cfg.integrations.giphy_api_key = current.integrations.giphy_api_key.clone();
        }
        self.persist(&cfg)?;
        *self.inner.lock() = cfg.clone();
        Ok(cfg.public_view())
    }

    /// Sets (or, with an empty value, removes) one API key. `kind` is `openrouter` or `giphy`.
    pub fn set_api_key(&self, kind: &str, value: &str) -> Result<AppConfig, String> {
        let mut cfg = self.inner.lock().clone();
        let value = value.trim().to_string();
        match kind {
            "openrouter" => cfg.ai.openrouter_api_key = value,
            "giphy" => cfg.integrations.giphy_api_key = value,
            _ => return Err("Unknown key".into()),
        }
        save_keys(&self.data_dir, &cfg)?;
        *self.inner.lock() = cfg.clone();
        Ok(cfg.public_view())
    }

    fn persist(&self, cfg: &AppConfig) -> Result<(), String> {
        // Keys are `skip_serializing`, so neither copy can contain them.
        let json = serde_json::to_string(cfg).map_err(|e| e.to_string())?;
        self.db
            .set_app_setting("config", &json)
            .map_err(|e| e.to_string())?;
        // Keep config.json as a backward-compatible backup copy.
        write_private(
            &self.legacy_path,
            &serde_json::to_string_pretty(cfg).unwrap_or(json),
        );
        Ok(())
    }
}

fn write_private(path: &Path, contents: &str) {
    if std::fs::write(path, contents).is_ok() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
    }
}

fn save_keys(data_dir: &Path, cfg: &AppConfig) -> Result<(), String> {
    // `replace` (not merge) so an empty value really removes the key.
    crate::secrets::replace(
        data_dir,
        SECRETS_ID,
        &serde_json::json!({
            "openrouter_api_key": cfg.ai.openrouter_api_key,
            "giphy_api_key": cfg.integrations.giphy_api_key,
        }),
    )
}

fn load_keys(data_dir: &Path, cfg: &mut AppConfig) {
    let v = crate::secrets::load(data_dir, SECRETS_ID);
    let get = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    cfg.ai.openrouter_api_key = get("openrouter_api_key");
    cfg.integrations.giphy_api_key = get("giphy_api_key");
}

/// Every save writes all settings, so one nobody touched is stored with the default of its day.
/// Unloading used to be off with a wait of 120 seconds; that pair now means "never chosen".
fn with_new_defaults(mut cfg: AppConfig) -> AppConfig {
    if !cfg.performance.unload_hidden_window && cfg.performance.unload_hidden_after_secs == 120 {
        cfg.performance = PerformanceConfig {
            low_memory_webview: cfg.performance.low_memory_webview,
            ..PerformanceConfig::default()
        };
    }
    cfg
}

fn load_config(db: &Database, legacy_path: &Path) -> AppConfig {
    if let Ok(Some(json)) = db.get_app_setting("config") {
        if let Ok(cfg) = serde_json::from_str(&json) {
            return with_new_defaults(cfg);
        }
    }
    if legacy_path.exists() {
        if let Ok(json) = std::fs::read_to_string(legacy_path) {
            if let Ok(cfg) = serde_json::from_str::<AppConfig>(&json) {
                let _ = db.set_app_setting("config", &json);
                return with_new_defaults(cfg);
            }
        }
    }
    let cfg = AppConfig::default();
    if let Ok(json) = serde_json::to_string(&cfg) {
        let _ = db.set_app_setting("config", &json);
        write_private(legacy_path, &serde_json::to_string_pretty(&cfg).unwrap_or(json));
    }
    cfg
}

#[cfg(test)]
mod media_config_tests {
    use super::*;

    #[test]
    fn unloading_follows_its_new_default_unless_it_was_chosen() {
        let load = |on: bool, secs: u32| {
            let json = format!(r#"{{"performance":{{"unload_hidden_window":{on},"unload_hidden_after_secs":{secs}}}}}"#);
            let kept = with_new_defaults(serde_json::from_str(&json).unwrap()).performance;
            (kept.unload_hidden_window, kept.unload_hidden_after_secs)
        };
        assert_eq!(load(false, 120), (true, 600));
        assert_eq!(load(false, 600), (false, 600));
        assert_eq!(load(true, 120), (true, 120));
    }

    #[test]
    fn media_defaults_keep_sixty_days_and_save_to_documents() {
        // An old config without a `media` section gets the defaults.
        let cfg: AppConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(cfg.media.keep_days, Some(60));
        assert!(!cfg.media.ask_each_time);
        assert!(cfg.media.save_dir.is_none());
        // A section with only some fields keeps 60 days for the rest.
        let cfg: AppConfig = serde_json::from_str(r#"{"media":{"ask_each_time":true}}"#).unwrap();
        assert_eq!(cfg.media.keep_days, Some(60));
        assert!(cfg.media.ask_each_time);
        // `null` is "keep forever", not "use the default".
        let cfg: AppConfig = serde_json::from_str(r#"{"media":{"keep_days":null}}"#).unwrap();
        assert_eq!(cfg.media.keep_days, None);
        // The retired per-kind retention block is ignored.
        let cfg: AppConfig =
            serde_json::from_str(r#"{"media_retention":{"images_days":3}}"#).unwrap();
        assert_eq!(cfg.media.keep_days, Some(60));
    }
}

#[cfg(test)]
mod api_key_tests {
    use super::*;

    #[test]
    fn hint_shows_three_characters_at_each_end() {
        assert_eq!(key_hint("sk-or-v1-abcdef123456"), "sk-…456");
        assert_eq!(key_hint(""), "");
        assert_eq!(key_hint("short"), "••••••");
    }

    #[test]
    fn keys_never_serialize_but_legacy_json_still_loads() {
        let legacy = r#"{"ai":{"openrouter_api_key":"sk-or-v1-abcdef123456","model":"m"},
            "integrations":{"giphy_api_key":"GIPHYKEY1234567"}}"#;
        let cfg: AppConfig = serde_json::from_str(legacy).unwrap();
        assert_eq!(cfg.ai.openrouter_api_key, "sk-or-v1-abcdef123456");
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(!json.contains("abcdef123456") && !json.contains("GIPHYKEY"));
        let public = serde_json::to_string(&cfg.public_view()).unwrap();
        assert!(!public.contains("abcdef123456") && !public.contains("GIPHYKEY"));
        assert!(public.contains("sk-…456") && public.contains("GIP…567"));
    }
}

#[cfg(test)]
mod email_config_tests {
    use super::*;

    #[test]
    fn remote_images_are_off_unless_already_chosen() {
        let fresh: AppConfig = serde_json::from_str("{}").unwrap();
        assert!(!fresh.privacy.email_remote_images);
        assert_eq!(fresh.email_undo_send_seconds, 5);
        let older: AppConfig = serde_json::from_str(r#"{"privacy":{}}"#).unwrap();
        assert!(!older.privacy.email_remote_images);
        let chosen: AppConfig =
            serde_json::from_str(r#"{"privacy":{"email_remote_images":true}}"#).unwrap();
        assert!(chosen.privacy.email_remote_images);
    }
}
