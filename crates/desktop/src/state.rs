use crate::playback::Player;
use directories::BaseDirs;
use iced::widget::text_editor;
use iced::{event, keyboard, time, window, Event, Size, Subscription, Task};
use localizer_core::colab::SwitchableProvider;
use localizer_core::demo;
use localizer_core::media::Ffmpeg;
use localizer_core::model::*;
use localizer_core::youtube::{YoutubeItem, YoutubePlaylist};
use localizer_core::Localizer;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Reply<T> = Result<T, String>;

pub const DOMAINS: [&str; 6] = [
    "Giáo dục tổng quát",
    "Kỹ thuật phần mềm",
    "Toán học",
    "Vật lý thiên văn",
    "Hóa học",
    "Sinh học",
];
pub const AUDIENCES: [&str; 4] = [
    "Người mới bắt đầu",
    "Sinh viên",
    "Người đi làm",
    "Chuyên gia",
];
pub const STEPS: [&str; 6] = [
    "Chuẩn bị dữ liệu",
    "Nhận dạng giọng nói",
    "Dịch sang ngôn ngữ đầu ra",
    "Kiểm tra bản dịch",
    "Biên tập bài giảng",
    "Lưu kết quả",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Projects,
    Queue,
    Glossary,
    Settings,
    Detail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProjectFilter {
    #[default]
    All,
    NeedsReview,
    Active,
    Completed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    Source,
    Translation,
    Rewrite,
}

#[derive(Debug, Clone)]
pub enum DraftField {
    Title(String),
    Domain(String),
    Audience(String),
    SourceLanguage(SourceLanguage),
    TargetLanguage(Language),
    Profile(Profile),
    Privacy(Privacy),
    Subtitle(Option<String>),
    Scenario(Scenario),
    Minutes(String),
    Budget(String),
    Consent(bool),
    DubVoice(bool),
    Rewrite(bool),
}

#[derive(Debug, Clone, Copy)]
pub enum GlossarySavedKind {
    Created,
    Renamed,
    TermAdded,
    TermUpdated,
    TermDeleted,
    SavedFromJob,
}

#[derive(Debug)]
pub struct Draft {
    pub settings: Settings,
    pub glossary: text_editor::Content,
    pub minutes: String,
    pub budget: String,
    pub confirm: bool,
    pub advanced: bool,
}

impl Draft {
    fn new(settings: Settings) -> Self {
        Self {
            minutes: settings.max_minutes.to_string(),
            budget: settings.max_cu.to_string(),
            glossary: text_editor::Content::with_text(&settings.glossary),
            settings,
            confirm: false,
            advanced: false,
        }
    }

    pub fn validated(&self) -> Option<Settings> {
        let minutes = self.minutes.parse::<u16>().ok()?;
        let budget = self.budget.parse::<f64>().ok()?;
        let glossary = self.glossary.text().trim_end_matches('\n').to_string();
        if self.settings.title.trim().is_empty()
            || self.settings.title.chars().count() > 120
            || glossary.chars().count() > MAX_GLOSSARY_CHARS
            || !(1..=180).contains(&minutes)
            || !(0.0..=100.0).contains(&budget)
            || (self.settings.dub_voice
                && !matches!(self.settings.target_lang, Language::Vi | Language::En))
        {
            return None;
        }
        Some(Settings {
            max_minutes: minutes,
            max_cu: budget,
            glossary,
            ..self.settings.clone()
        })
    }

    fn set(&mut self, field: DraftField) {
        self.settings.simulated_consent = false;
        match field {
            DraftField::Title(value) => self.settings.title = value,
            DraftField::Domain(value) => self.settings.domain = value,
            DraftField::Audience(value) => self.settings.audience = value,
            DraftField::SourceLanguage(value) => self.settings.source_lang = value,
            DraftField::TargetLanguage(value) => self.settings.target_lang = value,
            DraftField::Profile(value) => self.settings.profile = value,
            DraftField::Privacy(value) => self.settings.privacy = value,
            DraftField::Subtitle(value) => self.settings.subtitle_id = value,
            DraftField::Scenario(value) => self.settings.scenario = value,
            DraftField::Minutes(value) => self.minutes = value,
            DraftField::Budget(value) => self.budget = value,
            DraftField::Consent(value) => self.settings.simulated_consent = value,
            DraftField::DubVoice(value) => self.settings.dub_voice = value,
            DraftField::Rewrite(value) => self.settings.rewrite_enabled = value,
        }
    }
}

#[derive(Debug)]
pub struct BatchDraft {
    pub selected_ids: Vec<String>,
    pub domain: String,
    pub audience: String,
    pub source_lang: SourceLanguage,
    pub target_lang: Language,
    pub profile: Profile,
    pub privacy: Privacy,
    pub minutes: String,
    pub budget: String,
    pub glossary: text_editor::Content,
    pub consent: bool,
    pub scenario: Scenario,
    pub dub_voice: bool,
    pub rewrite_enabled: bool,
    pub advanced: bool,
}

impl BatchDraft {
    pub fn new(selected_ids: Vec<String>, prefs: &Prefs) -> Self {
        Self {
            selected_ids,
            domain: "Giáo dục tổng quát".into(),
            audience: "Người mới bắt đầu".into(),
            source_lang: prefs.default_source_lang,
            target_lang: prefs.default_target_lang,
            profile: Profile::Balanced,
            privacy: Privacy::Internal,
            minutes: "60".into(),
            budget: "5".into(),
            glossary: text_editor::Content::new(),
            consent: false,
            scenario: Scenario::Normal,
            dub_voice: false,
            rewrite_enabled: false,
            advanced: false,
        }
    }

    pub fn validated(&self) -> Option<BatchSettings> {
        let minutes = self.minutes.parse::<u16>().ok()?;
        let budget = self.budget.parse::<f64>().ok()?;
        let glossary = self.glossary.text().trim_end_matches('\n').to_string();
        if self.selected_ids.is_empty()
            || !self.consent
            || matches!(self.profile, Profile::LocalOnly)
            || matches!(self.privacy, Privacy::Restricted)
            || glossary.chars().count() > MAX_GLOSSARY_CHARS
            || !(1..=180).contains(&minutes)
            || !(0.0..=100.0).contains(&budget)
            || (self.dub_voice && !matches!(self.target_lang, Language::Vi | Language::En))
        {
            return None;
        }
        Some(BatchSettings {
            domain: self.domain.clone(),
            audience: self.audience.clone(),
            source_lang: self.source_lang,
            target_lang: self.target_lang,
            profile: self.profile,
            privacy: self.privacy,
            max_minutes: minutes,
            max_cu: budget,
            glossary,
            simulated_consent: self.consent,
            scenario: self.scenario,
            dub_voice: self.dub_voice,
            rewrite_enabled: self.rewrite_enabled,
        })
    }

    fn set(&mut self, field: DraftField) {
        match field {
            DraftField::Domain(value) => self.domain = value,
            DraftField::Audience(value) => self.audience = value,
            DraftField::SourceLanguage(value) => {
                self.source_lang = value;
                self.consent = false;
            }
            DraftField::TargetLanguage(value) => {
                self.target_lang = value;
                self.consent = false;
            }
            DraftField::Profile(value) => self.profile = value,
            DraftField::Privacy(value) => {
                self.privacy = value;
                self.consent = false;
            }
            DraftField::Scenario(value) => self.scenario = value,
            DraftField::Minutes(value) => {
                self.minutes = value;
                self.consent = false;
            }
            DraftField::Budget(value) => {
                self.budget = value;
                self.consent = false;
            }
            DraftField::Consent(value) => self.consent = value,
            DraftField::DubVoice(value) => {
                self.dub_voice = value;
                self.consent = false;
            }
            DraftField::Rewrite(value) => {
                self.rewrite_enabled = value;
                self.consent = false;
            }
            DraftField::Title(_) | DraftField::Subtitle(_) => {}
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExportTab {
    #[default]
    Text,
    Video,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImportTab {
    #[default]
    Youtube,
    Local,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QuickStartTab {
    #[default]
    Setup,
    Shortcuts,
}

#[derive(Debug)]
pub enum Modal {
    Import {
        tab: ImportTab,
        youtube_url: String,
        probing: bool,
        playlist: Option<YoutubePlaylist>,
        selected_ids: Vec<String>,
    },
    Batch(BatchDraft),
    Cancel,
    Delete {
        id: String,
        title: String,
    },
    Editor {
        segment: String,
        translation: text_editor::Content,
        reviewed: bool,
    },
    Export {
        tab: ExportTab,
        format: ExportFormat,
        preview: Option<ExportPreview>,
    },
    BatchExport {
        selected_ids: Vec<String>,
    },
    GlossaryForm {
        id: Option<String>,
        name: String,
        domain: String,
    },
    DeleteGlossary {
        id: String,
        name: String,
    },
    ColabLogin {
        url: String,
        code: String,
    },
    DriveAuth {
        url: String,
        confirming: bool,
    },
    Onboarding,
}

#[derive(Debug, Clone, Copy)]
pub enum Change {
    Import,
    Attach,
    Prepare,
    Action,
    Edit,
}

#[derive(Debug, Clone)]
pub enum Message {
    Boot(Reply<(Vec<Job>, Vec<Glossary>, Health)>),
    UiLanguage(Language),
    DefaultSourceLanguage(SourceLanguage),
    DefaultTargetLanguage(Language),
    DefaultColabGpu(ColabGpuOrder),
    DefaultLlmModel(LlmModelPreset),
    Go(Page),
    Open(String),
    Retry(String),
    Search(String),
    ProjectFilter(ProjectFilter),
    ReviewSearch(String),
    Menu,
    Window(window::Id, Size),
    Drop(PathBuf),
    Tick,
    Jobs(Reply<Vec<Job>>),
    Import,
    PickMedia,
    ImportedMany(Reply<Vec<Job>>),
    YoutubeUrl(String),
    ProbeYoutube,
    YoutubeProbed(Reply<YoutubePlaylist>),
    ToggleYoutubeItem(String),
    ToggleAllYoutube,
    StartYoutubeImport,
    YoutubeItemImported(usize, usize, Box<Reply<Job>>),
    OpenBatch,
    ToggleBatchJob(String),
    ToggleAllBatchJobs,
    BatchField(DraftField),
    BatchGlossary(text_editor::Action),
    BatchAdvanced,
    StartBatch,
    BatchQueued(Reply<Vec<Job>>),
    DequeueJob(String),
    ClearQueue,
    QueueCleared(Reply<usize>),
    Attach,
    Field(DraftField),
    GlossaryEdit(text_editor::Action),
    Advanced,
    Prepare,
    Back,
    Start,
    Act(Action),
    Changed(Change, Box<Reply<Option<Job>>>),
    JobUpdated(String, Box<Reply<Job>>),
    Select(String),
    Finding(String),
    Layer(Layer),
    Resolved(bool),
    Play,
    PlayLoaded(String, u32, Reply<Arc<Mutex<Option<Player>>>>),
    Ended,
    PlaybackError(String),
    Seek(u32),
    Mute,
    Rate,
    Captions,
    Fullscreen,
    Edit,
    EditText(text_editor::Action),
    EditVerified(bool),
    SaveEdit,
    Mark,
    Export,
    ExportTab(ExportTab),
    ImportTab(ImportTab),
    QuickStartTab(QuickStartTab),
    Format(ExportFormat),
    Preview(ExportFormat, Reply<ExportPreview>),
    SaveExport,
    Saved(Reply<bool>),
    PadRatio(u32),
    FontSize(u32),
    MaxLine(u32),
    SaveSubtitleStyle,
    ExportVideo,
    ExportVideoFolderPicked(Reply<Option<PathBuf>>),
    OpenBatchExport,
    ToggleBatchExportJob(String),
    ToggleAllBatchExportJobs,
    StartBatchExport,
    BatchExportFolderPicked(Reply<Option<PathBuf>>),
    BatchExportItemDone(String, usize, usize, Reply<PathBuf>),
    CancelBatchExport,
    Help,
    Cancel,
    RequestDelete(String),
    ConfirmDelete(String),
    Deleted(String, Reply<()>),
    Close,
    Health,
    HealthLoaded(Health),
    SetLiveProvider(bool),
    ProviderChanged(Reply<Health>),
    SelectGlossary(String),
    NewGlossary,
    RenameGlossary(String),
    GlossaryFormName(String),
    GlossaryFormDomain(String),
    SubmitGlossaryForm,
    RequestDeleteGlossary(String),
    ConfirmDeleteGlossary(String),
    GlossaryDeleted(String, Reply<()>),
    GlossarySaved(GlossarySavedKind, Reply<Glossary>),
    TermSource(String),
    TermTarget(String),
    EditGlossaryTerm(usize),
    CancelEditGlossaryTerm,
    SaveGlossaryTerm,
    DeleteGlossaryTerm(usize),
    SaveJobGlossary(String),
    ApplyGlossaryToDraft(String),
    ClearDraftGlossary,
    ApplyGlossaryToBatch(String),
    ClearBatchGlossary,
    RefreshTools,
    ToolsLoaded(ToolsStatus),
    InstallColab,
    ColabInstalled(Reply<(String, ToolsStatus, Health)>),
    StartColabLogin,
    ColabLoginStarted(Reply<ColabLoginStart>),
    ColabLoginCode(String),
    OpenColabLoginUrl(String),
    SubmitColabLogin,
    ColabLoginFinished(Reply<ToolsStatus>),
    CancelColabLogin,
    LogoutColab,
    StopColabSession(String),
    ColabActionDone(String, Reply<ToolsStatus>),
    HfTokenInput(String),
    SaveHfToken,
    VerifyHfToken,
    ClearHfToken,
    HfTokenVerified(Reply<(String, ToolsStatus)>),
    InstallYtDlp,
    YtDlpInstalled(Reply<(String, ToolsStatus, Health)>),
    InstallFfmpeg,
    FfmpegInstalled(Reply<(String, ToolsStatus, Health)>),
    OpenOnboarding,
    DismissOnboarding(bool),
    OnboardingGoSettings,
    OnboardingOpenSample,
    DriveEnabled(bool),
    DriveFolderInput(String),
    SaveDriveFolder,
    InstallRclone,
    RcloneInstalled(Reply<(String, ToolsStatus)>),
    ConnectGoogleDrive,
    DisconnectGoogleDrive,
    DriveConnectionChanged(String, Reply<(Prefs, ToolsStatus)>),
    WarmDriveCache,
    DriveCacheWarmed(Reply<ToolsStatus>),
    ConfirmDriveAuth,
    CancelDriveAuth,
}

pub struct App {
    service: Option<Arc<Localizer>>,
    pub prefs: Prefs,
    pub health: Option<Health>,
    pub jobs: Vec<Job>,
    pub page: Page,
    pub selected: Option<String>,
    pub search: String,
    pub project_filter: ProjectFilter,
    pub review_search: String,
    pub draft: Option<Draft>,
    pub layer: Layer,
    pub segment: Option<String>,
    pub resolved: bool,
    pub modal: Option<Modal>,
    pub player: Option<Player>,
    pub position: u32,
    pub captions: bool,
    pub pad_pct: u32,
    pub font_size: u32,
    pub max_line: u32,
    pub fullscreen: bool,
    pub size: Size,
    id: Option<window::Id>,
    pub busy: bool,
    pub pending_job: Option<String>,
    pub pulse: u64,
    step_started_at: Option<Instant>,
    pub loading: bool,
    pub loading_player: bool,
    polling: bool,
    pub nav_open: bool,
    pub notice: Option<(String, bool)>,
    yt_queue: VecDeque<(YoutubeItem, usize, usize)>,
    pub yt_active: Option<(String, usize, usize)>,
    yt_imported: usize,
    export_queue: VecDeque<(String, String, usize, usize)>,
    pub export_active: Option<(String, usize, usize)>,
    export_dir: Option<PathBuf>,
    export_done: usize,
    export_errors: Vec<String>,
    export_progress: Arc<AtomicU32>,
    export_started_at: Option<Instant>,
    export_last_path: Option<PathBuf>,
    pub glossaries: Vec<Glossary>,
    pub selected_glossary: Option<String>,
    pub term_source: String,
    pub term_target: String,
    pub editing_term: Option<usize>,
    pub tools: Option<ToolsStatus>,
    pub tools_busy: Option<String>,
    pub hf_token_input: String,
    pub drive_folder_input: String,
    pub quick_start_tab: QuickStartTab,
}

fn result<T>(value: localizer_core::Result<T>) -> Reply<T> {
    value.map_err(|error| error.to_string())
}

fn background<T: Send + 'static>(
    work: impl FnOnce() -> Reply<T> + Send + 'static,
    done: impl Fn(Reply<T>) -> Message + Send + 'static,
) -> Task<Message> {
    Task::perform(
        async move {
            tokio::task::spawn_blocking(work)
                .await
                .map_err(|_| "Tác vụ cục bộ đã dừng bất ngờ.".to_string())?
        },
        done,
    )
}

fn changed(
    kind: Change,
    work: impl FnOnce() -> Reply<Option<Job>> + Send + 'static,
) -> Task<Message> {
    background(work, move |reply| Message::Changed(kind, Box::new(reply)))
}

fn needs_setup(health: &Health) -> bool {
    !health.ffmpeg
        || !health.ffprobe
        || !health.yt_dlp
        || (!cfg!(target_os = "windows") && !health.colab_cli)
}

pub fn translation(segment: &Segment) -> &str {
    segment
        .edited_translation
        .as_deref()
        .unwrap_or(&segment.translation)
}

fn hotkey(key: keyboard::Key, modifiers: keyboard::Modifiers) -> Option<Message> {
    use keyboard::key::Named;
    match key.as_ref() {
        keyboard::Key::Character("o" | "O") if modifiers.control() || modifiers.logo() => {
            Some(Message::Import)
        }
        keyboard::Key::Named(Named::Escape) => Some(Message::Close),
        keyboard::Key::Named(Named::F11) => Some(Message::Fullscreen),
        keyboard::Key::Character("1") if modifiers.alt() => Some(Message::Layer(Layer::Source)),
        keyboard::Key::Character("2") if modifiers.alt() => {
            Some(Message::Layer(Layer::Translation))
        }
        keyboard::Key::Character("3") if modifiers.alt() => Some(Message::Layer(Layer::Rewrite)),
        _ => None,
    }
}

fn window_event(event: Event, _: event::Status, id: window::Id) -> Option<Message> {
    match event {
        Event::Window(window::Event::Opened { size, .. } | window::Event::Resized(size)) => {
            Some(Message::Window(id, size))
        }
        Event::Window(window::Event::FileDropped(path)) => Some(Message::Drop(path)),
        _ => None,
    }
}

impl App {
    pub fn tr<'a>(&self, message: &'a str) -> &'a str {
        crate::i18n::text(self.prefs.ui_lang, message)
    }

    pub fn tr_args(&self, message: &str, values: &[&dyn std::fmt::Display]) -> String {
        crate::i18n::interpolate(self.tr(message), values)
    }

    pub fn boot() -> (Self, Task<Message>) {
        localizer_core::tools::enable_interactive_drive_auth();
        let service = BaseDirs::new()
            .ok_or("Không tìm thấy thư mục dữ liệu cục bộ.")
            .and_then(|dirs| {
                Localizer::open(
                    dirs.data_local_dir().join("app.speeto.localizer"),
                    Box::<Ffmpeg>::default(),
                    Box::new(SwitchableProvider::detect_without_token()),
                )
                .map(Arc::new)
                .map_err(|error| match error {
                    localizer_core::Error::Unavailable(message) => message,
                    _ => "Không thể mở thư mục hoặc SQLite của Speeto.",
                })
            });
        let (service, notice) = match service {
            Ok(service) => (Some(service), None),
            Err(error) => (None, Some((error.into(), true))),
        };
        let prefs = service
            .as_ref()
            .map_or_else(Prefs::default, |service| service.prefs());
        let task = service
            .clone()
            .map(|service| {
                background(
                    move || {
                        result(service.seed_demo())?;
                        Ok((
                            result(service.list())?,
                            result(service.list_glossaries())?,
                            service.health(),
                        ))
                    },
                    Message::Boot,
                )
            })
            .unwrap_or_else(Task::none);
        let drive_folder_input = prefs.drive_folder.clone();
        let pad_pct = prefs.pad_pct.min(30);
        let font_size = prefs.font_size.clamp(12, 36);
        let max_line = prefs.max_line.clamp(16, 60);
        (
            Self {
                loading: service.is_some(),
                service,
                prefs,
                notice,
                health: None,
                jobs: Vec::new(),
                page: Page::Projects,
                selected: None,
                search: String::new(),
                review_search: String::new(),
                draft: None,
                layer: Layer::Translation,
                segment: None,
                resolved: false,
                modal: None,
                player: None,
                position: 0,
                captions: false,
                pad_pct,
                font_size,
                max_line,
                fullscreen: false,
                size: Size::new(1440.0, 960.0),
                id: None,
                busy: false,
                pending_job: None,
                pulse: 0,
                step_started_at: None,
                loading_player: false,
                polling: false,
                nav_open: false,
                yt_queue: VecDeque::new(),
                yt_active: None,
                yt_imported: 0,
                export_queue: VecDeque::new(),
                export_active: None,
                export_dir: None,
                export_done: 0,
                export_errors: Vec::new(),
                export_progress: Arc::new(AtomicU32::new(0)),
                export_started_at: None,
                export_last_path: None,
                glossaries: Vec::new(),
                selected_glossary: None,
                term_source: String::new(),
                term_target: String::new(),
                editing_term: None,
                tools: None,
                tools_busy: None,
                hf_token_input: String::new(),
                drive_folder_input,
                project_filter: ProjectFilter::default(),
                quick_start_tab: QuickStartTab::default(),
            },
            task,
        )
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let playing = self.player.as_ref().is_some_and(|player| !player.paused());
        let background_active = self
            .jobs
            .iter()
            .any(|job| matches!(job.status, Status::Running | Status::Queued))
            || self.pending_job.is_some()
            || self.yt_active.is_some()
            || self.export_active.is_some()
            || self.tools_busy.is_some()
            || matches!(self.modal, Some(Modal::DriveAuth { .. }));
        let ticker = if playing {
            time::every(Duration::from_millis(200)).map(|_| Message::Tick)
        } else if self.export_active.is_some() {
            time::every(Duration::from_millis(250)).map(|_| Message::Tick)
        } else if background_active {
            time::every(Duration::from_millis(350)).map(|_| Message::Tick)
        } else {
            Subscription::none()
        };
        Subscription::batch([
            event::listen_with(window_event),
            keyboard::on_key_press(hotkey),
            ticker,
        ])
    }

    pub fn live_provider(&self) -> bool {
        self.health
            .as_ref()
            .is_some_and(|health| health.live_provider)
    }

    pub fn running_job(&self) -> Option<&Job> {
        self.jobs.iter().find(|job| job.status == Status::Running)
    }

    pub fn is_job_pending(&self, id: &str) -> bool {
        self.pending_job.as_deref() == Some(id)
    }

    pub fn can_delete(&self, job: &Job) -> bool {
        !self.is_job_pending(&job.id)
            && job.status != Status::Running
            && !matches!(job.cleanup, Cleanup::Active | Cleanup::Pending)
    }

    pub fn can_retry(&self, job: &Job) -> bool {
        job.status == Status::Failed
            && job.prepared
            && job.cleanup != Cleanup::Pending
            && !self.is_job_pending(&job.id)
    }

    pub fn queued_count(&self) -> usize {
        self.jobs
            .iter()
            .filter(|job| job.status == Status::Queued)
            .count()
    }

    pub fn batch_eligible_jobs(&self) -> Vec<&Job> {
        self.jobs
            .iter()
            .filter(|job| {
                !self.is_job_pending(&job.id)
                    && !matches!(
                        job.status,
                        Status::Running | Status::Review | Status::Completed | Status::Cancelling
                    )
                    && !matches!(job.cleanup, Cleanup::Active | Cleanup::Pending)
            })
            .collect()
    }

    pub fn batch_export_eligible_jobs(&self) -> Vec<&Job> {
        self.jobs
            .iter()
            .filter(|job| {
                matches!(job.status, Status::Review | Status::Completed)
                    && job.media.video
                    && !job.segments.is_empty()
            })
            .collect()
    }

    pub fn export_queue_len(&self) -> usize {
        self.export_queue.len()
    }

    pub fn export_item_fraction(&self) -> f32 {
        (self.export_progress.load(Ordering::Relaxed).min(1000) as f32) / 1000.0
    }

    pub fn export_elapsed_secs(&self) -> u64 {
        self.export_started_at
            .map_or(0, |started| started.elapsed().as_secs())
    }

    pub fn export_overall_percent(&self) -> u32 {
        let Some((_, current, total)) = &self.export_active else {
            return 0;
        };
        let total = (*total).max(1) as f32;
        let done = current.saturating_sub(1) as f32;
        (((done + self.export_item_fraction()) / total) * 100.0)
            .round()
            .clamp(0.0, 100.0) as u32
    }

    fn persist_subtitle_style(&mut self) {
        if self.prefs.pad_pct == self.pad_pct
            && self.prefs.font_size == self.font_size
            && self.prefs.max_line == self.max_line
        {
            if let Some(service) = &self.service {
                let current = service.prefs();
                if current.pad_pct == self.pad_pct
                    && current.font_size == self.font_size
                    && current.max_line == self.max_line
                {
                    return;
                }
            } else {
                return;
            }
        }
        self.save_prefs(Prefs {
            pad_pct: self.pad_pct,
            font_size: self.font_size,
            max_line: self.max_line,
            ..self.prefs.clone()
        });
    }

    fn start_next_batch_export(&mut self) -> Task<Message> {
        let Some((id, title, idx, total)) = self.export_queue.pop_front() else {
            self.export_active = None;
            self.export_dir = None;
            self.export_started_at = None;
            self.export_progress.store(0, Ordering::Relaxed);
            let done = self.export_done;
            let errors = std::mem::take(&mut self.export_errors);
            let last_path = self.export_last_path.take();
            self.export_done = 0;
            if errors.is_empty() {
                if done == 1 {
                    if let Some(path) = last_path {
                        let name = path
                            .file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        self.success(&self.tr_args("Đã xuất video ghép phụ đề: {0}", &[&name]));
                    } else {
                        self.success(
                            &self.tr_args(
                                "Đã xuất xong {0} video MP4 vào thư mục đã chọn.",
                                &[&done],
                            ),
                        );
                    }
                } else if done > 0 {
                    self.success(
                        &self.tr_args("Đã xuất xong {0} video MP4 vào thư mục đã chọn.", &[&done]),
                    );
                }
            } else {
                let total_attempted = done + errors.len();
                let first_err = errors[0].clone();
                self.error(self.tr_args(
                    "Đã xuất {0}/{1} video MP4 ({2} lỗi): {3}",
                    &[&done, &total_attempted, &errors.len(), &first_err],
                ));
            }
            return Task::none();
        };
        let (Some(service), Some(folder)) = (self.service.clone(), self.export_dir.clone()) else {
            self.export_active = None;
            self.export_dir = None;
            self.export_started_at = None;
            self.export_last_path = None;
            self.export_progress.store(0, Ordering::Relaxed);
            self.export_queue.clear();
            return Task::none();
        };
        self.export_progress.store(0, Ordering::Relaxed);
        if self.export_started_at.is_none() {
            self.export_started_at = Some(Instant::now());
        }
        self.export_active = Some((title.clone(), idx, total));
        let (pad_pct, font_size, max_line) = (self.pad_pct, self.font_size, self.max_line as usize);
        let progress = Arc::clone(&self.export_progress);
        background(
            move || {
                result(service.export_video_with_progress(
                    &id,
                    &folder,
                    f64::from(pad_pct) / 100.0,
                    font_size,
                    max_line,
                    Some(progress),
                ))
            },
            move |reply| Message::BatchExportItemDone(title.clone(), idx, total, reply),
        )
    }

    fn import_modal() -> Modal {
        Modal::Import {
            tab: ImportTab::Youtube,
            youtube_url: String::new(),
            probing: false,
            playlist: None,
            selected_ids: Vec::new(),
        }
    }

    fn start_next_youtube_download(&mut self) -> Task<Message> {
        let Some((item, idx, total)) = self.yt_queue.pop_front() else {
            self.yt_active = None;
            let count = self.yt_imported;
            self.yt_imported = 0;
            if count > 0 {
                self.success(&self.tr_args("Đã tải và nhập xong {0} video từ YouTube. Bạn có thể bấm “Chạy hàng loạt” để xử lý nối tiếp.", &[&count]));
            }
            return Task::none();
        };
        let Some(service) = self.service.clone() else {
            self.yt_active = None;
            self.yt_queue.clear();
            return Task::none();
        };
        self.yt_active = Some((item.title.clone(), idx, total));
        background(
            move || result(service.import_youtube_item(&item, total)),
            move |reply| Message::YoutubeItemImported(idx, total, Box::new(reply)),
        )
    }

    pub fn step_elapsed_secs(&self) -> u64 {
        self.step_started_at
            .map_or(0, |started| started.elapsed().as_secs())
    }

    pub fn progress_value(&self, job: &Job) -> f32 {
        let total = STEPS.len() as f32;
        let completed = job.completed_steps.min(STEPS.len()) as f32;
        if job.status != Status::Running || job.completed_steps >= STEPS.len() {
            return completed;
        }
        let secs = self.step_elapsed_secs() as f32;
        let wave = ((self.pulse as f32 * 0.35).sin() + 1.0) * 0.03;
        if self.is_job_pending(&job.id) {
            let creep = 0.08 + 0.38 * (1.0 - (-secs / 25.0).exp());
            (completed + creep + wave).min(total)
        } else {
            let sub = 0.06 + 0.80 * (1.0 - (-secs / 35.0).exp());
            (completed + sub + wave).min(total - 0.05)
        }
    }

    pub fn job(&self) -> Option<&Job> {
        self.jobs
            .iter()
            .find(|job| Some(job.id.as_str()) == self.selected.as_deref())
    }

    pub fn selected_segment(&self) -> Option<&Segment> {
        self.job()?
            .segments
            .iter()
            .find(|segment| Some(segment.id.as_str()) == self.segment.as_deref())
    }

    fn pick(&mut self, id: String) {
        self.player = None;
        self.loading_player = false;
        self.captions = false;
        self.review_search.clear();
        self.page = Page::Detail;
        self.selected = Some(id);
        self.layer = Layer::Translation;
        self.resolved = false;
        self.nav_open = false;
        let job = self.job().cloned();
        self.draft = job
            .as_ref()
            .filter(|job| job.status == Status::Draft)
            .map(|job| Draft::new(job.settings.clone()));
        let segment = job.as_ref().and_then(|job| {
            job.findings
                .iter()
                .find_map(|finding| {
                    job.segments
                        .iter()
                        .find(|seg| seg.id == finding.segment_id && !seg.reviewed)
                })
                .or_else(|| job.segments.first())
        });
        self.segment = segment.map(|seg| seg.id.clone());
        self.position = segment.map(|seg| seg.start_ms as u32).unwrap_or_default();
    }

    pub fn selected_glossary(&self) -> Option<&Glossary> {
        self.glossaries
            .iter()
            .find(|glossary| Some(glossary.id.as_str()) == self.selected_glossary.as_deref())
    }

    fn put_glossary(&mut self, glossary: Glossary) {
        self.glossaries.retain(|old| old.id != glossary.id);
        self.glossaries.insert(0, glossary);
    }

    fn put(&mut self, job: Job) {
        self.jobs.retain(|old| old.id != job.id);
        self.jobs.push(job);
        self.jobs
            .sort_by_key(|job| std::cmp::Reverse(job.updated_at));
    }

    fn success(&mut self, text: &str) {
        self.notice = Some((text.into(), false));
    }
    fn error(&mut self, text: String) {
        self.notice = Some((text, true));
    }

    fn save_prefs(&mut self, prefs: Prefs) {
        if let Some(service) = &self.service {
            if let Err(error) = service.save_prefs(prefs.clone()) {
                self.error(error.to_string());
                return;
            }
        }
        self.prefs = prefs;
        self.notice = None;
    }

    fn action(&mut self, action: Action) -> Task<Message> {
        if self.busy {
            return Task::none();
        }
        if action == Action::Cancel && matches!(self.modal, Some(Modal::Cancel)) {
            self.modal = None;
        }
        let Some((service, id)) = self.service.clone().zip(self.selected.clone()) else {
            return Task::none();
        };
        if matches!(
            action,
            Action::Resume | Action::Pause | Action::Cancel | Action::Reconcile
        ) {
            if self.is_job_pending(&id) {
                return Task::none();
            }
            if action == Action::Resume
                && self.running_job().is_some_and(|running| running.id != id)
            {
                self.error(
                    "Một tác vụ khác đang chạy nền. Hãy chờ hoàn tất hoặc tạm dừng tác vụ đó trước."
                        .into(),
                );
                return Task::none();
            }
            let live = self.live_provider();
            if let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) {
                match action {
                    Action::Resume => {
                        job.status = Status::Running;
                        job.cleanup = Cleanup::Active;
                        job.message = Some(
                            if live {
                                "Đang kết nối lại Google Colab GPU…"
                            } else {
                                "Đang tiếp tục phiên xử lý…"
                            }
                            .into(),
                        );
                        self.step_started_at = Some(Instant::now());
                    }
                    Action::Pause => {
                        job.message = Some("Đang tạm dừng phiên xử lý…".into());
                    }
                    Action::Cancel => {
                        job.message = Some("Đang dừng phiên xử lý…".into());
                    }
                    Action::Reconcile => {
                        job.message = Some("Đang xác minh phiên đã dừng…".into());
                    }
                    _ => {}
                }
            }
            self.pending_job = Some(id.clone());
            self.notice = None;
            let target = id.clone();
            return background(
                move || result(service.action(&id, action)),
                move |reply| Message::JobUpdated(target.clone(), Box::new(reply)),
            );
        }
        self.busy = true;
        changed(Change::Action, move || {
            result(service.action(&id, action)).map(Some)
        })
    }

    fn edit_selected(&mut self, id: String, text: String, reviewed: bool) -> Task<Message> {
        let Some((service, job)) = self.service.clone().zip(self.selected.clone()) else {
            return Task::none();
        };
        self.busy = true;
        changed(Change::Edit, move || {
            result(service.edit(&job, &id, text, reviewed)).map(Some)
        })
    }

    fn preview(&self, format: ExportFormat) -> Task<Message> {
        let Some((service, id)) = self.service.clone().zip(self.selected.clone()) else {
            return Task::none();
        };
        let max_line = self.max_line as usize;
        background(
            move || result(service.export_with_max(&id, format, max_line)),
            move |reply| Message::Preview(format, reply),
        )
    }

    fn seek(&mut self, ms: u32) {
        if self.player.as_ref().is_some_and(Player::ended) {
            self.player = None;
        }
        self.position = ms;
        if let Some(player) = self.player.as_mut() {
            if let Err(error) = player.seek(ms) {
                self.error(error);
            }
        }
    }

    fn select_segment(&mut self, id: String) -> Option<usize> {
        let (index, segment) = self
            .job()?
            .segments
            .iter()
            .enumerate()
            .find(|(_, segment)| segment.id == id)?;
        let time = segment.start_ms as u32;
        self.segment = Some(id);
        self.seek(time);
        Some(index)
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::UiLanguage(ui_lang) => self.save_prefs(Prefs {
                ui_lang,
                ..self.prefs.clone()
            }),
            Message::DefaultSourceLanguage(default_source_lang) => {
                self.save_prefs(Prefs {
                    default_source_lang,
                    ..self.prefs.clone()
                });
            }
            Message::DefaultTargetLanguage(default_target_lang) => {
                self.save_prefs(Prefs {
                    default_target_lang,
                    ..self.prefs.clone()
                });
            }
            Message::DefaultColabGpu(colab_gpu) => {
                self.save_prefs(Prefs {
                    colab_gpu,
                    ..self.prefs.clone()
                });
            }
            Message::DefaultLlmModel(llm_model) => {
                self.save_prefs(Prefs {
                    llm_model,
                    ..self.prefs.clone()
                });
            }
            Message::Boot(reply) => {
                self.loading = false;
                match reply {
                    Ok((jobs, glossaries, health)) => {
                        self.jobs = jobs;
                        self.glossaries = glossaries;
                        self.selected_glossary = self.glossaries.first().map(|g| g.id.clone());
                        self.health = Some(health);
                        if let Some(job) = self.jobs.first() {
                            self.pick(job.id.clone());
                        }
                        let should_onboard = !self.prefs.onboarding_dismissed
                            && self.modal.is_none()
                            && self.health.as_ref().is_some_and(needs_setup);
                        if should_onboard {
                            self.modal = Some(Modal::Onboarding);
                            if let Some(service) = self.service.clone() {
                                return background(
                                    move || Ok(service.tools_status()),
                                    |reply| Message::ToolsLoaded(reply.unwrap_or_default()),
                                );
                            }
                        }
                    }
                    Err(error) => self.error(error),
                }
            }
            Message::Go(page) if !self.busy => {
                self.page = page;
                self.player = None;
                self.loading_player = false;
                self.search.clear();
                self.nav_open = false;
                self.notice = None;
                if page == Page::Settings && self.tools.is_none() && self.tools_busy.is_none() {
                    if let Some(service) = self.service.clone() {
                        return background(
                            move || Ok(service.tools_status()),
                            |reply| Message::ToolsLoaded(reply.unwrap_or_default()),
                        );
                    }
                }
            }
            Message::Go(_) => {}
            Message::Open(id) if !self.busy => {
                self.notice = None;
                self.pick(id);
            }
            Message::Open(_) => {}
            Message::Retry(id) if !self.busy => {
                if self
                    .jobs
                    .iter()
                    .any(|job| job.id == id && self.can_retry(job))
                {
                    self.notice = None;
                    self.pick(id);
                    return self.action(Action::Resume);
                }
            }
            Message::Retry(_) => {}
            Message::Search(text) => self.search = text,
            Message::ProjectFilter(filter) => self.project_filter = filter,
            Message::ReviewSearch(text) => self.review_search = text,
            Message::Menu => self.nav_open = !self.nav_open,
            Message::Window(id, size) => {
                self.id = Some(id);
                self.size = size;
            }
            Message::Import if !self.busy && self.modal.is_none() => {
                self.notice = None;
                self.modal = Some(Self::import_modal());
            }
            Message::Import => {}
            Message::Drop(path)
                if !self.busy && matches!(self.modal, None | Some(Modal::Import { .. })) =>
            {
                if let Some(service) = self.service.clone() {
                    if self.modal.is_none() {
                        self.modal = Some(Self::import_modal());
                    }
                    self.notice = None;
                    self.busy = true;
                    return changed(Change::Import, move || {
                        result(service.import(&path)).map(Some)
                    });
                }
            }
            Message::Drop(_) => {}
            Message::PickMedia if !self.busy => {
                if let Some(service) = self.service.clone() {
                    self.busy = true;
                    self.notice = None;
                    return background(
                        move || {
                            let picked = rfd::FileDialog::new()
                                .add_filter(
                                    "Video / Audio",
                                    &[
                                        "mp4", "mov", "mkv", "webm", "mp3", "wav", "flac", "m4a",
                                        "aac", "ogg", "opus",
                                    ],
                                )
                                .pick_files();
                            match picked {
                                Some(paths) if !paths.is_empty() => {
                                    result(service.import_many(&paths))
                                }
                                _ => Ok(Vec::new()),
                            }
                        },
                        Message::ImportedMany,
                    );
                }
            }
            Message::PickMedia => {}
            Message::ImportedMany(reply) => {
                self.busy = false;
                match reply {
                    Ok(jobs) if jobs.is_empty() => {}
                    Ok(jobs) => {
                        let count = jobs.len();
                        let first_id = jobs[0].id.clone();
                        for job in jobs {
                            self.put(job);
                        }
                        self.modal = None;
                        if count == 1 {
                            self.pick(first_id);
                        } else {
                            self.page = Page::Queue;
                            self.success(&self.tr_args(
                                "Đã nhập {0} video. Bấm “Chạy hàng loạt” để xử lý nối tiếp.",
                                &[&count],
                            ));
                        }
                    }
                    Err(error) => self.error(error),
                }
            }
            Message::YoutubeUrl(value) => {
                if let Some(Modal::Import { youtube_url, .. }) = &mut self.modal {
                    *youtube_url = value;
                }
            }
            Message::ProbeYoutube => {
                let Some(service) = self.service.clone() else {
                    return Task::none();
                };
                let Some(Modal::Import {
                    youtube_url,
                    probing,
                    ..
                }) = &mut self.modal
                else {
                    return Task::none();
                };
                if *probing {
                    return Task::none();
                }
                let url = youtube_url.trim().to_string();
                if url.is_empty() {
                    self.error("Hãy dán đường dẫn video hoặc danh sách phát YouTube.".into());
                    return Task::none();
                }
                *probing = true;
                self.notice = None;
                return background(
                    move || result(service.probe_youtube(&url)),
                    Message::YoutubeProbed,
                );
            }
            Message::YoutubeProbed(reply) => {
                if let Some(Modal::Import {
                    probing,
                    playlist,
                    selected_ids,
                    ..
                }) = &mut self.modal
                {
                    *probing = false;
                    match reply {
                        Ok(found) => {
                            *selected_ids = found.entries.iter().map(|e| e.id.clone()).collect();
                            *playlist = Some(found);
                            self.notice = None;
                        }
                        Err(error) => self.error(error),
                    }
                }
            }
            Message::ToggleYoutubeItem(id) => {
                if let Some(Modal::Import { selected_ids, .. }) = &mut self.modal {
                    if let Some(pos) = selected_ids.iter().position(|item| item == &id) {
                        selected_ids.remove(pos);
                    } else {
                        selected_ids.push(id);
                    }
                }
            }
            Message::ToggleAllYoutube => {
                if let Some(Modal::Import {
                    playlist: Some(playlist),
                    selected_ids,
                    ..
                }) = &mut self.modal
                {
                    if selected_ids.len() == playlist.entries.len() {
                        selected_ids.clear();
                    } else {
                        *selected_ids = playlist.entries.iter().map(|e| e.id.clone()).collect();
                    }
                }
            }
            Message::StartYoutubeImport => {
                let items: Vec<YoutubeItem> = match &self.modal {
                    Some(Modal::Import {
                        playlist: Some(playlist),
                        selected_ids,
                        ..
                    }) => playlist
                        .entries
                        .iter()
                        .filter(|entry| selected_ids.contains(&entry.id))
                        .cloned()
                        .collect(),
                    _ => Vec::new(),
                };
                if items.is_empty() {
                    self.error("Hãy chọn ít nhất 1 video từ danh sách YouTube.".into());
                    return Task::none();
                }
                let already_total = self.yt_queue.len() + usize::from(self.yt_active.is_some());
                let total = already_total + items.len();
                for (offset, item) in items.into_iter().enumerate() {
                    self.yt_queue
                        .push_back((item, already_total + offset + 1, total));
                }
                self.modal = None;
                self.notice = None;
                if self.yt_active.is_none() {
                    self.yt_imported = 0;
                    return self.start_next_youtube_download();
                }
            }
            Message::YoutubeItemImported(_idx, _total, reply) => {
                match *reply {
                    Ok(job) => {
                        self.put(job);
                        self.yt_imported += 1;
                    }
                    Err(error) => self.error(error),
                }
                return self.start_next_youtube_download();
            }
            Message::OpenBatch if !self.busy && self.modal.is_none() => {
                let ids: Vec<String> = self
                    .batch_eligible_jobs()
                    .into_iter()
                    .map(|job| job.id.clone())
                    .collect();
                if ids.is_empty() {
                    self.error(
                        "Chưa có video nào ở trạng thái nháp / tạm dừng / lỗi để chạy hàng loạt."
                            .into(),
                    );
                    return Task::none();
                }
                self.notice = None;
                self.modal = Some(Modal::Batch(BatchDraft::new(ids, &self.prefs)));
            }
            Message::OpenBatch => {}
            Message::ToggleBatchJob(id) => {
                if let Some(Modal::Batch(draft)) = &mut self.modal {
                    if let Some(pos) = draft.selected_ids.iter().position(|item| item == &id) {
                        draft.selected_ids.remove(pos);
                    } else {
                        draft.selected_ids.push(id);
                    }
                }
            }
            Message::ToggleAllBatchJobs => {
                let eligible: Vec<String> = self
                    .batch_eligible_jobs()
                    .into_iter()
                    .map(|job| job.id.clone())
                    .collect();
                if let Some(Modal::Batch(draft)) = &mut self.modal {
                    if draft.selected_ids.len() == eligible.len() {
                        draft.selected_ids.clear();
                    } else {
                        draft.selected_ids = eligible;
                    }
                }
            }
            Message::BatchField(field) => {
                if let Some(Modal::Batch(draft)) = &mut self.modal {
                    draft.set(field);
                }
            }
            Message::BatchGlossary(action) => {
                if let Some(Modal::Batch(draft)) = &mut self.modal {
                    draft.glossary.perform(action);
                }
            }
            Message::BatchAdvanced => {
                if let Some(Modal::Batch(draft)) = &mut self.modal {
                    draft.advanced = !draft.advanced;
                }
            }
            Message::StartBatch if !self.busy => {
                let Some(service) = self.service.clone() else {
                    return Task::none();
                };
                let (ids, settings) = match &self.modal {
                    Some(Modal::Batch(draft)) => match draft.validated() {
                        Some(settings) => (draft.selected_ids.clone(), settings),
                        None => {
                            self.error(
                                "Chọn ít nhất 1 video, kiểm tra giới hạn phút/CU và đánh dấu xác nhận."
                                    .into(),
                            );
                            return Task::none();
                        }
                    },
                    _ => return Task::none(),
                };
                self.persist_subtitle_style();
                self.busy = true;
                self.notice = None;
                return background(
                    move || result(service.enqueue_batch(&ids, settings)),
                    Message::BatchQueued,
                );
            }
            Message::StartBatch => {}
            Message::BatchQueued(reply) => {
                self.busy = false;
                match reply {
                    Ok(queued) => {
                        let count = queued.len();
                        for job in queued {
                            self.put(job);
                        }
                        self.modal = None;
                        self.page = Page::Queue;
                        self.success(&self.tr_args("Đã đưa {0} video vào hàng đợi batch — hệ thống đang tự chạy lần lượt trong nền.", &[&count]));
                        if !self.polling && self.pending_job.is_none() {
                            if let Some(service) = self.service.clone() {
                                self.polling = true;
                                return background(
                                    move || {
                                        result(service.advance())?;
                                        result(service.list())
                                    },
                                    Message::Jobs,
                                );
                            }
                        }
                    }
                    Err(error) => self.error(error),
                }
            }
            Message::DequeueJob(id) if !self.busy => {
                let Some(service) = self.service.clone() else {
                    return Task::none();
                };
                let target = id.clone();
                return background(
                    move || result(service.dequeue(&id)),
                    move |reply| Message::JobUpdated(target.clone(), Box::new(reply)),
                );
            }
            Message::DequeueJob(_) => {}
            Message::ClearQueue if !self.busy => {
                let Some(service) = self.service.clone() else {
                    return Task::none();
                };
                return background(move || result(service.clear_queue()), Message::QueueCleared);
            }
            Message::ClearQueue => {}
            Message::QueueCleared(reply) => {
                match reply {
                    Ok(count) => {
                        for job in &mut self.jobs {
                            if job.status == Status::Queued {
                                job.status = if job.completed_steps > 0 {
                                    Status::Paused
                                } else {
                                    Status::Draft
                                };
                                job.message = None;
                            }
                        }
                        if count > 0 {
                            self.success(&self.tr_args(
                                "Đã gỡ {0} video đang chờ khỏi hàng đợi batch.",
                                &[&count],
                            ));
                        }
                    }
                    Err(error) => self.error(error),
                }
            }
            Message::Attach => {
                let Some((service, id)) = self.service.clone().zip(self.selected.clone()) else {
                    return Task::none();
                };
                self.busy = true;
                return changed(Change::Attach, move || {
                    let picked = rfd::FileDialog::new()
                        .add_filter("SRT / VTT", &["srt", "vtt"])
                        .pick_file();
                    picked
                        .map(|path| result(service.attach_subtitles(&id, &path)))
                        .transpose()
                });
            }
            Message::Field(field) => {
                if let Some(draft) = &mut self.draft {
                    draft.set(field);
                }
            }
            Message::GlossaryEdit(action) => {
                if let Some(draft) = &mut self.draft {
                    if action.is_edit() {
                        draft.settings.simulated_consent = false;
                    }
                    draft.glossary.perform(action);
                }
            }
            Message::Advanced => {
                if let Some(draft) = &mut self.draft {
                    draft.advanced = !draft.advanced;
                }
            }
            Message::Back => {
                if let Some(draft) = &mut self.draft {
                    draft.confirm = false;
                }
            }
            Message::Prepare => {
                let Some((service, id)) = self.service.clone().zip(self.selected.clone()) else {
                    return Task::none();
                };
                let Some(settings) = self.draft.as_ref().and_then(Draft::validated) else {
                    self.error("Kiểm tra tên, giới hạn thời gian và ngân sách.".into());
                    return Task::none();
                };
                self.busy = true;
                self.notice = None;
                return changed(Change::Prepare, move || {
                    result(service.settings(&id, settings))?;
                    result(service.action(&id, Action::Prepare)).map(Some)
                });
            }
            Message::Start => {
                let Some((service, id)) = self.service.clone().zip(self.selected.clone()) else {
                    return Task::none();
                };
                if self.is_job_pending(&id) {
                    return Task::none();
                }
                if self.running_job().is_some_and(|running| running.id != id) {
                    self.error(
                        "Một tác vụ khác đang chạy nền. Hãy chờ hoàn tất hoặc tạm dừng tác vụ đó trước."
                            .into(),
                    );
                    return Task::none();
                }
                let Some(settings) = self.draft.as_ref().and_then(Draft::validated) else {
                    self.error("Kiểm tra tên, giới hạn thời gian và ngân sách.".into());
                    return Task::none();
                };
                // Immediately transition to Running & leave self.busy = false so the user can keep navigating freely.
                let live = self.live_provider();
                if let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) {
                    job.settings = settings.clone();
                    job.status = Status::Running;
                    job.cleanup = Cleanup::Active;
                    job.message = Some(
                        if live {
                            "Đang khởi tạo máy ảo Google Colab GPU… Bạn có thể thao tác tự do trong lúc chờ."
                        } else {
                            "Đang khởi tạo phiên mô phỏng…"
                        }
                        .into(),
                    );
                }
                self.draft = None;
                self.pending_job = Some(id.clone());
                self.step_started_at = Some(Instant::now());
                self.pulse = 0;
                self.notice = None;
                let target = id.clone();
                return background(
                    move || {
                        result(service.settings(&id, settings))?;
                        result(service.action(&id, Action::Start))
                    },
                    move |reply| Message::JobUpdated(target.clone(), Box::new(reply)),
                );
            }
            Message::Act(action) => return self.action(action),
            Message::Changed(kind, reply) => {
                self.busy = false;
                match *reply {
                    Ok(Some(job)) => {
                        let same_job = self.selected.as_deref() == Some(job.id.as_str());
                        if same_job && matches!(kind, Change::Attach) {
                            if let Some(draft) = &mut self.draft {
                                if draft.settings.subtitle_id.as_deref() == Some("external") {
                                    draft.settings.subtitle_id = None;
                                }
                            }
                        }
                        let id = job.id.clone();
                        self.put(job);
                        match kind {
                            Change::Import => {
                                self.modal = None;
                                self.pick(id);
                            }
                            Change::Attach => {
                                self.success("Đã kiểm tra mốc thời gian và thêm phụ đề.")
                            }
                            Change::Prepare => {
                                if let Some(draft) = &mut self.draft {
                                    draft.confirm = true;
                                }
                            }
                            Change::Edit => {
                                self.modal = None;
                                self.success("Đã lưu thay đổi.");
                            }
                            Change::Action => {}
                        }
                    }
                    Ok(None) => {}
                    Err(error) => self.error(error),
                }
            }
            Message::JobUpdated(id, reply) => {
                if self.pending_job.as_deref() == Some(id.as_str()) {
                    self.pending_job = None;
                }
                match *reply {
                    Ok(job) => {
                        let status = job.status;
                        let same_job = self.selected.as_deref() == Some(job.id.as_str());
                        let draft_settings =
                            (same_job && status == Status::Draft).then(|| job.settings.clone());
                        self.put(job);
                        if status == Status::Running {
                            self.step_started_at = Some(Instant::now());
                        } else if self.running_job().is_none() {
                            self.step_started_at = None;
                        }
                        if let Some(settings) = draft_settings {
                            self.draft = Some(Draft::new(settings));
                        }
                    }
                    Err(error) => {
                        self.error(error);
                        if let Some(service) = self.service.clone() {
                            return background(move || result(service.list()), Message::Jobs);
                        }
                    }
                }
            }
            Message::Tick => {
                if let Some(service) = self.service.as_ref() {
                    match service.pending_drive_auth() {
                        Some(prompt) if !matches!(self.modal, Some(Modal::DriveAuth { .. })) => {
                            self.modal = Some(Modal::DriveAuth {
                                url: prompt.url,
                                confirming: false,
                            });
                        }
                        None if matches!(self.modal, Some(Modal::DriveAuth { .. })) => {
                            self.modal = None;
                        }
                        _ => {}
                    }
                }
                if let Some(player) = self.player.as_ref() {
                    if let Some(event) = player.audio_event() {
                        return self.update(
                            event
                                .map(|()| Message::Ended)
                                .unwrap_or_else(Message::PlaybackError),
                        );
                    }
                    if !player.paused() {
                        self.position = player.position().unwrap_or(self.position);
                    }
                }
                if self.pending_job.is_some()
                    || self.yt_active.is_some()
                    || self.export_active.is_some()
                    || self.jobs.iter().any(|job| job.status == Status::Running)
                {
                    self.pulse = self.pulse.wrapping_add(1);
                    if self.step_started_at.is_none()
                        && (self.pending_job.is_some()
                            || self.jobs.iter().any(|job| job.status == Status::Running))
                    {
                        self.step_started_at = Some(Instant::now());
                    }
                }
                if !self.polling
                    && self.pending_job.is_none()
                    && self
                        .jobs
                        .iter()
                        .any(|job| matches!(job.status, Status::Running | Status::Queued))
                {
                    if let Some(service) = self.service.clone() {
                        self.polling = true;
                        return background(
                            move || {
                                result(service.advance())?;
                                result(service.list())
                            },
                            Message::Jobs,
                        );
                    }
                }
            }
            Message::Jobs(reply) => {
                self.polling = false;
                match reply {
                    Ok(jobs) => {
                        let was_selected_running =
                            self.job().is_some_and(|job| job.status == Status::Running);
                        let mut finished_in_background: Option<String> = None;
                        let mut step_advanced = false;
                        for job in jobs {
                            if self.pending_job.as_deref() == Some(job.id.as_str()) {
                                continue;
                            }
                            let previous = self
                                .jobs
                                .iter()
                                .find(|current| current.id == job.id)
                                .map(|current| {
                                    (current.status, current.completed_steps, current.updated_at)
                                });
                            if let Some((prev_status, prev_steps, prev_updated)) = previous {
                                if job.updated_at < prev_updated {
                                    continue;
                                }
                                if prev_status == Status::Running
                                    && job.status == Status::Running
                                    && job.completed_steps > prev_steps
                                {
                                    step_advanced = true;
                                }
                                if prev_status == Status::Running
                                    && job.status == Status::Review
                                    && (self.page != Page::Detail
                                        || self.selected.as_deref() != Some(job.id.as_str()))
                                {
                                    finished_in_background = Some(job.settings.title.clone());
                                }
                            }
                            let revert_draft = self.selected.as_deref() == Some(job.id.as_str())
                                && job.status == Status::Draft
                                && self.draft.is_none();
                            let draft_settings = revert_draft.then(|| job.settings.clone());
                            self.put(job);
                            if let Some(settings) = draft_settings {
                                self.draft = Some(Draft::new(settings));
                            }
                        }
                        if step_advanced {
                            self.step_started_at = Some(Instant::now());
                        } else if self.running_job().is_none() && self.pending_job.is_none() {
                            self.step_started_at = None;
                        }
                        if let Some(title) = finished_in_background {
                            self.success(
                                &self.tr_args(
                                    "Đã hoàn tất xử lý “{0}” — sẵn sàng rà soát.",
                                    &[&title],
                                ),
                            );
                        }
                        if was_selected_running && self.page == Page::Detail {
                            if let Some(job) = self.job().filter(|job| job.status == Status::Review)
                            {
                                self.pick(job.id.clone());
                            }
                        }
                    }
                    Err(error) => self.error(error),
                }
            }
            Message::Select(id) => {
                self.select_segment(id);
            }
            Message::Finding(id) => {
                self.layer = Layer::Translation;
                self.review_search.clear();
                if let Some(index) = self.select_segment(id) {
                    let count = self.job().map_or(0, |job| job.segments.len());
                    let offset =
                        index.saturating_sub(2) as f32 / count.saturating_sub(3).max(1) as f32;
                    return iced::widget::scrollable::snap_to(
                        iced::widget::scrollable::Id::new("transcript-segments"),
                        iced::widget::scrollable::RelativeOffset {
                            x: 0.0,
                            y: offset.min(1.0),
                        },
                    );
                }
            }
            Message::Layer(layer) => self.layer = layer,
            Message::Resolved(value) => self.resolved = value,
            Message::Play => {
                if self.player.as_ref().is_some_and(Player::ended) {
                    self.player = None;
                    self.position = 0;
                }
                if let Some(player) = self.player.as_mut() {
                    let paused = player.paused();
                    if let Err(error) = player.set_paused(!paused) {
                        self.error(error);
                    }
                } else if !self.loading_player {
                    let Some((service, job)) = self.service.clone().zip(self.job()) else {
                        return Task::none();
                    };
                    let id = job.id.clone();
                    let target = id.clone();
                    let video = job.media.video;
                    let position = self.position;
                    self.loading_player = true;
                    return background(
                        move || {
                            let path = result(service.source_path(&id))?;
                            let player = Player::open(&path, video, position)?;
                            Ok(Arc::new(Mutex::new(Some(player))))
                        },
                        move |reply| Message::PlayLoaded(target.clone(), position, reply),
                    );
                }
            }
            Message::PlayLoaded(id, opened_position, reply) => {
                if self.page == Page::Detail
                    && self.selected.as_deref() == Some(&id)
                    && self.loading_player
                {
                    self.loading_player = false;
                    match reply {
                        Ok(player) => {
                            self.player = player.lock().ok().and_then(|mut player| player.take());
                            if self.position != opened_position {
                                self.seek(self.position);
                            }
                        }
                        Err(error) => self.error(
                            self.tr_args("Không thể phát tệp nguồn. {0}", &[&self.tr(&error)]),
                        ),
                    }
                }
            }
            Message::Ended => {
                // Drop the GStreamer pipeline instead of calling iced_video_player's
                // restart_stream (which seeks with Format::Default and fails on MP4/WebM,
                // leaving a zeroed green frame). Next Play reopens cleanly at 00:00.
                self.player = None;
                self.loading_player = false;
                self.position = 0;
            }
            Message::PlaybackError(error) => {
                self.player = None;
                self.error(self.tr_args("Lỗi trình phát. {0}", &[&self.tr(&error)]));
            }
            Message::Seek(position) => self.seek(position),
            Message::Mute => {
                if let Some(player) = self.player.as_mut() {
                    player.toggle_mute();
                }
            }
            Message::Rate => {
                if let Some(player) = self.player.as_mut() {
                    if let Err(error) = player.next_rate(self.position) {
                        self.error(error);
                    }
                }
            }
            Message::Captions => self.captions = !self.captions,
            Message::Fullscreen => {
                if let Some(id) = self.id {
                    self.fullscreen = !self.fullscreen;
                    return window::change_mode(
                        id,
                        if self.fullscreen {
                            window::Mode::Fullscreen
                        } else {
                            window::Mode::Windowed
                        },
                    );
                }
            }
            Message::Edit => {
                if let Some(seg) = self.selected_segment() {
                    self.modal = Some(Modal::Editor {
                        segment: seg.id.clone(),
                        translation: text_editor::Content::with_text(translation(seg)),
                        reviewed: seg.reviewed,
                    });
                    self.notice = None;
                }
            }
            Message::EditText(value) => {
                if let Some(Modal::Editor { translation, .. }) = &mut self.modal {
                    translation.perform(value);
                }
            }
            Message::EditVerified(value) => {
                if let Some(Modal::Editor { reviewed, .. }) = &mut self.modal {
                    *reviewed = value;
                }
            }
            Message::SaveEdit => {
                if let Some(Modal::Editor {
                    segment,
                    translation,
                    reviewed,
                }) = self.modal.as_ref()
                {
                    return self.edit_selected(segment.clone(), translation.text(), *reviewed);
                }
            }
            Message::Mark => {
                if let Some(seg) = self.selected_segment() {
                    return self.edit_selected(
                        seg.id.clone(),
                        translation(seg).into(),
                        !seg.reviewed,
                    );
                }
            }
            Message::Export => {
                self.notice = None;
                self.modal = Some(Modal::Export {
                    tab: ExportTab::Text,
                    format: ExportFormat::Srt,
                    preview: None,
                });
                return self.preview(ExportFormat::Srt);
            }
            Message::ExportTab(next_tab) => {
                if let Some(Modal::Export { tab, .. }) = &mut self.modal {
                    *tab = next_tab;
                }
            }
            Message::ImportTab(next_tab) => {
                if let Some(Modal::Import { tab, .. }) = &mut self.modal {
                    *tab = next_tab;
                }
            }
            Message::QuickStartTab(next_tab) => {
                self.quick_start_tab = next_tab;
            }
            Message::Format(format) => {
                let current_tab = match &self.modal {
                    Some(Modal::Export { tab, .. }) => *tab,
                    _ => ExportTab::Text,
                };
                self.modal = Some(Modal::Export {
                    tab: current_tab,
                    format,
                    preview: None,
                });
                return self.preview(format);
            }
            Message::Preview(format, reply) => {
                if let Some(Modal::Export {
                    format: selected,
                    preview,
                    ..
                }) = &mut self.modal
                {
                    if std::mem::discriminant(selected) == std::mem::discriminant(&format) {
                        match reply {
                            Ok(value) => *preview = Some(value),
                            Err(error) => self.error(error),
                        }
                    }
                }
            }
            Message::SaveExport => {
                if let Some(Modal::Export { format, .. }) = self.modal {
                    let Some((service, id)) = self.service.clone().zip(self.selected.clone())
                    else {
                        return Task::none();
                    };
                    let max_line = self.max_line as usize;
                    self.busy = true;
                    return background(
                        move || {
                            let Some(folder) = rfd::FileDialog::new().pick_folder() else {
                                return Ok(false);
                            };
                            result(service.save_export_with_max(&id, format, &folder, max_line))?;
                            Ok(true)
                        },
                        Message::Saved,
                    );
                }
            }
            Message::Saved(reply) => {
                self.busy = false;
                match reply {
                    Ok(true) => {
                        self.modal = None;
                        self.success("Đã lưu tệp xuất vào thư mục đã chọn.");
                    }
                    Ok(false) => {}
                    Err(error) => self.error(error),
                }
            }
            Message::PadRatio(pad_pct) => {
                self.pad_pct = pad_pct.min(30);
                self.prefs.pad_pct = self.pad_pct;
            }
            Message::FontSize(font_size) => {
                self.font_size = font_size.clamp(12, 36);
                self.prefs.font_size = self.font_size;
            }
            Message::MaxLine(max_line) => {
                self.max_line = max_line.clamp(16, 60);
                self.prefs.max_line = self.max_line;
            }
            Message::SaveSubtitleStyle => {
                self.save_prefs(Prefs {
                    pad_pct: self.pad_pct,
                    font_size: self.font_size,
                    max_line: self.max_line,
                    ..self.prefs.clone()
                });
                if let Some(Modal::Export { format, .. }) = self.modal {
                    return self.preview(format);
                }
            }
            Message::OpenBatchExport
                if !self.busy
                    && matches!(self.modal, None | Some(Modal::Export { .. }))
                    && self.export_active.is_none() =>
            {
                let ids: Vec<String> = self
                    .batch_export_eligible_jobs()
                    .into_iter()
                    .map(|job| job.id.clone())
                    .collect();
                if ids.is_empty() {
                    self.error("Chưa có video nào hoàn tất để xuất MP4 hàng loạt.".into());
                    return Task::none();
                }
                self.notice = None;
                self.modal = Some(Modal::BatchExport { selected_ids: ids });
            }
            Message::OpenBatchExport => {}
            Message::ToggleBatchExportJob(id) => {
                if let Some(Modal::BatchExport { selected_ids }) = &mut self.modal {
                    if let Some(pos) = selected_ids.iter().position(|item| item == &id) {
                        selected_ids.remove(pos);
                    } else {
                        selected_ids.push(id);
                    }
                }
            }
            Message::ToggleAllBatchExportJobs => {
                let eligible: Vec<String> = self
                    .batch_export_eligible_jobs()
                    .into_iter()
                    .map(|job| job.id.clone())
                    .collect();
                if let Some(Modal::BatchExport { selected_ids }) = &mut self.modal {
                    if selected_ids.len() == eligible.len() && !eligible.is_empty() {
                        selected_ids.clear();
                    } else {
                        *selected_ids = eligible;
                    }
                }
            }
            Message::StartBatchExport if !self.busy && self.export_active.is_none() => {
                let has_selected = matches!(
                    &self.modal,
                    Some(Modal::BatchExport { selected_ids }) if !selected_ids.is_empty()
                );
                if !has_selected {
                    self.error("Vui lòng chọn ít nhất 1 video để xuất MP4.".into());
                    return Task::none();
                }
                self.persist_subtitle_style();
                self.busy = true;
                return background(
                    || Ok(rfd::FileDialog::new().pick_folder()),
                    Message::BatchExportFolderPicked,
                );
            }
            Message::StartBatchExport => {}
            Message::BatchExportFolderPicked(reply) => {
                self.busy = false;
                match reply {
                    Ok(Some(folder)) => {
                        let selected = match &self.modal {
                            Some(Modal::BatchExport { selected_ids }) => selected_ids.clone(),
                            _ => return Task::none(),
                        };
                        let targets: Vec<(String, String)> = self
                            .batch_export_eligible_jobs()
                            .into_iter()
                            .filter(|job| selected.contains(&job.id))
                            .map(|job| (job.id.clone(), job.settings.title.clone()))
                            .collect();
                        if targets.is_empty() {
                            self.error("Chưa có video nào hoàn tất để xuất MP4 hàng loạt.".into());
                            return Task::none();
                        }
                        self.modal = None;
                        let total = targets.len();
                        self.export_queue = targets
                            .into_iter()
                            .enumerate()
                            .map(|(idx, (id, title))| (id, title, idx + 1, total))
                            .collect();
                        self.export_dir = Some(folder);
                        self.export_done = 0;
                        self.export_errors.clear();
                        self.export_last_path = None;
                        self.export_started_at = None;
                        return self.start_next_batch_export();
                    }
                    Ok(None) => {}
                    Err(error) => self.error(error),
                }
            }
            Message::BatchExportItemDone(title, _idx, _total, reply) => {
                match reply {
                    Ok(path) => {
                        self.export_last_path = Some(path);
                        self.export_done += 1;
                    }
                    Err(error) => {
                        self.export_errors.push(format!("{title}: {error}"));
                    }
                }
                return self.start_next_batch_export();
            }
            Message::CancelBatchExport => {
                self.export_queue.clear();
                self.success("Đã dừng hàng đợi xuất MP4 (video hiện tại vẫn sẽ hoàn tất).");
            }
            Message::ExportVideo => {
                if !matches!(&self.modal, Some(Modal::Export { .. }))
                    || self.busy
                    || self.export_active.is_some()
                {
                    return Task::none();
                }
                self.persist_subtitle_style();
                self.busy = true;
                return background(
                    || Ok(rfd::FileDialog::new().pick_folder()),
                    Message::ExportVideoFolderPicked,
                );
            }
            Message::ExportVideoFolderPicked(reply) => {
                self.busy = false;
                match reply {
                    Ok(Some(folder)) => {
                        let Some(id) = self.selected.clone() else {
                            return Task::none();
                        };
                        let title = self
                            .jobs
                            .iter()
                            .find(|job| job.id == id)
                            .map(|job| job.settings.title.clone())
                            .unwrap_or_else(|| id.clone());
                        self.modal = None;
                        self.export_queue.clear();
                        self.export_queue.push_back((id, title, 1, 1));
                        self.export_dir = Some(folder);
                        self.export_done = 0;
                        self.export_errors.clear();
                        self.export_last_path = None;
                        self.export_started_at = None;
                        return self.start_next_batch_export();
                    }
                    Ok(None) => {}
                    Err(error) => self.error(error),
                }
            }
            Message::Help => {
                self.notice = None;
                self.quick_start_tab = QuickStartTab::Shortcuts;
                self.modal = Some(Modal::Onboarding);
            }
            Message::Cancel => {
                self.notice = None;
                self.modal = Some(Modal::Cancel);
            }
            Message::RequestDelete(id) if !self.busy => {
                let Some(job) = self.jobs.iter().find(|job| job.id == id) else {
                    return Task::none();
                };
                if !self.can_delete(job) {
                    self.error(
                        "Hãy dừng và xác minh phiên Colab đã đóng trước khi xóa tác vụ này.".into(),
                    );
                    return Task::none();
                }
                self.notice = None;
                self.modal = Some(Modal::Delete {
                    id: job.id.clone(),
                    title: job.settings.title.clone(),
                });
            }
            Message::RequestDelete(_) => {}
            Message::ConfirmDelete(id) if !self.busy => {
                let Some(service) = self.service.clone() else {
                    return Task::none();
                };
                self.busy = true;
                self.notice = None;
                let target = id.clone();
                return background(
                    move || result(service.delete(&id)),
                    move |reply| Message::Deleted(target.clone(), reply),
                );
            }
            Message::ConfirmDelete(_) => {}
            Message::Deleted(id, reply) => {
                self.busy = false;
                match reply {
                    Ok(()) => {
                        let title = self
                            .jobs
                            .iter()
                            .find(|job| job.id == id)
                            .map(|job| job.settings.title.clone());
                        self.jobs.retain(|job| job.id != id);
                        self.modal = None;
                        if self.selected.as_deref() == Some(id.as_str()) {
                            self.selected = None;
                            self.draft = None;
                            self.player = None;
                            self.loading_player = false;
                            self.segment = None;
                            self.captions = false;
                            self.fullscreen = false;
                            if self.page == Page::Detail {
                                self.page = Page::Projects;
                            }
                        }
                        if let Some(title) = title {
                            self.success(&self.tr_args("Đã xóa phiên “{0}”.", &[&title]));
                        } else {
                            self.success("Đã xóa phiên khỏi danh sách.");
                        }
                    }
                    Err(error) => self.error(error),
                }
            }
            Message::Close if matches!(self.modal, Some(Modal::DriveAuth { .. })) => {
                self.modal = None;
                if let Some(service) = self.service.as_ref() {
                    service.cancel_drive_auth();
                }
            }
            Message::Close if !self.busy && self.modal.is_some() => {
                let was_login = matches!(self.modal, Some(Modal::ColabLogin { .. }));
                self.modal = None;
                self.notice = None;
                if was_login {
                    if let Some(service) = self.service.clone() {
                        return background(
                            move || {
                                service.cancel_colab_login();
                                Ok(())
                            },
                            |_| Message::RefreshTools,
                        );
                    }
                }
            }
            Message::Close if self.fullscreen => return self.update(Message::Fullscreen),
            Message::Close => {
                self.notice = None;
                self.nav_open = false;
            }
            Message::Health => {
                if let Some(service) = self.service.clone() {
                    let s2 = service.clone();
                    return Task::batch([
                        Task::perform(async move { service.health() }, Message::HealthLoaded),
                        background(
                            move || Ok(s2.tools_status()),
                            |reply| Message::ToolsLoaded(reply.unwrap_or_default()),
                        ),
                    ]);
                }
            }
            Message::HealthLoaded(health) => self.health = Some(health),
            Message::SetLiveProvider(live) if !self.busy && live != self.live_provider() => {
                if let Some(service) = self.service.clone() {
                    self.busy = true;
                    self.notice = None;
                    return background(
                        move || result(service.set_live_provider(live)),
                        Message::ProviderChanged,
                    );
                }
            }
            Message::SetLiveProvider(_) => {}
            Message::ProviderChanged(reply) => {
                self.busy = false;
                match reply {
                    Ok(health) => {
                        if let Some(draft) = &mut self.draft {
                            draft.settings.simulated_consent = false;
                        }
                        let message = if health.live_provider {
                            "Đã chuyển sang Google Colab CLI (GPU thật)."
                        } else {
                            "Đã chuyển sang Colab mô phỏng (0 CU)."
                        };
                        self.health = Some(health);
                        self.success(message);
                    }
                    Err(error) => self.error(error),
                }
            }
            Message::SelectGlossary(id) => {
                self.selected_glossary = Some(id);
                self.term_source.clear();
                self.term_target.clear();
                self.editing_term = None;
                self.notice = None;
            }
            Message::NewGlossary if !self.busy && self.modal.is_none() => {
                self.notice = None;
                self.modal = Some(Modal::GlossaryForm {
                    id: None,
                    name: String::new(),
                    domain: DOMAINS[0].into(),
                });
            }
            Message::NewGlossary => {}
            Message::RenameGlossary(id) if !self.busy && self.modal.is_none() => {
                if let Some(glossary) = self.glossaries.iter().find(|g| g.id == id) {
                    self.notice = None;
                    self.modal = Some(Modal::GlossaryForm {
                        id: Some(glossary.id.clone()),
                        name: glossary.name.clone(),
                        domain: glossary.domain.clone(),
                    });
                }
            }
            Message::RenameGlossary(_) => {}
            Message::GlossaryFormName(value) => {
                if let Some(Modal::GlossaryForm { name, .. }) = &mut self.modal {
                    *name = value;
                }
            }
            Message::GlossaryFormDomain(value) => {
                if let Some(Modal::GlossaryForm { domain, .. }) = &mut self.modal {
                    *domain = value;
                }
            }
            Message::SubmitGlossaryForm if !self.busy => {
                let Some(service) = self.service.clone() else {
                    return Task::none();
                };
                let (id, name, domain) = match &self.modal {
                    Some(Modal::GlossaryForm { id, name, domain }) => {
                        (id.clone(), name.trim().to_string(), domain.clone())
                    }
                    _ => return Task::none(),
                };
                if name.is_empty() {
                    self.error("Hãy nhập tên bộ từ điển.".into());
                    return Task::none();
                }
                self.busy = true;
                self.notice = None;
                if let Some(existing_id) = id {
                    let entries = self
                        .glossaries
                        .iter()
                        .find(|g| g.id == existing_id)
                        .map(|g| g.entries.clone())
                        .unwrap_or_default();
                    return background(
                        move || {
                            result(service.update_glossary(&existing_id, name, domain, entries))
                        },
                        |reply| Message::GlossarySaved(GlossarySavedKind::Renamed, reply),
                    );
                }
                return background(
                    move || result(service.create_glossary(name, domain, Vec::new())),
                    |reply| Message::GlossarySaved(GlossarySavedKind::Created, reply),
                );
            }
            Message::SubmitGlossaryForm => {}
            Message::RequestDeleteGlossary(id) if !self.busy => {
                if let Some(glossary) = self.glossaries.iter().find(|g| g.id == id) {
                    self.notice = None;
                    self.modal = Some(Modal::DeleteGlossary {
                        id: glossary.id.clone(),
                        name: glossary.name.clone(),
                    });
                }
            }
            Message::RequestDeleteGlossary(_) => {}
            Message::ConfirmDeleteGlossary(id) if !self.busy => {
                let Some(service) = self.service.clone() else {
                    return Task::none();
                };
                self.busy = true;
                self.notice = None;
                let target = id.clone();
                return background(
                    move || result(service.delete_glossary(&id)),
                    move |reply| Message::GlossaryDeleted(target.clone(), reply),
                );
            }
            Message::ConfirmDeleteGlossary(_) => {}
            Message::GlossaryDeleted(id, reply) => {
                self.busy = false;
                match reply {
                    Ok(()) => {
                        self.glossaries.retain(|g| g.id != id);
                        if self.selected_glossary.as_deref() == Some(id.as_str()) {
                            self.selected_glossary = self.glossaries.first().map(|g| g.id.clone());
                            self.term_source.clear();
                            self.term_target.clear();
                            self.editing_term = None;
                        }
                        self.modal = None;
                        self.success("Đã xóa bộ từ điển.");
                    }
                    Err(error) => self.error(error),
                }
            }
            Message::TermSource(value) => self.term_source = value,
            Message::TermTarget(value) => self.term_target = value,
            Message::EditGlossaryTerm(idx) => {
                if let Some(entry) = self
                    .selected_glossary()
                    .and_then(|g| g.entries.get(idx))
                    .cloned()
                {
                    self.term_source = entry.source;
                    self.term_target = entry.target;
                    self.editing_term = Some(idx);
                    self.notice = None;
                }
            }
            Message::CancelEditGlossaryTerm => {
                self.term_source.clear();
                self.term_target.clear();
                self.editing_term = None;
            }
            Message::SaveGlossaryTerm if !self.busy => {
                let Some(service) = self.service.clone() else {
                    return Task::none();
                };
                let Some(glossary) = self.selected_glossary().cloned() else {
                    return Task::none();
                };
                let source = self.term_source.trim().to_string();
                let target = self.term_target.trim().to_string();
                if source.is_empty() || target.is_empty() {
                    self.error("Hãy nhập cả thuật ngữ gốc và bản dịch.".into());
                    return Task::none();
                }
                let mut entries = glossary.entries;
                let kind = if let Some(idx) = self.editing_term.filter(|&i| i < entries.len()) {
                    entries[idx] = GlossaryEntry { source, target };
                    GlossarySavedKind::TermUpdated
                } else {
                    entries.push(GlossaryEntry { source, target });
                    GlossarySavedKind::TermAdded
                };
                self.busy = true;
                self.notice = None;
                let id = glossary.id;
                let name = glossary.name;
                let domain = glossary.domain;
                return background(
                    move || result(service.update_glossary(&id, name, domain, entries)),
                    move |reply| Message::GlossarySaved(kind, reply),
                );
            }
            Message::SaveGlossaryTerm => {}
            Message::DeleteGlossaryTerm(idx) if !self.busy => {
                let Some(service) = self.service.clone() else {
                    return Task::none();
                };
                let Some(glossary) = self.selected_glossary().cloned() else {
                    return Task::none();
                };
                if idx >= glossary.entries.len() {
                    return Task::none();
                }
                let mut entries = glossary.entries;
                entries.remove(idx);
                if let Some(editing) = self.editing_term {
                    if editing == idx {
                        self.editing_term = None;
                        self.term_source.clear();
                        self.term_target.clear();
                    } else if editing > idx {
                        self.editing_term = Some(editing - 1);
                    }
                }
                self.busy = true;
                self.notice = None;
                let id = glossary.id;
                let name = glossary.name;
                let domain = glossary.domain;
                return background(
                    move || result(service.update_glossary(&id, name, domain, entries)),
                    |reply| Message::GlossarySaved(GlossarySavedKind::TermDeleted, reply),
                );
            }
            Message::DeleteGlossaryTerm(_) => {}
            Message::SaveJobGlossary(job_id) if !self.busy => {
                let Some(service) = self.service.clone() else {
                    return Task::none();
                };
                let Some(job) = self.jobs.iter().find(|job| job.id == job_id) else {
                    return Task::none();
                };
                let entries = parse_glossary_entries(&job.settings.glossary);
                if entries.is_empty() {
                    return Task::none();
                }
                let name: String = job.settings.title.trim().chars().take(100).collect();
                let domain = job.settings.domain.clone();
                self.busy = true;
                self.notice = None;
                return background(
                    move || result(service.create_glossary(name, domain, entries)),
                    |reply| Message::GlossarySaved(GlossarySavedKind::SavedFromJob, reply),
                );
            }
            Message::SaveJobGlossary(_) => {}
            Message::GlossarySaved(kind, reply) => {
                self.busy = false;
                match reply {
                    Ok(glossary) => {
                        if matches!(self.modal, Some(Modal::GlossaryForm { .. })) {
                            self.modal = None;
                        }
                        let name = glossary.name.clone();
                        let len = glossary.entries.len();
                        self.selected_glossary = Some(glossary.id.clone());
                        self.put_glossary(glossary);
                        match kind {
                            GlossarySavedKind::Created | GlossarySavedKind::SavedFromJob => {
                                self.term_source.clear();
                                self.term_target.clear();
                                self.editing_term = None;
                                self.success(&self.tr_args("Đã tạo bộ từ điển “{0}”.", &[&name]));
                            }
                            GlossarySavedKind::Renamed => {
                                self.success("Đã lưu bộ từ điển.");
                            }
                            GlossarySavedKind::TermAdded | GlossarySavedKind::TermUpdated => {
                                self.term_source.clear();
                                self.term_target.clear();
                                self.editing_term = None;
                                self.success("Đã cập nhật thuật ngữ.");
                            }
                            GlossarySavedKind::TermDeleted => {
                                if self.editing_term.is_some_and(|i| i >= len) {
                                    self.editing_term = None;
                                }
                                self.success("Đã xóa thuật ngữ.");
                            }
                        }
                    }
                    Err(error) => self.error(error),
                }
            }
            Message::ApplyGlossaryToDraft(id) => {
                let Some(glossary) = self.glossaries.iter().find(|g| g.id == id).cloned() else {
                    return Task::none();
                };
                if let Some(draft) = &mut self.draft {
                    let merged =
                        merge_glossary_text(&draft.glossary.text(), &glossary.render_text());
                    if merged.chars().count() > MAX_GLOSSARY_CHARS {
                        self.error("Bộ từ điển vượt quá giới hạn ký tự cho phép.".into());
                        return Task::none();
                    }
                    draft.glossary = text_editor::Content::with_text(&merged);
                    draft.advanced = true;
                    draft.settings.simulated_consent = false;
                    self.success(&self.tr_args(
                        "Đã áp dụng bộ từ điển “{0}” ({1} thuật ngữ).",
                        &[&glossary.name, &glossary.entries.len()],
                    ));
                }
            }
            Message::ClearDraftGlossary => {
                if let Some(draft) = &mut self.draft {
                    draft.glossary = text_editor::Content::new();
                    draft.settings.simulated_consent = false;
                }
            }
            Message::ApplyGlossaryToBatch(id) => {
                let Some(glossary) = self.glossaries.iter().find(|g| g.id == id).cloned() else {
                    return Task::none();
                };
                if let Some(Modal::Batch(draft)) = &mut self.modal {
                    let merged =
                        merge_glossary_text(&draft.glossary.text(), &glossary.render_text());
                    if merged.chars().count() > MAX_GLOSSARY_CHARS {
                        self.error("Bộ từ điển vượt quá giới hạn ký tự cho phép.".into());
                        return Task::none();
                    }
                    draft.glossary = text_editor::Content::with_text(&merged);
                    draft.advanced = true;
                    draft.consent = false;
                    self.success(&self.tr_args(
                        "Đã áp dụng bộ từ điển “{0}” ({1} thuật ngữ).",
                        &[&glossary.name, &glossary.entries.len()],
                    ));
                }
            }
            Message::ClearBatchGlossary => {
                if let Some(Modal::Batch(draft)) = &mut self.modal {
                    draft.glossary = text_editor::Content::new();
                    draft.consent = false;
                }
            }
            Message::RefreshTools => {
                if let Some(service) = self.service.clone() {
                    return background(
                        move || Ok(service.tools_status()),
                        |reply| Message::ToolsLoaded(reply.unwrap_or_default()),
                    );
                }
            }
            Message::ToolsLoaded(status) => {
                self.tools = Some(status);
            }
            Message::InstallColab if !self.busy && self.tools_busy.is_none() => {
                let Some(service) = self.service.clone() else {
                    return Task::none();
                };
                self.tools_busy = Some("Đang cài đặt / cập nhật Google Colab CLI…".into());
                self.notice = None;
                return background(
                    move || result(service.install_colab()),
                    Message::ColabInstalled,
                );
            }
            Message::InstallColab => {}
            Message::ColabInstalled(reply) => {
                self.tools_busy = None;
                match reply {
                    Ok((version, status, health)) => {
                        self.tools = Some(status);
                        self.health = Some(health);
                        self.success(
                            &self.tr_args(
                                "Đã cài đặt / cập nhật Google Colab CLI ({0}).",
                                &[&version],
                            ),
                        );
                    }
                    Err(error) => self.error(error),
                }
            }
            Message::StartColabLogin if !self.busy && self.tools_busy.is_none() => {
                let Some(service) = self.service.clone() else {
                    return Task::none();
                };
                self.tools_busy = Some("Đang mở liên kết đăng nhập Google Colab…".into());
                self.notice = None;
                return background(
                    move || result(service.start_colab_login()),
                    Message::ColabLoginStarted,
                );
            }
            Message::StartColabLogin => {}
            Message::ColabLoginStarted(reply) => {
                self.tools_busy = None;
                match reply {
                    Ok(ColabLoginStart::AlreadySignedIn(colab)) => {
                        if let Some(tools) = &mut self.tools {
                            tools.colab = *colab;
                        }
                        self.success("Đã đăng nhập Google Colab.");
                    }
                    Ok(ColabLoginStart::NeedCode { url }) => {
                        self.modal = Some(Modal::ColabLogin {
                            url,
                            code: String::new(),
                        });
                    }
                    Err(error) => self.error(error),
                }
            }
            Message::ColabLoginCode(value) => {
                if let Some(Modal::ColabLogin { code, .. }) = &mut self.modal {
                    *code = value;
                }
            }
            Message::OpenColabLoginUrl(url) => {
                return background(
                    move || result(localizer_core::tools::open_url_in_browser(&url)),
                    |_| Message::RefreshTools,
                );
            }
            Message::SubmitColabLogin if !self.busy && self.tools_busy.is_none() => {
                let Some(service) = self.service.clone() else {
                    return Task::none();
                };
                let code = match &self.modal {
                    Some(Modal::ColabLogin { code, .. }) => code.trim().to_string(),
                    _ => return Task::none(),
                };
                if code.is_empty() {
                    self.error("Hãy dán mã xác thực từ Google.".into());
                    return Task::none();
                }
                self.tools_busy = Some("Đang xác thực tài khoản Google Colab…".into());
                self.notice = None;
                return background(
                    move || result(service.finish_colab_login(&code)),
                    Message::ColabLoginFinished,
                );
            }
            Message::SubmitColabLogin => {}
            Message::ColabLoginFinished(reply) => {
                self.tools_busy = None;
                match reply {
                    Ok(status) => {
                        self.modal = None;
                        self.tools = Some(status);
                        self.success("Đăng nhập Google Colab thành công.");
                    }
                    Err(error) => self.error(error),
                }
            }
            Message::CancelColabLogin => {
                self.modal = None;
                self.notice = None;
                self.tools_busy = None;
                if let Some(service) = self.service.clone() {
                    return background(
                        move || {
                            service.cancel_colab_login();
                            Ok(())
                        },
                        |_| Message::RefreshTools,
                    );
                }
            }
            Message::LogoutColab if !self.busy && self.tools_busy.is_none() => {
                let Some(service) = self.service.clone() else {
                    return Task::none();
                };
                self.tools_busy = Some("Đang đăng xuất Google Colab…".into());
                self.notice = None;
                return background(
                    move || result(service.logout_colab()),
                    |reply| Message::ColabActionDone("Đã đăng xuất Google Colab.".into(), reply),
                );
            }
            Message::LogoutColab => {}
            Message::StopColabSession(name) if !self.busy && self.tools_busy.is_none() => {
                let Some(service) = self.service.clone() else {
                    return Task::none();
                };
                let msg = self.tr_args("Đã yêu cầu dừng phiên “{0}”.", &[&name]);
                self.tools_busy = Some("Đang dừng phiên Colab…".into());
                self.notice = None;
                return background(
                    move || result(service.stop_colab_session(&name)),
                    move |reply| Message::ColabActionDone(msg.clone(), reply),
                );
            }
            Message::StopColabSession(_) => {}
            Message::ColabActionDone(msg, reply) => {
                self.tools_busy = None;
                match reply {
                    Ok(status) => {
                        self.tools = Some(status);
                        self.success(&msg);
                    }
                    Err(error) => self.error(error),
                }
            }
            Message::HfTokenInput(value) => self.hf_token_input = value,
            Message::SaveHfToken if !self.busy && self.tools_busy.is_none() => {
                let Some(service) = self.service.clone() else {
                    return Task::none();
                };
                let token = self.hf_token_input.trim().to_string();
                if token.is_empty() {
                    self.error("Hãy nhập Hugging Face token.".into());
                    return Task::none();
                }
                self.tools_busy = Some("Đang lưu và kiểm tra Hugging Face token…".into());
                self.notice = None;
                return background(
                    move || result(service.save_and_verify_hf_token(&token)),
                    Message::HfTokenVerified,
                );
            }
            Message::SaveHfToken => {}
            Message::VerifyHfToken if !self.busy && self.tools_busy.is_none() => {
                let Some(service) = self.service.clone() else {
                    return Task::none();
                };
                self.tools_busy = Some("Đang kiểm tra Hugging Face token…".into());
                self.notice = None;
                return background(
                    move || result(service.verify_saved_hf_token()),
                    Message::HfTokenVerified,
                );
            }
            Message::VerifyHfToken => {}
            Message::ClearHfToken if !self.busy && self.tools_busy.is_none() => {
                let Some(service) = self.service.clone() else {
                    return Task::none();
                };
                self.tools_busy = Some("Đang xóa Hugging Face token…".into());
                self.notice = None;
                return background(
                    move || result(service.clear_hf_token()),
                    |reply| Message::ColabActionDone("Đã xóa Hugging Face token.".into(), reply),
                );
            }
            Message::ClearHfToken => {}
            Message::HfTokenVerified(reply) => {
                self.tools_busy = None;
                match reply {
                    Ok((username, status)) => {
                        self.hf_token_input.clear();
                        self.tools = Some(status);
                        self.success(
                            &self.tr_args("Đã xác thực tài khoản Hugging Face @{0}.", &[&username]),
                        );
                    }
                    Err(error) => self.error(error),
                }
            }
            Message::InstallYtDlp if !self.busy && self.tools_busy.is_none() => {
                let Some(service) = self.service.clone() else {
                    return Task::none();
                };
                self.tools_busy = Some("Đang cài đặt / cập nhật yt-dlp…".into());
                self.notice = None;
                return background(
                    move || result(service.install_yt_dlp()),
                    Message::YtDlpInstalled,
                );
            }
            Message::InstallYtDlp => {}
            Message::YtDlpInstalled(reply) => {
                self.tools_busy = None;
                match reply {
                    Ok((version, status, health)) => {
                        self.tools = Some(status);
                        self.health = Some(health);
                        self.success(
                            &self.tr_args("Đã cài đặt / cập nhật yt-dlp ({0}).", &[&version]),
                        );
                    }
                    Err(error) => self.error(error),
                }
            }
            Message::InstallFfmpeg if !self.busy && self.tools_busy.is_none() => {
                let Some(service) = self.service.clone() else {
                    return Task::none();
                };
                self.tools_busy = Some("Đang tải và cài đặt FFmpeg / FFprobe…".into());
                self.notice = None;
                return background(
                    move || result(service.install_ffmpeg()),
                    Message::FfmpegInstalled,
                );
            }
            Message::InstallFfmpeg => {}
            Message::FfmpegInstalled(reply) => {
                self.tools_busy = None;
                match reply {
                    Ok((version, status, health)) => {
                        self.tools = Some(status);
                        self.health = Some(health);
                        self.success(
                            &self.tr_args("Đã cài đặt / cập nhật FFmpeg ({0}).", &[&version]),
                        );
                    }
                    Err(error) => self.error(error),
                }
            }
            Message::OpenOnboarding if !self.busy => {
                self.notice = None;
                self.quick_start_tab = QuickStartTab::Setup;
                self.modal = Some(Modal::Onboarding);
                if self.tools.is_none() && self.tools_busy.is_none() {
                    if let Some(service) = self.service.clone() {
                        return background(
                            move || Ok(service.tools_status()),
                            |reply| Message::ToolsLoaded(reply.unwrap_or_default()),
                        );
                    }
                }
            }
            Message::OpenOnboarding => {}
            Message::DismissOnboarding(remember) => {
                self.modal = None;
                self.notice = None;
                if remember && !self.prefs.onboarding_dismissed {
                    self.save_prefs(Prefs {
                        onboarding_dismissed: true,
                        ..self.prefs.clone()
                    });
                }
            }
            Message::OnboardingGoSettings => {
                self.modal = None;
                return self.update(Message::Go(Page::Settings));
            }
            Message::OnboardingOpenSample => {
                self.modal = None;
                self.notice = None;
                if let Some(id) = self
                    .jobs
                    .iter()
                    .find(|j| is_sample(j))
                    .map(|j| j.id.clone())
                {
                    return self.update(Message::Open(id));
                }
                return self.update(Message::Go(Page::Projects));
            }
            Message::DriveEnabled(enabled) => {
                self.save_prefs(Prefs {
                    drive_enabled: enabled,
                    ..self.prefs.clone()
                });
            }
            Message::DriveFolderInput(value) => self.drive_folder_input = value,
            Message::SaveDriveFolder => {
                match localizer_core::tools::validate_drive_folder(&self.drive_folder_input) {
                    Ok(folder) => {
                        self.drive_folder_input = folder.clone();
                        self.save_prefs(Prefs {
                            drive_folder: folder,
                            ..self.prefs.clone()
                        });
                        self.success("Đã lưu thư mục Google Drive.");
                        if let Some(service) = self.service.clone() {
                            return background(
                                move || Ok(service.tools_status()),
                                |reply| Message::ToolsLoaded(reply.unwrap_or_default()),
                            );
                        }
                    }
                    Err(err) => self.error(err.to_string()),
                }
            }
            Message::InstallRclone if !self.busy && self.tools_busy.is_none() => {
                let Some(service) = self.service.clone() else {
                    return Task::none();
                };
                self.tools_busy = Some("Đang cài đặt / cập nhật rclone…".into());
                self.notice = None;
                return background(
                    move || result(service.install_rclone()),
                    Message::RcloneInstalled,
                );
            }
            Message::InstallRclone => {}
            Message::RcloneInstalled(reply) => {
                self.tools_busy = None;
                match reply {
                    Ok((version, status)) => {
                        self.tools = Some(status);
                        self.success(
                            &self.tr_args("Đã cài đặt / cập nhật rclone ({0}).", &[&version]),
                        );
                    }
                    Err(error) => self.error(error),
                }
            }
            Message::ConnectGoogleDrive if !self.busy && self.tools_busy.is_none() => {
                let Some(service) = self.service.clone() else {
                    return Task::none();
                };
                self.tools_busy = Some("Đang mở trình duyệt để kết nối Google Drive…".into());
                self.notice = None;
                return background(
                    move || result(service.connect_google_drive()),
                    |reply| {
                        Message::DriveConnectionChanged("Đã kết nối Google Drive.".into(), reply)
                    },
                );
            }
            Message::ConnectGoogleDrive => {}
            Message::DisconnectGoogleDrive if !self.busy && self.tools_busy.is_none() => {
                let Some(service) = self.service.clone() else {
                    return Task::none();
                };
                self.tools_busy = Some("Đang ngắt kết nối Google Drive…".into());
                self.notice = None;
                return background(
                    move || result(service.disconnect_google_drive()),
                    |reply| {
                        Message::DriveConnectionChanged(
                            "Đã ngắt kết nối Google Drive.".into(),
                            reply,
                        )
                    },
                );
            }
            Message::DisconnectGoogleDrive => {}
            Message::DriveConnectionChanged(msg, reply) => {
                self.tools_busy = None;
                match reply {
                    Ok((prefs, status)) => {
                        self.drive_folder_input = prefs.drive_folder.clone();
                        self.prefs = prefs;
                        self.tools = Some(status);
                        self.success(&msg);
                    }
                    Err(error) => self.error(error),
                }
            }
            Message::WarmDriveCache if !self.busy && self.tools_busy.is_none() => {
                let Some(service) = self.service.clone() else {
                    return Task::none();
                };
                self.tools_busy =
                    Some("Đang nạp cache model & wheels lên Google Drive (Colab CPU)…".into());
                self.notice = None;
                return background(
                    move || result(service.warm_drive_cache()),
                    Message::DriveCacheWarmed,
                );
            }
            Message::WarmDriveCache => {}
            Message::DriveCacheWarmed(reply) => {
                self.tools_busy = None;
                if matches!(self.modal, Some(Modal::DriveAuth { .. })) {
                    self.modal = None;
                }
                match reply {
                    Ok(status) => {
                        self.tools = Some(status);
                        self.success("Đã nạp sẵn cache model & wheels lên Google Drive.");
                    }
                    Err(error) => self.error(error),
                }
            }
            Message::ConfirmDriveAuth => {
                if let Some(Modal::DriveAuth { confirming, .. }) = &mut self.modal {
                    if !*confirming {
                        *confirming = true;
                        if let Some(service) = self.service.as_ref() {
                            service.confirm_drive_auth();
                        }
                    }
                }
            }
            Message::CancelDriveAuth => {
                self.modal = None;
                if let Some(service) = self.service.as_ref() {
                    service.cancel_drive_auth();
                }
            }
        }
        Task::none()
    }
}

pub fn is_sample(job: &Job) -> bool {
    job.id == demo::ID
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_preserves_multiline_glossary_and_rechecks_consent_when_budget_changes() {
        let mut draft = Draft::new(demo::project().settings);
        assert_eq!(draft.validated().unwrap().glossary.lines().count(), 3);
        draft.set(DraftField::Consent(true));
        assert!(draft.validated().unwrap().simulated_consent);
        draft.set(DraftField::Minutes("7".into()));
        let settings = draft.validated().unwrap();
        assert_eq!(settings.max_minutes, 7);
        assert!(!settings.simulated_consent);
        draft.set(DraftField::Budget("NaN".into()));
        assert!(draft.validated().is_none());
    }

    #[test]
    fn start_runs_in_background_without_locking_ui_navigation() {
        let dir = std::env::temp_dir().join(format!(
            "speeto-state-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let service = Arc::new(
            Localizer::open(
                dir.clone(),
                Box::new(Ffmpeg::default()),
                Box::new(localizer_core::provider::MockColab),
            )
            .unwrap(),
        );
        let mut job_a = demo::project();
        job_a.id = "job-a".into();
        job_a.status = Status::Draft;
        job_a.completed_steps = 0;
        let mut job_b = demo::project();
        job_b.id = "job-b".into();
        job_b.status = Status::Review;
        let mut draft = Draft::new(job_a.settings.clone());
        draft.confirm = true;
        draft.set(DraftField::Consent(true));

        let mut app = App {
            service: Some(service),
            prefs: Prefs::default(),
            jobs: vec![job_a, job_b],
            health: None,
            loading: false,
            notice: None,
            page: Page::Detail,
            selected: Some("job-a".into()),
            search: String::new(),
            review_search: String::new(),
            draft: Some(draft),
            layer: Layer::Translation,
            segment: None,
            resolved: false,
            modal: None,
            player: None,
            position: 0,
            captions: false,
            pad_pct: 15,
            font_size: 20,
            max_line: 42,
            fullscreen: false,
            size: Size::new(1440.0, 960.0),
            id: None,
            busy: false,
            pending_job: None,
            pulse: 0,
            step_started_at: None,
            loading_player: false,
            polling: false,
            nav_open: false,
            yt_queue: VecDeque::new(),
            yt_active: None,
            yt_imported: 0,
            export_queue: VecDeque::new(),
            export_active: None,
            export_dir: None,
            export_done: 0,
            export_errors: Vec::new(),
            export_progress: Arc::new(AtomicU32::new(0)),
            export_started_at: None,
            export_last_path: None,
            glossaries: Vec::new(),
            selected_glossary: None,
            term_source: String::new(),
            term_target: String::new(),
            editing_term: None,
            tools: None,
            tools_busy: None,
            hf_token_input: String::new(),
            drive_folder_input: DEFAULT_DRIVE_FOLDER.into(),
            project_filter: ProjectFilter::default(),
            quick_start_tab: QuickStartTab::default(),
        };

        let _ = app.update(Message::Start);
        assert!(!app.busy, "UI must remain interactive while Colab starts");
        assert!(app.is_job_pending("job-a"));
        let running = app
            .running_job()
            .expect("job-a should transition to Running");
        assert_eq!(running.id, "job-a");
        assert!(app.progress_value(running) > 0.0);

        // User can freely switch pages and open another project while job-a starts in background.
        let _ = app.update(Message::Go(Page::Projects));
        assert_eq!(app.page, Page::Projects);
        let _ = app.update(Message::Go(Page::Settings));
        assert_eq!(app.page, Page::Settings);
        let _ = app.update(Message::Open("job-b".into()));
        assert_eq!(app.page, Page::Detail);
        assert_eq!(app.selected.as_deref(), Some("job-b"));

        let prev_pulse = app.pulse;
        let _ = app.update(Message::Tick);
        assert!(app.pulse > prev_pulse);

        // RequestDelete is rejected on the running job, allowed on finished job-b.
        let _ = app.update(Message::RequestDelete("job-a".into()));
        assert!(app.modal.is_none());
        let _ = app.update(Message::RequestDelete("job-b".into()));
        assert!(matches!(
            &app.modal,
            Some(Modal::Delete { id, .. }) if id == "job-b"
        ));
        let _ = app.update(Message::Deleted("job-b".into(), Ok(())));
        assert!(app.modal.is_none());
        assert_eq!(app.page, Page::Projects);
        assert!(app.selected.is_none());
        assert_eq!(app.jobs.len(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn glossary_quick_picker_merges_and_clears_for_draft_and_batch() {
        let mut settings = demo::project().settings;
        settings.glossary = "gradient descent → hạ gradient\nEpoch → kỷ nguyên".into();
        let mut draft = Draft::new(settings);
        draft.set(DraftField::Consent(true));
        let mut batch = BatchDraft::new(vec!["job-1".into()], &Prefs::default());
        batch.glossary = text_editor::Content::with_text("Epoch → vòng lặp cũ\nloss → hàm mất mát");
        batch.consent = true;

        let shared = Glossary {
            id: "gls-1".into(),
            name: "AI & ML".into(),
            domain: "Kỹ thuật phần mềm".into(),
            entries: vec![
                GlossaryEntry {
                    source: "epoch".into(),
                    target: "kỷ nguyên mới".into(),
                },
                GlossaryEntry {
                    source: "overfitting".into(),
                    target: "quá khớp".into(),
                },
            ],
            updated_at: 1,
        };

        let mut app = App {
            service: None,
            prefs: Prefs::default(),
            jobs: Vec::new(),
            health: None,
            loading: false,
            notice: None,
            page: Page::Detail,
            selected: None,
            search: String::new(),
            review_search: String::new(),
            draft: Some(draft),
            layer: Layer::Translation,
            segment: None,
            resolved: false,
            modal: Some(Modal::Batch(batch)),
            player: None,
            position: 0,
            captions: false,
            pad_pct: 15,
            font_size: 20,
            max_line: 42,
            fullscreen: false,
            size: Size::new(1440.0, 960.0),
            id: None,
            busy: false,
            pending_job: None,
            pulse: 0,
            step_started_at: None,
            loading_player: false,
            polling: false,
            nav_open: false,
            yt_queue: VecDeque::new(),
            yt_active: None,
            yt_imported: 0,
            export_queue: VecDeque::new(),
            export_active: None,
            export_dir: None,
            export_done: 0,
            export_errors: Vec::new(),
            export_progress: Arc::new(AtomicU32::new(0)),
            export_started_at: None,
            export_last_path: None,
            glossaries: vec![shared],
            selected_glossary: Some("gls-1".into()),
            term_source: String::new(),
            term_target: String::new(),
            editing_term: None,
            tools: None,
            tools_busy: None,
            hf_token_input: String::new(),
            drive_folder_input: DEFAULT_DRIVE_FOLDER.into(),
            project_filter: ProjectFilter::default(),
            quick_start_tab: QuickStartTab::default(),
        };

        let _ = app.update(Message::ApplyGlossaryToDraft("gls-1".into()));
        let d = app.draft.as_ref().unwrap();
        assert!(d.advanced);
        assert!(!d.settings.simulated_consent);
        let d_entries = parse_glossary_entries(&d.glossary.text());
        assert_eq!(d_entries.len(), 3);
        assert_eq!(d_entries[1].target, "kỷ nguyên mới");

        let _ = app.update(Message::ClearDraftGlossary);
        assert!(app
            .draft
            .as_ref()
            .unwrap()
            .glossary
            .text()
            .trim()
            .is_empty());
        assert!(!app.draft.as_ref().unwrap().settings.simulated_consent);

        let _ = app.update(Message::ApplyGlossaryToBatch("gls-1".into()));
        if let Some(Modal::Batch(b)) = &app.modal {
            assert!(b.advanced);
            assert!(!b.consent);
            let b_entries = parse_glossary_entries(&b.glossary.text());
            assert_eq!(b_entries.len(), 3);
            assert_eq!(b_entries[0].target, "kỷ nguyên mới");
        } else {
            panic!("expected batch modal");
        }

        let _ = app.update(Message::ClearBatchGlossary);
        if let Some(Modal::Batch(b)) = &app.modal {
            assert!(b.glossary.text().trim().is_empty());
            assert!(!b.consent);
        } else {
            panic!("expected batch modal");
        }
    }

    #[test]
    fn settings_updates_gpu_llm_prefs_and_handles_colab_login_modal() {
        let mut app = App {
            service: None,
            prefs: Prefs::default(),
            jobs: Vec::new(),
            health: None,
            loading: false,
            notice: None,
            page: Page::Settings,
            selected: None,
            search: String::new(),
            review_search: String::new(),
            draft: None,
            layer: Layer::Translation,
            segment: None,
            resolved: false,
            modal: None,
            player: None,
            position: 0,
            captions: false,
            pad_pct: 15,
            font_size: 20,
            max_line: 42,
            fullscreen: false,
            size: Size::new(1440.0, 960.0),
            id: None,
            busy: false,
            pending_job: None,
            pulse: 0,
            step_started_at: None,
            loading_player: false,
            polling: false,
            nav_open: false,
            yt_queue: VecDeque::new(),
            yt_active: None,
            yt_imported: 0,
            export_queue: VecDeque::new(),
            export_active: None,
            export_dir: None,
            export_done: 0,
            export_errors: Vec::new(),
            export_progress: Arc::new(AtomicU32::new(0)),
            export_started_at: None,
            export_last_path: None,
            glossaries: Vec::new(),
            selected_glossary: None,
            term_source: String::new(),
            term_target: String::new(),
            editing_term: None,
            tools: None,
            tools_busy: None,
            hf_token_input: String::new(),
            drive_folder_input: DEFAULT_DRIVE_FOLDER.into(),
            project_filter: ProjectFilter::default(),
            quick_start_tab: QuickStartTab::default(),
        };

        let _ = app.update(Message::DefaultColabGpu(ColabGpuOrder::T4ThenL4));
        assert_eq!(app.prefs.colab_gpu, ColabGpuOrder::T4ThenL4);

        let _ = app.update(Message::DefaultLlmModel(LlmModelPreset::Gemma4E4b));
        assert_eq!(app.prefs.llm_model, LlmModelPreset::Gemma4E4b);

        let _ = app.update(Message::ColabLoginStarted(Ok(ColabLoginStart::NeedCode {
            url: "https://accounts.google.com/o/oauth2/auth?x=1".into(),
        })));
        assert!(matches!(app.modal, Some(Modal::ColabLogin { .. })));

        let _ = app.update(Message::ColabLoginCode("4/abc123".into()));
        if let Some(Modal::ColabLogin { code, .. }) = &app.modal {
            assert_eq!(code, "4/abc123");
        } else {
            panic!("expected ColabLogin modal");
        }

        let _ = app.update(Message::CancelColabLogin);
        assert!(app.modal.is_none());

        let _ = app.update(Message::DriveFolderInput("  /SpeetoCache/  ".into()));
        let _ = app.update(Message::SaveDriveFolder);
        assert_eq!(app.prefs.drive_folder, "SpeetoCache");
        assert_eq!(app.drive_folder_input, "SpeetoCache");

        let mut updated_prefs = app.prefs.clone();
        updated_prefs.drive_enabled = true;
        let _ = app.update(Message::DriveConnectionChanged(
            "Đã kết nối Google Drive.".into(),
            Ok((updated_prefs, ToolsStatus::default())),
        ));
        assert!(app.prefs.drive_enabled);
        let _ = app.update(Message::DriveEnabled(false));
        assert!(!app.prefs.drive_enabled);
    }

    #[test]
    fn onboarding_auto_opens_when_tools_missing_and_respects_dismissal() {
        let mut app = App {
            service: None,
            prefs: Prefs::default(),
            jobs: Vec::new(),
            health: None,
            loading: false,
            notice: None,
            page: Page::Projects,
            selected: None,
            search: String::new(),
            review_search: String::new(),
            draft: None,
            layer: Layer::Translation,
            segment: None,
            resolved: false,
            modal: None,
            player: None,
            position: 0,
            captions: false,
            pad_pct: 15,
            font_size: 20,
            max_line: 42,
            fullscreen: false,
            size: Size::new(1440.0, 960.0),
            id: None,
            busy: false,
            pending_job: None,
            pulse: 0,
            step_started_at: None,
            loading_player: false,
            polling: false,
            nav_open: false,
            yt_queue: VecDeque::new(),
            yt_active: None,
            yt_imported: 0,
            export_queue: VecDeque::new(),
            export_active: None,
            export_dir: None,
            export_done: 0,
            export_errors: Vec::new(),
            export_progress: Arc::new(AtomicU32::new(0)),
            export_started_at: None,
            export_last_path: None,
            glossaries: Vec::new(),
            selected_glossary: None,
            term_source: String::new(),
            term_target: String::new(),
            editing_term: None,
            tools: None,
            tools_busy: None,
            hf_token_input: String::new(),
            drive_folder_input: DEFAULT_DRIVE_FOLDER.into(),
            project_filter: ProjectFilter::default(),
            quick_start_tab: QuickStartTab::default(),
        };

        let missing_health = Health {
            ffmpeg: false,
            ffprobe: false,
            provider: "mock".into(),
            mode: "desktop".into(),
            colab_cli: false,
            live_provider: false,
            yt_dlp: false,
        };
        let ready_health = Health {
            ffmpeg: true,
            ffprobe: true,
            provider: "mock".into(),
            mode: "desktop".into(),
            colab_cli: true,
            live_provider: false,
            yt_dlp: true,
        };

        // Missing tools on fresh install auto-opens Onboarding.
        let _ = app.update(Message::Boot(Ok((
            Vec::new(),
            Vec::new(),
            missing_health.clone(),
        ))));
        assert!(matches!(app.modal, Some(Modal::Onboarding)));

        // Dismiss with remember persists flag and prevents reopening.
        let _ = app.update(Message::DismissOnboarding(true));
        assert!(app.modal.is_none());
        assert!(app.prefs.onboarding_dismissed);

        let _ = app.update(Message::Boot(Ok((Vec::new(), Vec::new(), missing_health))));
        assert!(app.modal.is_none());

        // Ready health does not auto-open even when not dismissed.
        app.prefs.onboarding_dismissed = false;
        let _ = app.update(Message::Boot(Ok((Vec::new(), Vec::new(), ready_health))));
        assert!(app.modal.is_none());

        // Manual reopen and jump to Settings work cleanly.
        let _ = app.update(Message::Import);
        assert!(matches!(
            app.modal,
            Some(Modal::Import {
                tab: ImportTab::Youtube,
                ..
            })
        ));
        let _ = app.update(Message::ImportTab(ImportTab::Local));
        assert!(matches!(
            app.modal,
            Some(Modal::Import {
                tab: ImportTab::Local,
                ..
            })
        ));
        let _ = app.update(Message::Close);
        let _ = app.update(Message::OpenOnboarding);
        assert!(matches!(app.modal, Some(Modal::Onboarding)));
        assert_eq!(app.quick_start_tab, QuickStartTab::Setup);
        let _ = app.update(Message::Help);
        assert!(matches!(app.modal, Some(Modal::Onboarding)));
        assert_eq!(app.quick_start_tab, QuickStartTab::Shortcuts);
        let _ = app.update(Message::QuickStartTab(QuickStartTab::Setup));
        assert_eq!(app.quick_start_tab, QuickStartTab::Setup);
        let _ = app.update(Message::OpenOnboarding);
        let _ = app.update(Message::OnboardingGoSettings);
        assert!(app.modal.is_none());
        assert_eq!(app.page, Page::Settings);

        assert_eq!(app.project_filter, ProjectFilter::All);
        let _ = app.update(Message::ProjectFilter(ProjectFilter::NeedsReview));
        assert_eq!(app.project_filter, ProjectFilter::NeedsReview);
    }

    #[test]
    fn retry_opens_detail_and_resumes_failed_job() {
        let dir = std::env::temp_dir().join(format!(
            "speeto-retry-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let service = Arc::new(
            Localizer::open(
                dir.clone(),
                Box::new(Ffmpeg::default()),
                Box::new(localizer_core::provider::MockColab),
            )
            .unwrap(),
        );
        let mut failed_job = demo::project();
        failed_job.id = "job-failed".into();
        failed_job.status = Status::Failed;
        failed_job.prepared = true;
        failed_job.cleanup = Cleanup::Pending;
        failed_job.completed_steps = 4;

        let mut unprepared_job = demo::project();
        unprepared_job.id = "job-unprepared".into();
        unprepared_job.status = Status::Failed;
        unprepared_job.prepared = false;
        unprepared_job.cleanup = Cleanup::Stopped;

        let mut draft_job = demo::project();
        draft_job.id = "job-draft".into();
        draft_job.status = Status::Draft;
        draft_job.prepared = true;
        draft_job.cleanup = Cleanup::Idle;

        let mut app = App {
            service: Some(service),
            prefs: Prefs::default(),
            jobs: vec![failed_job, unprepared_job, draft_job],
            health: None,
            loading: false,
            notice: Some(("old notice".into(), true)),
            page: Page::Projects,
            selected: None,
            search: String::new(),
            review_search: String::new(),
            draft: None,
            layer: Layer::Translation,
            segment: None,
            resolved: false,
            modal: None,
            player: None,
            position: 0,
            captions: false,
            pad_pct: 15,
            font_size: 20,
            max_line: 42,
            fullscreen: false,
            size: Size::new(1440.0, 960.0),
            id: None,
            busy: false,
            pending_job: None,
            pulse: 0,
            step_started_at: None,
            loading_player: false,
            polling: false,
            nav_open: false,
            yt_queue: VecDeque::new(),
            yt_active: None,
            yt_imported: 0,
            export_queue: VecDeque::new(),
            export_active: None,
            export_dir: None,
            export_done: 0,
            export_errors: Vec::new(),
            export_progress: Arc::new(AtomicU32::new(0)),
            export_started_at: None,
            export_last_path: None,
            glossaries: Vec::new(),
            selected_glossary: None,
            term_source: String::new(),
            term_target: String::new(),
            editing_term: None,
            tools: None,
            tools_busy: None,
            hf_token_input: String::new(),
            drive_folder_input: DEFAULT_DRIVE_FOLDER.into(),
            project_filter: ProjectFilter::default(),
            quick_start_tab: QuickStartTab::default(),
        };

        assert!(!app.can_retry(&app.jobs[0]));
        assert!(!app.can_retry(&app.jobs[1]));
        assert!(!app.can_retry(&app.jobs[2]));

        // Blocked while cleanup is pending.
        let _ = app.update(Message::Retry("job-failed".into()));
        assert_eq!(app.page, Page::Projects);
        assert!(app.pending_job.is_none());

        app.jobs[0].cleanup = Cleanup::Stopped;
        assert!(app.can_retry(&app.jobs[0]));

        let _ = app.update(Message::Retry("job-failed".into()));
        assert_eq!(app.page, Page::Detail);
        assert_eq!(app.selected.as_deref(), Some("job-failed"));
        assert_eq!(app.pending_job.as_deref(), Some("job-failed"));
        assert_eq!(app.jobs[0].status, Status::Running);
        assert_eq!(app.jobs[0].cleanup, Cleanup::Active);
        assert!(app.notice.is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn subtitle_style_persists_across_jobs_and_batch_export_filters_eligible() {
        let dir = std::env::temp_dir().join(format!(
            "speeto-style-batch-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let service = Arc::new(
            Localizer::open(
                dir.clone(),
                Box::new(Ffmpeg::default()),
                Box::new(localizer_core::provider::MockColab),
            )
            .unwrap(),
        );
        let mut review_video = demo::project();
        review_video.id = "vid-review".into();
        review_video.status = Status::Review;
        review_video.media.video = true;

        let mut completed_video = demo::project();
        completed_video.id = "vid-done".into();
        completed_video.status = Status::Completed;
        completed_video.media.video = true;
        completed_video.settings.target_lang = Language::Jp;

        let mut audio_only = demo::project();
        audio_only.id = "aud-review".into();
        audio_only.status = Status::Review;
        audio_only.media.video = false;

        let mut draft_video = demo::project();
        draft_video.id = "vid-draft".into();
        draft_video.status = Status::Draft;
        draft_video.media.video = true;

        let mut app = App {
            service: Some(service.clone()),
            prefs: Prefs::default(),
            jobs: vec![review_video, completed_video, audio_only, draft_video],
            health: None,
            loading: false,
            notice: None,
            page: Page::Projects,
            selected: None,
            search: String::new(),
            review_search: String::new(),
            draft: None,
            layer: Layer::Translation,
            segment: None,
            resolved: false,
            modal: None,
            player: None,
            position: 0,
            captions: false,
            pad_pct: DEFAULT_PAD_PCT,
            font_size: DEFAULT_FONT_SIZE,
            max_line: DEFAULT_MAX_LINE,
            fullscreen: false,
            size: Size::new(1440.0, 960.0),
            id: None,
            busy: false,
            pending_job: None,
            pulse: 0,
            step_started_at: None,
            loading_player: false,
            polling: false,
            nav_open: false,
            yt_queue: VecDeque::new(),
            yt_active: None,
            yt_imported: 0,
            export_queue: VecDeque::new(),
            export_active: None,
            export_dir: None,
            export_done: 0,
            export_errors: Vec::new(),
            export_progress: Arc::new(AtomicU32::new(0)),
            export_started_at: None,
            export_last_path: None,
            glossaries: Vec::new(),
            selected_glossary: None,
            term_source: String::new(),
            term_target: String::new(),
            editing_term: None,
            tools: None,
            tools_busy: None,
            hf_token_input: String::new(),
            drive_folder_input: DEFAULT_DRIVE_FOLDER.into(),
            project_filter: ProjectFilter::default(),
            quick_start_tab: QuickStartTab::default(),
        };

        let _ = app.update(Message::PadRatio(24));
        let _ = app.update(Message::FontSize(28));
        let _ = app.update(Message::MaxLine(32));
        let _ = app.update(Message::SaveSubtitleStyle);

        let saved = service.prefs();
        assert_eq!(saved.pad_pct, 24);
        assert_eq!(saved.font_size, 28);
        assert_eq!(saved.max_line, 32);

        // Switching to a Japanese job must keep the shared batch subtitle settings.
        let _ = app.update(Message::Open("vid-done".into()));
        assert_eq!(app.pad_pct, 24);
        assert_eq!(app.font_size, 28);
        assert_eq!(app.max_line, 32);

        // Batch export includes only Review/Completed video jobs with segments.
        let eligible: Vec<&str> = app
            .batch_export_eligible_jobs()
            .into_iter()
            .map(|job| job.id.as_str())
            .collect();
        assert_eq!(eligible, vec!["vid-review", "vid-done"]);

        let _ = app.update(Message::OpenBatchExport);
        match &app.modal {
            Some(Modal::BatchExport { selected_ids }) => {
                assert_eq!(
                    selected_ids,
                    &vec!["vid-review".to_string(), "vid-done".to_string()]
                );
            }
            _ => panic!("expected Modal::BatchExport"),
        }
        let _ = app.update(Message::ToggleBatchExportJob("vid-review".into()));
        match &app.modal {
            Some(Modal::BatchExport { selected_ids }) => {
                assert_eq!(selected_ids, &vec!["vid-done".to_string()]);
            }
            _ => panic!("expected Modal::BatchExport"),
        }
        let _ = app.update(Message::ToggleAllBatchExportJobs);
        match &app.modal {
            Some(Modal::BatchExport { selected_ids }) => {
                assert_eq!(selected_ids.len(), 2);
            }
            _ => panic!("expected Modal::BatchExport"),
        }

        // Single-video export folder selection activates export_active and reports progress.
        let expected_title = app.jobs[0].settings.title.clone();
        app.modal = Some(Modal::Export {
            tab: ExportTab::Video,
            format: ExportFormat::Srt,
            preview: None,
        });
        let _ = app.update(Message::ExportTab(ExportTab::Text));
        assert!(matches!(
            app.modal,
            Some(Modal::Export {
                tab: ExportTab::Text,
                ..
            })
        ));
        let _ = app.update(Message::ExportTab(ExportTab::Video));
        assert!(matches!(
            app.modal,
            Some(Modal::Export {
                tab: ExportTab::Video,
                ..
            })
        ));
        app.selected = Some("vid-review".into());
        let _ = app.update(Message::ExportVideoFolderPicked(Ok(Some(dir.clone()))));
        assert!(app.modal.is_none());
        assert_eq!(app.export_active.as_ref(), Some(&(expected_title, 1, 1)));
        app.export_progress.store(0, Ordering::Relaxed);
        assert_eq!(app.export_overall_percent(), 0);
        app.export_progress.store(500, Ordering::Relaxed);
        assert_eq!(app.export_overall_percent(), 50);
        app.export_progress.store(1000, Ordering::Relaxed);
        assert_eq!(app.export_overall_percent(), 100);

        // Ending playback clears player/loading state and resets to 00:00 so replay reopens cleanly.
        app.position = 42_500;
        app.loading_player = true;
        let _ = app.update(Message::Ended);
        assert_eq!(app.position, 0);
        assert!(!app.loading_player);
        assert!(app.player.is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
