use crate::playback::Player;
use directories::BaseDirs;
use iced::widget::text_editor;
use iced::{event, keyboard, time, window, Event, Size, Subscription, Task};
use localizer_core::demo;
use localizer_core::media::Ffmpeg;
use localizer_core::model::*;
use localizer_core::provider::MockColab;
use localizer_core::Localizer;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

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
    "Nhận dạng tiếng Anh",
    "Dịch sang tiếng Việt",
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
    Profile(Profile),
    Privacy(Privacy),
    Subtitle(Option<String>),
    Scenario(Scenario),
    Minutes(String),
    Budget(String),
    Consent(bool),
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
            || glossary.chars().count() > 4000
            || !(1..=180).contains(&minutes)
            || !(0.0..=100.0).contains(&budget)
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
            DraftField::Profile(value) => self.settings.profile = value,
            DraftField::Privacy(value) => self.settings.privacy = value,
            DraftField::Subtitle(value) => self.settings.subtitle_id = value,
            DraftField::Scenario(value) => self.settings.scenario = value,
            DraftField::Minutes(value) => self.minutes = value,
            DraftField::Budget(value) => self.budget = value,
            DraftField::Consent(value) => self.settings.simulated_consent = value,
        }
    }
}

#[derive(Debug)]
pub enum Modal {
    Import,
    Help,
    Cancel,
    Editor {
        segment: String,
        translation: text_editor::Content,
        reviewed: bool,
    },
    Export {
        format: ExportFormat,
        preview: Option<ExportPreview>,
    },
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
    Boot(Reply<(Vec<Job>, Health)>),
    Go(Page),
    Open(String),
    Search(String),
    ReviewSearch(String),
    Menu,
    Window(window::Id, Size),
    Drop(PathBuf),
    Tick,
    Jobs(Reply<Vec<Job>>),
    Import,
    PickMedia,
    Attach,
    Field(DraftField),
    GlossaryEdit(text_editor::Action),
    Advanced,
    Prepare,
    Back,
    Start,
    Act(Action),
    Changed(Change, Box<Reply<Option<Job>>>),
    Select(String),
    Finding(String),
    Layer(Layer),
    Resolved(bool),
    Play,
    PlayLoaded(String, Reply<Arc<Mutex<Option<Player>>>>),
    Frame,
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
    Format(ExportFormat),
    Preview(ExportFormat, Reply<ExportPreview>),
    SaveExport,
    Saved(Reply<bool>),
    Help,
    Cancel,
    Close,
    Health,
    HealthLoaded(Health),
}

pub struct App {
    service: Option<Arc<Localizer>>,
    pub health: Option<Health>,
    pub jobs: Vec<Job>,
    pub page: Page,
    pub selected: Option<String>,
    pub search: String,
    pub review_search: String,
    pub draft: Option<Draft>,
    pub layer: Layer,
    pub segment: Option<String>,
    pub resolved: bool,
    pub modal: Option<Modal>,
    pub player: Option<Player>,
    pub position: u32,
    pub captions: bool,
    pub fullscreen: bool,
    pub size: Size,
    id: Option<window::Id>,
    pub busy: bool,
    pub loading: bool,
    pub loading_player: bool,
    polling: bool,
    pub nav_open: bool,
    pub notice: Option<(String, bool)>,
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
    pub fn boot() -> (Self, Task<Message>) {
        let service = BaseDirs::new()
            .ok_or("Không tìm thấy thư mục dữ liệu cục bộ.")
            .and_then(|dirs| {
                Localizer::open(
                    dirs.data_local_dir().join("app.framewise.localizer"),
                    Box::<Ffmpeg>::default(),
                    Box::<MockColab>::default(),
                )
                .map(Arc::new)
                .map_err(|error| match error {
                    localizer_core::Error::Unavailable(message) => message,
                    _ => "Không thể mở thư mục hoặc SQLite của Framewise.",
                })
            });
        let (service, notice) = match service {
            Ok(service) => (Some(service), None),
            Err(error) => (None, Some((error.into(), true))),
        };
        let task = service
            .clone()
            .map(|service| {
                background(
                    move || {
                        result(service.seed_demo())?;
                        Ok((result(service.list())?, service.health()))
                    },
                    Message::Boot,
                )
            })
            .unwrap_or_else(Task::none);
        (
            Self {
                loading: service.is_some(),
                service,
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
                fullscreen: false,
                size: Size::new(1440.0, 960.0),
                id: None,
                busy: false,
                loading_player: false,
                polling: false,
                nav_open: false,
            },
            task,
        )
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let ticker = if self.jobs.iter().any(|job| job.status == Status::Running)
            || self.player.as_ref().is_some_and(|player| !player.paused())
        {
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
        background(
            move || result(service.export(&id, format)),
            move |reply| Message::Preview(format, reply),
        )
    }

    fn seek(&mut self, ms: u32) {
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
            Message::Boot(reply) => {
                self.loading = false;
                match reply {
                    Ok((jobs, health)) => {
                        self.jobs = jobs;
                        self.health = Some(health);
                        if let Some(job) = self.jobs.first() {
                            self.pick(job.id.clone());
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
            }
            Message::Go(_) => {}
            Message::Open(id) if !self.busy => {
                self.notice = None;
                self.pick(id);
            }
            Message::Open(_) => {}
            Message::Search(text) => self.search = text,
            Message::ReviewSearch(text) => self.review_search = text,
            Message::Menu => self.nav_open = !self.nav_open,
            Message::Window(id, size) => {
                self.id = Some(id);
                self.size = size;
            }
            Message::Import if !self.busy && self.modal.is_none() => {
                self.notice = None;
                self.modal = Some(Modal::Import);
            }
            Message::Import => {}
            Message::Drop(path)
                if !self.busy && matches!(self.modal, None | Some(Modal::Import)) =>
            {
                if let Some(service) = self.service.clone() {
                    self.modal = Some(Modal::Import);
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
                    return changed(Change::Import, move || {
                        let picked = rfd::FileDialog::new()
                            .add_filter(
                                "Video / Audio",
                                &[
                                    "mp4", "mov", "mkv", "webm", "mp3", "wav", "flac", "m4a",
                                    "aac", "ogg", "opus",
                                ],
                            )
                            .pick_file();
                        picked.map(|path| result(service.import(&path))).transpose()
                    });
                }
            }
            Message::PickMedia => {}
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
            Message::Prepare | Message::Start => {
                let Some((service, id)) = self.service.clone().zip(self.selected.clone()) else {
                    return Task::none();
                };
                let Some(settings) = self.draft.as_ref().and_then(Draft::validated) else {
                    self.error("Kiểm tra tên, giới hạn thời gian và ngân sách.".into());
                    return Task::none();
                };
                let preparing = matches!(message, Message::Prepare);
                let operation = if preparing {
                    Action::Prepare
                } else {
                    Action::Start
                };
                self.busy = true;
                self.notice = None;
                return changed(
                    if preparing {
                        Change::Prepare
                    } else {
                        Change::Action
                    },
                    move || {
                        result(service.settings(&id, settings))?;
                        result(service.action(&id, operation)).map(Some)
                    },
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
            Message::Tick => {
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
                if !self.polling && self.jobs.iter().any(|job| job.status == Status::Running) {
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
                        let was_running =
                            self.job().is_some_and(|job| job.status == Status::Running);
                        for job in jobs {
                            if self
                                .jobs
                                .iter()
                                .find(|current| current.id == job.id)
                                .is_none_or(|current| job.updated_at >= current.updated_at)
                            {
                                self.put(job);
                            }
                        }
                        if was_running && self.page == Page::Detail {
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
                        move |reply| Message::PlayLoaded(target.clone(), reply),
                    );
                }
            }
            Message::PlayLoaded(id, reply) => {
                if self.page == Page::Detail
                    && self.selected.as_deref() == Some(&id)
                    && self.loading_player
                {
                    self.loading_player = false;
                    match reply {
                        Ok(player) => {
                            self.player = player.lock().ok().and_then(|mut player| player.take());
                            self.seek(self.position);
                        }
                        Err(error) => self.error(format!("Không thể phát tệp nguồn. {error}")),
                    }
                }
            }
            Message::Frame => {
                if let Some(player) = self.player.as_ref().filter(|player| !player.paused()) {
                    self.position = player.position().unwrap_or(self.position);
                }
            }
            Message::Ended => {
                if let Some(player) = self.player.as_mut() {
                    let _ = player.set_paused(true);
                    self.seek(0);
                }
            }
            Message::PlaybackError(error) => {
                self.player = None;
                self.error(format!("Lỗi trình phát. {error}"));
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
                    format: ExportFormat::Srt,
                    preview: None,
                });
                return self.preview(ExportFormat::Srt);
            }
            Message::Format(format) => {
                self.modal = Some(Modal::Export {
                    format,
                    preview: None,
                });
                return self.preview(format);
            }
            Message::Preview(format, reply) => {
                if let Some(Modal::Export {
                    format: selected,
                    preview,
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
                    self.busy = true;
                    return background(
                        move || {
                            let Some(folder) = rfd::FileDialog::new().pick_folder() else {
                                return Ok(false);
                            };
                            result(service.save_export(&id, format, &folder))?;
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
            Message::Help => {
                self.notice = None;
                self.modal = Some(Modal::Help);
            }
            Message::Cancel => {
                self.notice = None;
                self.modal = Some(Modal::Cancel);
            }
            Message::Close if !self.busy && self.modal.is_some() => {
                self.modal = None;
                self.notice = None;
            }
            Message::Close if self.fullscreen => return self.update(Message::Fullscreen),
            Message::Close => {
                self.notice = None;
                self.nav_open = false;
            }
            Message::Health => {
                if let Some(service) = self.service.clone() {
                    return Task::perform(async move { service.health() }, Message::HealthLoaded);
                }
            }
            Message::HealthLoaded(health) => self.health = Some(health),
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
}
