use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

static CONFIG_PATH_OVERRIDE: RwLock<Option<PathBuf>> = RwLock::new(None);

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    #[serde(default)]
    pub profile: Profile,
    #[serde(default)]
    pub units: Units,
    #[serde(default)]
    pub aliases: HashMap<String, String>,
    #[serde(default)]
    pub alerts: Alerts,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Profile {
    pub height_cm: Option<f64>,
    pub birth_year: Option<u16>,
    pub gender: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sex: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity_level: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calorie_budget: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protein_target_g: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fat_limit_g: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fruit_limit_g: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dietary_rules: Vec<String>,
    #[serde(default)]
    pub conditions: Vec<String>,
    pub primary_exercise: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Units {
    #[serde(default = "default_system")]
    pub system: String,
    #[serde(default = "default_weight_unit")]
    pub weight: String,
    #[serde(default = "default_height_unit")]
    pub height: String,
    #[serde(default = "default_water_unit")]
    pub water: String,
    #[serde(default = "default_temperature_unit")]
    pub temperature: String,
}

fn default_system() -> String {
    "metric".to_string()
}
fn default_weight_unit() -> String {
    "kg".to_string()
}
fn default_height_unit() -> String {
    "cm".to_string()
}
fn default_water_unit() -> String {
    "ml".to_string()
}
fn default_temperature_unit() -> String {
    "celsius".to_string()
}

impl Default for Units {
    fn default() -> Self {
        Self {
            system: "metric".to_string(),
            weight: "kg".to_string(),
            height: "cm".to_string(),
            water: "ml".to_string(),
            temperature: "celsius".to_string(),
        }
    }
}

impl Units {
    pub fn imperial() -> Self {
        Self {
            system: "imperial".to_string(),
            weight: "lbs".to_string(),
            height: "ft".to_string(),
            water: "fl_oz".to_string(),
            temperature: "fahrenheit".to_string(),
        }
    }

    pub fn is_imperial(&self) -> bool {
        self.system == "imperial"
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Alerts {
    pub pain_threshold: u8,
    pub pain_consecutive_days: u8,
}

impl Default for Alerts {
    fn default() -> Self {
        Self {
            pain_threshold: 5,
            pain_consecutive_days: 3,
        }
    }
}

impl Config {
    /// Override the active config file path for this process (used by `--config <path>`).
    pub fn set_path_override(path: Option<PathBuf>) {
        if let Ok(mut guard) = CONFIG_PATH_OVERRIDE.write() {
            *guard = path;
        }
    }

    /// Load config from the active path (`--config` override or default), or return defaults.
    pub fn load() -> anyhow::Result<Self> {
        Self::load_from(&Self::path())
    }

    /// Load config from an explicit path, or return defaults if the file does not exist.
    pub fn load_from(path: &Path) -> anyhow::Result<Self> {
        if path.exists() {
            let contents = std::fs::read_to_string(path)?;
            Ok(toml::from_str(&contents)?)
        } else {
            Ok(Self::default())
        }
    }

    /// Atomically load, mutate, and save the active config under an advisory file lock,
    /// preserving any unrecognized TOML sections and keys.
    pub fn update<F>(mutate: F) -> anyhow::Result<Self>
    where
        F: FnOnce(&mut Self) -> anyhow::Result<()>,
    {
        Self::update_at(&Self::path(), mutate)
    }

    /// Atomically load, mutate, and save config at `path` under an advisory file lock,
    /// preserving any unrecognized TOML sections and keys.
    pub fn update_at<F>(path: &Path, mutate: F) -> anyhow::Result<Self>
    where
        F: FnOnce(&mut Self) -> anyhow::Result<()>,
    {
        let _lock = acquire_config_lock(path)?;
        let (existing_table, mut config) = read_existing_doc_and_config(path)?;
        mutate(&mut config)?;
        write_merged_config_atomic(path, existing_table, &config)?;
        Ok(config)
    }

    /// Save config to the active path atomically under an advisory file lock,
    /// preserving any unrecognized TOML sections and keys already in the file.
    pub fn save(&self) -> anyhow::Result<()> {
        self.save_to(&Self::path())
    }

    /// Save config to an explicit path atomically under an advisory file lock,
    /// preserving any unrecognized TOML sections and keys already in the file.
    pub fn save_to(&self, path: &Path) -> anyhow::Result<()> {
        let _lock = acquire_config_lock(path)?;
        let (existing_table, _) = read_existing_doc_and_config(path)?;
        write_merged_config_atomic(path, existing_table, self)
    }

    /// Resolve an alias to a metric type, or return the input unchanged.
    pub fn resolve_alias(&self, input: &str) -> String {
        self.aliases
            .get(input)
            .cloned()
            .unwrap_or_else(|| input.to_string())
    }

    /// Default aliases from the spec.
    pub fn default_aliases() -> HashMap<String, String> {
        let mut m = HashMap::new();
        m.insert("w".into(), "weight".into());
        m.insert("bf".into(), "body_fat".into());
        m.insert("c".into(), "cardio".into());
        m.insert("s".into(), "strength".into());
        m.insert("sl".into(), "sleep_hours".into());
        m.insert("sq".into(), "sleep_quality".into());
        m.insert("wa".into(), "water".into());
        m.insert("p".into(), "pain".into());
        m.insert("so".into(), "soreness".into());
        m.insert("cal".into(), "calories_in".into());
        m.insert("st".into(), "screen_time".into());
        m
    }

    /// Resolve the effective timezone from config (or system local timezone if unset/empty).
    pub fn resolve_tz(&self) -> anyhow::Result<crate::core::tz::AppTz> {
        crate::core::tz::AppTz::resolve(self.timezone.as_deref())
    }

    pub fn data_dir() -> PathBuf {
        if let Ok(home) = std::env::var("OPENVITAL_HOME") {
            return PathBuf::from(home);
        }
        dirs::home_dir()
            .expect("cannot resolve home directory")
            .join(".openvital")
    }

    pub fn path() -> PathBuf {
        if let Ok(guard) = CONFIG_PATH_OVERRIDE.read()
            && let Some(ref p) = *guard
        {
            return p.clone();
        }
        Self::data_dir().join("config.toml")
    }

    pub fn db_path() -> PathBuf {
        Self::data_dir().join("data.db")
    }
}

fn ensure_parent_dir(path: &Path) -> anyhow::Result<PathBuf> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let existed = parent.exists();
    if !existed {
        std::fs::create_dir_all(&parent)?;
    }
    #[cfg(unix)]
    if !existed && parent == Config::data_dir() {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700));
    }
    Ok(parent)
}

fn acquire_config_lock(path: &Path) -> anyhow::Result<std::fs::File> {
    let parent = ensure_parent_dir(path)?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config.toml");
    let lock_path = parent.join(format!(".{file_name}.lock"));

    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let lock_file = opts.open(&lock_path)?;
    lock_file.lock()?;
    Ok(lock_file)
}

fn read_existing_doc_and_config(path: &Path) -> anyhow::Result<(toml::Table, Config)> {
    if path.exists() {
        let raw = std::fs::read_to_string(path)?;
        let table: toml::Table = toml::from_str(&raw)?;
        let config: Config = toml::from_str(&raw)?;
        Ok((table, config))
    } else {
        Ok((toml::Table::new(), Config::default()))
    }
}

const KNOWN_PROFILE_KEYS: &[&str] = &[
    "height_cm",
    "birth_year",
    "gender",
    "sex",
    "activity_level",
    "calorie_budget",
    "protein_target_g",
    "fat_limit_g",
    "fruit_limit_g",
    "dietary_rules",
    "conditions",
    "primary_exercise",
];

const KNOWN_UNITS_KEYS: &[&str] = &["system", "weight", "height", "water", "temperature"];
const KNOWN_ALERTS_KEYS: &[&str] = &["pain_threshold", "pain_consecutive_days"];

fn merge_known_subtable(
    doc: &mut toml::Table,
    section: &str,
    updated_val: Option<&toml::Value>,
    known_keys: &[&str],
) {
    let mut section_table = match doc.get(section) {
        Some(toml::Value::Table(t)) => t.clone(),
        _ => toml::Table::new(),
    };
    let updated_table = match updated_val {
        Some(toml::Value::Table(t)) => t,
        _ => {
            for k in known_keys {
                section_table.remove(*k);
            }
            if section_table.is_empty() {
                doc.remove(section);
            } else {
                doc.insert(section.to_string(), toml::Value::Table(section_table));
            }
            return;
        }
    };

    for &k in known_keys {
        if let Some(v) = updated_table.get(k) {
            section_table.insert(k.to_string(), v.clone());
        } else {
            section_table.remove(k);
        }
    }
    doc.insert(section.to_string(), toml::Value::Table(section_table));
}

fn write_merged_config_atomic(
    path: &Path,
    mut doc: toml::Table,
    config: &Config,
) -> anyhow::Result<()> {
    let parent = ensure_parent_dir(path)?;
    let updated_val = toml::Value::try_from(config)?;
    let updated = updated_val
        .as_table()
        .ok_or_else(|| anyhow::anyhow!("serialized config is not a TOML table"))?;

    // Merge known top-level keys while preserving all unknown sections/keys.
    if let Some(tz) = updated.get("timezone") {
        doc.insert("timezone".to_string(), tz.clone());
    } else {
        doc.remove("timezone");
    }

    merge_known_subtable(
        &mut doc,
        "profile",
        updated.get("profile"),
        KNOWN_PROFILE_KEYS,
    );
    merge_known_subtable(&mut doc, "units", updated.get("units"), KNOWN_UNITS_KEYS);
    merge_known_subtable(&mut doc, "alerts", updated.get("alerts"), KNOWN_ALERTS_KEYS);

    if let Some(aliases) = updated.get("aliases") {
        doc.insert("aliases".to_string(), aliases.clone());
    } else {
        doc.remove("aliases");
    }

    let contents = toml::to_string_pretty(&doc)?;

    // Write to a uniquely named temporary file in the same directory and atomically rename.
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config.toml");
    let tmp_name = format!(
        ".{}.{}.{}.tmp",
        file_name,
        std::process::id(),
        uuid::Uuid::new_v4()
    );
    let tmp_path = parent.join(tmp_name);

    let write_res = (|| -> anyhow::Result<()> {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut tmp_file = options.open(&tmp_path)?;
        tmp_file.write_all(contents.as_bytes())?;
        tmp_file.sync_all()?;
        drop(tmp_file);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600));
        }

        #[cfg(windows)]
        if path.exists() {
            let _ = std::fs::remove_file(path);
        }

        std::fs::rename(&tmp_path, path)?;
        Ok(())
    })();

    if write_res.is_err() {
        let _ = std::fs::remove_file(&tmp_path);
    }
    write_res
}
