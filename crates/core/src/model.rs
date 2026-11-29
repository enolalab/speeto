use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Draft,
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
    pub profile: Profile,
    pub privacy: Privacy,
    pub max_minutes: u16,
    pub max_cu: f64,
    pub glossary: String,
    pub subtitle_id: Option<String>,
    pub simulated_consent: bool,
    pub scenario: Scenario,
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
            profile: Profile::Balanced,
            privacy: Privacy::Internal,
            max_minutes: 60,
            max_cu: 5.0,
            glossary: String::new(),
            subtitle_id: None,
            simulated_consent: false,
            scenario: Scenario::Normal,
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
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Health {
    pub ffmpeg: bool,
    pub ffprobe: bool,
    pub provider: String,
    pub mode: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportPreview {
    pub filename: String,
    pub content: String,
    pub warnings: usize,
}
