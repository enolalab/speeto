use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    En,
    #[default]
    Vi,
    Cn,
    Fr,
    Es,
    Jp,
    Kr,
    Br,
    Ru,
}

impl Language {
    pub const ALL: [Self; 9] = [
        Self::En,
        Self::Vi,
        Self::Cn,
        Self::Fr,
        Self::Es,
        Self::Jp,
        Self::Kr,
        Self::Br,
        Self::Ru,
    ];

    pub const fn code(self) -> &'static str {
        match self {
            Self::En => "EN",
            Self::Vi => "VI",
            Self::Cn => "CN",
            Self::Fr => "FR",
            Self::Es => "ES",
            Self::Jp => "JP",
            Self::Kr => "KR",
            Self::Br => "BR",
            Self::Ru => "RU",
        }
    }

    pub const fn iso_code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Vi => "vi",
            Self::Cn => "zh",
            Self::Fr => "fr",
            Self::Es => "es",
            Self::Jp => "ja",
            Self::Kr => "ko",
            Self::Br => "pt",
            Self::Ru => "ru",
        }
    }

    pub const fn file_suffix(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Vi => "vi",
            Self::Cn => "zh",
            Self::Fr => "fr",
            Self::Es => "es",
            Self::Jp => "ja",
            Self::Kr => "ko",
            Self::Br => "pt-br",
            Self::Ru => "ru",
        }
    }

    pub const fn native_name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::Vi => "Tiếng Việt",
            Self::Cn => "简体中文",
            Self::Fr => "Français",
            Self::Es => "Español",
            Self::Jp => "日本語",
            Self::Kr => "한국어",
            Self::Br => "Português (BR)",
            Self::Ru => "Русский",
        }
    }

    pub const fn english_name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::Vi => "Vietnamese",
            Self::Cn => "Simplified Chinese",
            Self::Fr => "French",
            Self::Es => "Spanish",
            Self::Jp => "Japanese",
            Self::Kr => "Korean",
            Self::Br => "Brazilian Portuguese",
            Self::Ru => "Russian",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::En => "EN · English",
            Self::Vi => "VI · Tiếng Việt",
            Self::Cn => "CN · 简体中文",
            Self::Fr => "FR · Français",
            Self::Es => "ES · Español",
            Self::Jp => "JP · 日本語",
            Self::Kr => "KR · 한국어",
            Self::Br => "BR · Português (BR)",
            Self::Ru => "RU · Русский",
        }
    }

    pub const fn max_line_chars(self) -> usize {
        match self {
            Self::Cn | Self::Jp => 20,
            Self::Kr => 28,
            _ => 42,
        }
    }

    pub const fn uses_no_space_wrapping(self) -> bool {
        matches!(self, Self::Cn | Self::Jp)
    }
}

impl fmt::Display for Language {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum SourceLanguage {
    #[default]
    Auto,
    En,
    Vi,
    Cn,
    Fr,
    Es,
    Jp,
    Kr,
    Br,
    Ru,
}

impl SourceLanguage {
    pub const ALL: [Self; 10] = [
        Self::Auto,
        Self::En,
        Self::Vi,
        Self::Cn,
        Self::Fr,
        Self::Es,
        Self::Jp,
        Self::Kr,
        Self::Br,
        Self::Ru,
    ];

    pub const fn as_language(self) -> Option<Language> {
        match self {
            Self::Auto => None,
            Self::En => Some(Language::En),
            Self::Vi => Some(Language::Vi),
            Self::Cn => Some(Language::Cn),
            Self::Fr => Some(Language::Fr),
            Self::Es => Some(Language::Es),
            Self::Jp => Some(Language::Jp),
            Self::Kr => Some(Language::Kr),
            Self::Br => Some(Language::Br),
            Self::Ru => Some(Language::Ru),
        }
    }

    pub const fn whisper_code(self) -> Option<&'static str> {
        match self.as_language() {
            Some(lang) => Some(lang.iso_code()),
            None => None,
        }
    }

    pub const fn code(self) -> &'static str {
        match self.as_language() {
            Some(lang) => lang.code(),
            None => "AUTO",
        }
    }

    pub const fn english_name(self) -> &'static str {
        match self.as_language() {
            Some(lang) => lang.english_name(),
            None => "Auto-detected",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ColabGpuOrder {
    #[default]
    L4ThenT4,
    T4ThenL4,
    T4Only,
    L4Only,
    A100ThenL4ThenT4,
}

impl ColabGpuOrder {
    pub const ALL: [Self; 5] = [
        Self::L4ThenT4,
        Self::T4ThenL4,
        Self::T4Only,
        Self::L4Only,
        Self::A100ThenL4ThenT4,
    ];

    pub fn candidates(self) -> Vec<String> {
        match self {
            Self::L4ThenT4 => vec!["L4".into(), "T4".into()],
            Self::T4ThenL4 => vec!["T4".into(), "L4".into()],
            Self::T4Only => vec!["T4".into()],
            Self::L4Only => vec!["L4".into()],
            Self::A100ThenL4ThenT4 => vec!["A100".into(), "L4".into(), "T4".into()],
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::L4ThenT4 => "L4 → T4",
            Self::T4ThenL4 => "T4 → L4",
            Self::T4Only => "T4",
            Self::L4Only => "L4",
            Self::A100ThenL4ThenT4 => "A100 → L4 → T4",
        }
    }
}

impl fmt::Display for ColabGpuOrder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum LlmModelPreset {
    #[default]
    Gemma4_12B,
    Gemma4E4b,
    Qwen25_7B,
}

impl LlmModelPreset {
    pub const ALL: [Self; 3] = [Self::Gemma4_12B, Self::Gemma4E4b, Self::Qwen25_7B];

    pub const fn repo_id(self) -> &'static str {
        match self {
            Self::Gemma4_12B => "google/gemma-4-12B-it",
            Self::Gemma4E4b => "google/gemma-4-E4B-it",
            Self::Qwen25_7B => "Qwen/Qwen2.5-7B-Instruct",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Gemma4_12B => "Gemma 4 12B · google/gemma-4-12B-it",
            Self::Gemma4E4b => "Gemma 4 E4B · google/gemma-4-E4B-it",
            Self::Qwen25_7B => "Qwen 2.5 7B · Qwen/Qwen2.5-7B-Instruct",
        }
    }

    pub const fn gguf_spec(self) -> (&'static str, &'static str) {
        match self {
            Self::Gemma4_12B => ("unsloth/gemma-4-12b-it-GGUF", "gemma-4-12b-it-Q4_K_M.gguf"),
            Self::Gemma4E4b => ("unsloth/gemma-4-E4B-it-GGUF", "gemma-4-E4B-it-Q4_K_M.gguf"),
            Self::Qwen25_7B => (
                "bartowski/Qwen2.5-7B-Instruct-GGUF",
                "Qwen2.5-7B-Instruct-Q4_K_M.gguf",
            ),
        }
    }

    pub fn gguf_spec_for_repo(repo_id: &str) -> Option<(&'static str, &'static str)> {
        Self::ALL
            .into_iter()
            .find(|preset| preset.repo_id().eq_ignore_ascii_case(repo_id.trim()))
            .map(Self::gguf_spec)
    }
}

impl fmt::Display for LlmModelPreset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

pub const DEFAULT_DRIVE_FOLDER: &str = "Speeto";
pub const DEFAULT_PAD_PCT: u32 = 15;
pub const DEFAULT_FONT_SIZE: u32 = 20;
pub const DEFAULT_MAX_LINE: u32 = 42;

fn default_drive_folder() -> String {
    DEFAULT_DRIVE_FOLDER.to_string()
}

const fn default_pad_pct() -> u32 {
    DEFAULT_PAD_PCT
}

const fn default_font_size() -> u32 {
    DEFAULT_FONT_SIZE
}

const fn default_max_line() -> u32 {
    DEFAULT_MAX_LINE
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Prefs {
    #[serde(default)]
    pub ui_lang: Language,
    #[serde(default)]
    pub default_source_lang: SourceLanguage,
    #[serde(default)]
    pub default_target_lang: Language,
    #[serde(default)]
    pub colab_gpu: ColabGpuOrder,
    #[serde(default)]
    pub llm_model: LlmModelPreset,
    #[serde(default)]
    pub drive_enabled: bool,
    #[serde(default = "default_drive_folder")]
    pub drive_folder: String,
    #[serde(default)]
    pub onboarding_dismissed: bool,
    #[serde(default = "default_pad_pct")]
    pub pad_pct: u32,
    #[serde(default = "default_font_size")]
    pub font_size: u32,
    #[serde(default = "default_max_line")]
    pub max_line: u32,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            ui_lang: Language::Vi,
            default_source_lang: SourceLanguage::Auto,
            default_target_lang: Language::Vi,
            colab_gpu: ColabGpuOrder::L4ThenT4,
            llm_model: LlmModelPreset::Gemma4_12B,
            drive_enabled: false,
            drive_folder: DEFAULT_DRIVE_FOLDER.to_string(),
            onboarding_dismissed: false,
            pad_pct: DEFAULT_PAD_PCT,
            font_size: DEFAULT_FONT_SIZE,
            max_line: DEFAULT_MAX_LINE,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DriveStatus {
    pub rclone_installed: bool,
    pub rclone_version: Option<String>,
    pub rclone_binary: Option<String>,
    pub connected: bool,
    pub config_path: Option<String>,
    pub folder: String,
    pub total_bytes: Option<u64>,
    pub used_bytes: Option<u64>,
    pub free_bytes: Option<u64>,
    pub cached_models: Vec<String>,
    pub has_wheels: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ColabReload {
    pub root: Option<std::path::PathBuf>,
    pub gpu_candidates: Option<Vec<String>>,
    pub llm_model: Option<String>,
    pub hf_token: Option<String>,
    pub drive_enabled: Option<bool>,
    pub drive_folder: Option<String>,
    pub rclone_config: Option<std::path::PathBuf>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ColabSessionInfo {
    pub name: String,
    pub endpoint: String,
    pub hardware: String,
    pub shape: String,
    pub variant: String,
    pub orphaned: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ColabStatus {
    pub installed: bool,
    pub binary: Option<String>,
    pub version: Option<String>,
    pub update_available: Option<String>,
    pub authenticated: bool,
    pub email: Option<String>,
    pub auth_provider: Option<String>,
    pub balance_cu: Option<String>,
    pub usage_rate: Option<String>,
    pub active_assignments: Option<usize>,
    pub sessions: Vec<ColabSessionInfo>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HfTokenStatus {
    pub configured: bool,
    pub source: Option<String>,
    pub masked: Option<String>,
    pub username: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ToolsStatus {
    pub colab: ColabStatus,
    pub hf: HfTokenStatus,
    pub drive: DriveStatus,
    pub yt_dlp_installed: bool,
    pub yt_dlp_version: Option<String>,
    pub yt_dlp_binary: Option<String>,
    #[serde(default)]
    pub ffmpeg_installed: bool,
    #[serde(default)]
    pub ffprobe_installed: bool,
    #[serde(default)]
    pub ffmpeg_version: Option<String>,
    #[serde(default)]
    pub ffmpeg_binary: Option<String>,
    pub uv_available: bool,
    pub python_available: bool,
}

#[derive(Clone, Debug)]
pub enum ColabLoginStart {
    AlreadySignedIn(Box<ColabStatus>),
    NeedCode { url: String },
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Draft,
    Queued,
    Running,
    Paused,
    Interrupted,
    Review,
    Completed,
    Cancelling,
    Cancelled,
    Failed,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Cleanup {
    Idle,
    Active,
    Pending,
    Stopped,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Profile {
    Economy,
    Balanced,
    Expert,
    LocalOnly,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Privacy {
    Public,
    Internal,
    Confidential,
    Restricted,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Scenario {
    Normal,
    Disconnect,
    Cleanup,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    Prepare,
    Start,
    Pause,
    Resume,
    Cancel,
    Reconcile,
    Approve,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExportFormat {
    Srt,
    Vtt,
    Markdown,
    Json,
    Narration,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtitleCue {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtitleTrack {
    pub id: String,
    pub label: String,
    pub cue_count: usize,
    pub coverage: u64,
    pub sample: Vec<SubtitleCue>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Media {
    pub file_name: String,
    pub duration_ms: u64,
    pub bytes: u64,
    pub video: bool,
    pub audio_tracks: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub title: String,
    pub domain: String,
    pub audience: String,
    #[serde(default)]
    pub source_lang: SourceLanguage,
    #[serde(default)]
    pub target_lang: Language,
    pub profile: Profile,
    pub privacy: Privacy,
    pub max_minutes: u16,
    pub max_cu: f64,
    pub glossary: String,
    pub subtitle_id: Option<String>,
    pub simulated_consent: bool,
    pub scenario: Scenario,
    #[serde(default)]
    pub dub_voice: bool,
    #[serde(default)]
    pub rewrite_enabled: bool,
}

impl Settings {
    pub fn for_media(media: &Media) -> Self {
        Self {
            title: std::path::Path::new(&media.file_name)
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .chars()
                .take(120)
                .collect(),
            domain: "Giáo dục tổng quát".into(),
            audience: "Người mới bắt đầu".into(),
            source_lang: SourceLanguage::Auto,
            target_lang: Language::Vi,
            profile: Profile::Balanced,
            privacy: Privacy::Internal,
            max_minutes: 60,
            max_cu: 5.0,
            glossary: String::new(),
            subtitle_id: None,
            simulated_consent: false,
            scenario: Scenario::Normal,
            dub_voice: false,
            rewrite_enabled: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Segment {
    pub id: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub source: String,
    pub translation: String,
    pub rewrite: String,
    pub addition: Option<String>,
    pub edited_translation: Option<String>,
    pub reviewed: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub id: String,
    pub segment_id: String,
    pub title: String,
    pub detail: String,
    pub level: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: String,
    pub media: Media,
    pub settings: Settings,
    pub status: Status,
    pub cleanup: Cleanup,
    pub prepared: bool,
    pub completed_steps: usize,
    pub updated_at: u64,
    pub tracks: Vec<SubtitleTrack>,
    pub segments: Vec<Segment>,
    pub findings: Vec<Finding>,
    pub message: Option<String>,
    #[serde(default)]
    pub dubbed: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Health {
    pub ffmpeg: bool,
    pub ffprobe: bool,
    pub provider: String,
    pub mode: String,
    #[serde(default)]
    pub colab_cli: bool,
    #[serde(default)]
    pub live_provider: bool,
    #[serde(default)]
    pub yt_dlp: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchSettings {
    pub domain: String,
    pub audience: String,
    #[serde(default)]
    pub source_lang: SourceLanguage,
    #[serde(default)]
    pub target_lang: Language,
    pub profile: Profile,
    pub privacy: Privacy,
    pub max_minutes: u16,
    pub max_cu: f64,
    pub glossary: String,
    pub simulated_consent: bool,
    pub scenario: Scenario,
    #[serde(default)]
    pub dub_voice: bool,
    #[serde(default)]
    pub rewrite_enabled: bool,
}

pub const MAX_GLOSSARY_CHARS: usize = 12_000;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GlossaryEntry {
    pub source: String,
    pub target: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Glossary {
    pub id: String,
    pub name: String,
    pub domain: String,
    pub entries: Vec<GlossaryEntry>,
    pub updated_at: u64,
}

impl Glossary {
    pub fn render_text(&self) -> String {
        format_glossary_entries(&self.entries)
    }
}

pub fn format_glossary_entries(entries: &[GlossaryEntry]) -> String {
    entries
        .iter()
        .map(|entry| format!("{} → {}", entry.source, entry.target))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn normalize_glossary_entries(entries: Vec<GlossaryEntry>) -> Vec<GlossaryEntry> {
    let mut result: Vec<GlossaryEntry> = Vec::new();
    let mut positions = std::collections::HashMap::<String, usize>::new();
    for entry in entries {
        let source = entry.source.trim().to_string();
        let target = entry.target.trim().to_string();
        if source.is_empty() || target.is_empty() {
            continue;
        }
        let key = source.to_lowercase();
        let normalized = GlossaryEntry { source, target };
        if let Some(&pos) = positions.get(&key) {
            result[pos] = normalized;
        } else {
            positions.insert(key, result.len());
            result.push(normalized);
        }
    }
    result
}

pub fn parse_glossary_entries(raw: &str) -> Vec<GlossaryEntry> {
    let mut parsed = Vec::new();
    for line in raw.lines() {
        for sep in ["→", " => ", " = ", "=>", "="] {
            if let Some((source, target)) = line.split_once(sep) {
                parsed.push(GlossaryEntry {
                    source: source.trim().to_string(),
                    target: target.trim().to_string(),
                });
                break;
            }
        }
    }
    normalize_glossary_entries(parsed)
}

pub fn merge_glossary_text(existing: &str, added: &str) -> String {
    let mut combined = parse_glossary_entries(existing);
    combined.extend(parse_glossary_entries(added));
    format_glossary_entries(&normalize_glossary_entries(combined))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportPreview {
    pub filename: String,
    pub content: String,
    pub warnings: usize,
}
