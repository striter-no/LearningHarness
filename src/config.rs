//! Application configuration: `~/.learningharness/config.toml`.
//!
//! The file holds providers (OpenAI-compatible endpoints with their own key and proxy),
//! the models each provider offers, which model plays which role, dictation and theme
//! preferences. It is written atomically with owner-only permissions because it contains API keys.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const APP_DIR: &str = ".learningharness";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DictationMode {
    /// Record while the microphone button / hotkey is held.
    #[default]
    Hold,
    /// Click once to start, click again (or a pause, when `auto_stop` is on) to stop.
    Toggle,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModelRef {
    pub provider: String,
    pub model: String,
}

impl ModelRef {
    pub fn is_set(&self) -> bool {
        !self.provider.is_empty() && !self.model.is_empty()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModelDef {
    /// Model id as the provider's API expects it.
    pub id: String,
    /// Optional human-readable name shown in the UI.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
}

impl ModelDef {
    pub fn display(&self) -> &str {
        if self.label.is_empty() { &self.id } else { &self.label }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Provider {
    pub name: String,
    /// OpenAI-compatible base URL, e.g. `https://api.openai.com/v1`.
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
    /// Optional proxy for this provider only, e.g. `socks5://127.0.0.1:1080`.
    #[serde(default)]
    pub proxy: String,
    #[serde(default)]
    pub models: Vec<ModelDef>,
}

impl Provider {
    pub fn endpoint(&self, path: &str) -> String {
        format!("{}/{}", self.base_url.trim_end_matches('/'), path)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ModelSelection {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<ModelRef>,
    /// Optional override for probing, planning and teaching.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tutor: Option<ModelRef>,
    /// Optional override for exams and grading.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exam: Option<ModelRef>,
}

/// Which model a conversation is run with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Tutor,
    Exam,
}

/// Model call parameters editable in `config.toml` (`[llm]` section).
///
/// `context_window` is an approximate token budget: older messages are dropped to fit
/// (the system prompt and the newest turns are always kept). `output_window` maps to
/// `max_tokens`. `reasoning_levels` lists the effort levels the provider understands and
/// `default_reasoning` picks one ("off" sends no reasoning parameter at all).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct LlmSettings {
    pub context_window: u32,
    pub output_window: u32,
    pub reasoning_levels: Vec<String>,
    pub default_reasoning: String,
}

impl Default for LlmSettings {
    fn default() -> Self {
        Self {
            context_window: 128_000,
            output_window: 8_192,
            reasoning_levels: ["off", "minimal", "low", "medium", "high"].iter().map(|s| s.to_string()).collect(),
            default_reasoning: "off".into(),
        }
    }
}

impl LlmSettings {
    /// The effort level to send, or `None` when reasoning should stay off.
    pub fn reasoning(&self) -> Option<&str> {
        let level = self.default_reasoning.trim();
        if level.is_empty() || level.eq_ignore_ascii_case("off") {
            return None;
        }
        if self.reasoning_levels.iter().any(|l| l.eq_ignore_ascii_case(level)) {
            Some(level)
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct TutorSettings {
    pub exam_min_questions: u8,
    pub exam_max_questions: u8,
    pub ladder_min_levels: u8,
    pub ladder_max_levels: u8,
    /// Number of tasks in one practice round.
    pub practice_questions: u8,
}

impl Default for TutorSettings {
    fn default() -> Self {
        Self {
            exam_min_questions: 8,
            exam_max_questions: 15,
            ladder_min_levels: 5,
            ladder_max_levels: 8,
            practice_questions: 5,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct DictationSettings {
    pub mode: DictationMode,
    /// In toggle mode, stop automatically when a pause is detected.
    pub auto_stop: bool,
    /// tinyasr language pack to use (file name without extension), e.g. `en-ru-uk`.
    pub pack: String,
    /// Which language code inside the pack to recognise.
    pub language: String,
}

impl Default for DictationSettings {
    fn default() -> Self {
        Self {
            mode: DictationMode::Hold,
            auto_stop: true,
            pack: "en-ru-uk".into(),
            language: "ru".into(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    pub theme: Theme,
    /// UI language: `ru` or `en`.
    pub language: String,
    #[serde(default)]
    pub ui: UiSettings,
    #[serde(default)]
    pub llm: LlmSettings,
    #[serde(default)]
    pub tutor: TutorSettings,
    #[serde(default)]
    pub dictation: DictationSettings,
    #[serde(default)]
    pub providers: Vec<Provider>,
    #[serde(default)]
    pub models: ModelSelection,
}

/// Interface and font scaling (1.0 = normal).
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct UiSettings {
    pub scale: f32,
    pub font_scale: f32,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self { scale: 1.0, font_scale: 1.0 }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            language: "ru".into(),
            ui: UiSettings::default(),
            llm: LlmSettings::default(),
            tutor: TutorSettings::default(),
            dictation: DictationSettings::default(),
            providers: Vec::new(),
            models: ModelSelection::default(),
        }
    }
}

#[derive(thiserror::Error, Debug)]
pub enum ConfigError {
    #[error("failed to read {path}: {source}")]
    Read { path: PathBuf, #[source] source: std::io::Error },
    #[error("failed to parse {path}: {source}")]
    Parse { path: PathBuf, #[source] source: toml::de::Error },
    #[error("failed to write {path}: {source}")]
    Write { path: PathBuf, #[source] source: std::io::Error },
}

pub fn app_dir() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from(".")).join(APP_DIR)
}

pub fn sessions_dir() -> PathBuf {
    app_dir().join("sessions")
}

pub fn models_dir() -> PathBuf {
    app_dir().join("models")
}

pub fn config_path() -> PathBuf {
    app_dir().join("config.toml")
}

impl Config {
    pub fn load() -> Result<Config, ConfigError> {
        Self::load_from(config_path())
    }

    pub fn load_from(path: impl AsRef<Path>) -> Result<Config, ConfigError> {
        let path = path.as_ref().to_path_buf();
        match fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).map_err(|source| ConfigError::Parse { path, source }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(source) => Err(ConfigError::Read { path, source }),
        }
    }

    pub fn save(&self) -> Result<(), ConfigError> {
        self.save_to(config_path())
    }

    pub fn save_to(&self, path: impl AsRef<Path>) -> Result<(), ConfigError> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let text = toml::to_string_pretty(self).expect("config serialises");
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, text.as_bytes())
            .and_then(|_| set_private(&tmp))
            .and_then(|_| fs::rename(&tmp, &path))
            .map_err(|source| ConfigError::Write { path, source })
    }

    pub fn provider(&self, name: &str) -> Option<&Provider> {
        self.providers.iter().find(|p| p.name == name)
    }

    pub fn provider_mut(&mut self, name: &str) -> Option<&mut Provider> {
        self.providers.iter_mut().find(|p| p.name == name)
    }

    /// Resolve the model to use for a role: the role override if set, else the default.
    pub fn model_for(&self, role: Role) -> Option<(&Provider, &ModelDef)> {
        let reference = match role {
            Role::Tutor => self.models.tutor.as_ref().or(self.models.default.as_ref()),
            Role::Exam => self.models.exam.as_ref().or(self.models.default.as_ref()),
        }?;
        let provider = self.provider(&reference.provider)?;
        let model = provider.models.iter().find(|m| m.id == reference.model)?;
        Some((provider, model))
    }

    pub fn is_configured(&self) -> bool {
        self.model_for(Role::Tutor).is_some()
    }

    /// A unique provider name based on `base`.
    pub fn unique_provider_name(&self, base: &str) -> String {
        let base = if base.trim().is_empty() { "Provider" } else { base.trim() };
        let mut name = base.to_string();
        let mut n = 2;
        while self.provider(&name).is_some() {
            name = format!("{base} {n}");
            n += 1;
        }
        name
    }
}

fn set_private(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_role_resolution() {
        let mut config = Config::default();
        config.providers.push(Provider {
            name: "A".into(),
            base_url: "https://a.example/v1/".into(),
            api_key: "k".into(),
            proxy: "socks5://127.0.0.1:1080".into(),
            models: vec![ModelDef { id: "m1".into(), label: String::new() }, ModelDef { id: "m2".into(), label: "Two".into() }],
        });
        config.models.default = Some(ModelRef { provider: "A".into(), model: "m1".into() });
        config.models.exam = Some(ModelRef { provider: "A".into(), model: "m2".into() });
        let dir = std::env::temp_dir().join(format!("lh-config-test-{}", std::process::id()));
        let path = dir.join("config.toml");
        config.save_to(&path).unwrap();
        let loaded = Config::load_from(&path).unwrap();
        assert_eq!(loaded.model_for(Role::Tutor).unwrap().1.id, "m1");
        assert_eq!(loaded.model_for(Role::Exam).unwrap().1.id, "m2");
        assert_eq!(loaded.provider("A").unwrap().endpoint("chat/completions"), "https://a.example/v1/chat/completions");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn llm_section_parses_and_defaults() {
        let text = r#"
theme = "dark"
language = "ru"

[llm]
context_window = 64000
output_window = 4096
reasoning_levels = ["off", "low", "high"]
default_reasoning = "low"
"#;
        let cfg: Config = toml::from_str(text).unwrap();
        assert_eq!(cfg.llm.context_window, 64_000);
        assert_eq!(cfg.llm.output_window, 4_096);
        assert_eq!(cfg.llm.reasoning(), Some("low"));

        let default = Config::default();
        assert_eq!(default.llm.context_window, 128_000);
        assert_eq!(default.llm.reasoning(), None);

        // An unknown level falls back to sending nothing rather than breaking providers.
        let broken = LlmSettings { default_reasoning: "turbo".into(), ..LlmSettings::default() };
        assert_eq!(broken.reasoning(), None);
    }

    #[test]
    fn unique_names() {
        let mut config = Config::default();
        config.providers.push(Provider { name: "OpenAI".into(), base_url: String::new(), api_key: String::new(), proxy: String::new(), models: vec![] });
        assert_eq!(config.unique_provider_name("OpenAI"), "OpenAI 2");
        assert_eq!(config.unique_provider_name("  "), "Provider");
    }
}
