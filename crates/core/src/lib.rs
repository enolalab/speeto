pub mod cli;
pub mod colab;
pub mod demo;
pub mod export;
pub mod media;
pub mod model;
pub mod provider;
pub mod secrets;
pub mod tools;
pub mod youtube;

use media::{read_subtitles, validate_media_path, MediaProcessor};
use model::*;
use provider::{Batch, BatchRequest, InferenceProvider, RunId, STEPS};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Unavailable(&'static str),
    #[error("Không thể đọc hoặc ghi tệp cục bộ.")]
    Io(#[from] io::Error),
    #[error("Không thể đọc hoặc ghi cơ sở dữ liệu cục bộ.")]
    Sql(#[from] rusqlite::Error),
    #[error("Dữ liệu không đúng định dạng.")]
    Data(#[from] serde_json::Error),
}

#[derive(Serialize, Deserialize)]
struct Record {
    job: Job,
    cues: Vec<(String, Vec<SubtitleCue>)>,
    recovered: bool,
    #[serde(default)]
    starting: bool,
    #[serde(default)]
    queue_order: Option<u64>,
    #[serde(default)]
    attempt: Option<String>,
    started: Option<u64>,
    elapsed: u64,
    fingerprint: (u64, u64),
}

impl Record {
    fn run_id(&self) -> Result<RunId<'_>> {
        let attempt_id = self
            .attempt
            .as_deref()
            .ok_or(Error::Unavailable("Không tìm thấy mã phiên của tác vụ."))?;
        Ok(RunId {
            job_id: &self.job.id,
            attempt_id,
            scenario: self.job.settings.scenario,
        })
    }
}

pub struct Localizer {
    db: Mutex<Connection>,
    pending_colab_login: Mutex<Option<tools::PendingColabLogin>>,
    advancing: AtomicBool,
    _instance: Option<File>,
    root: PathBuf,
    media: Box<dyn MediaProcessor>,
    provider: Box<dyn InferenceProvider>,
}

struct AdvanceGuard<'a>(&'a AtomicBool);

impl Drop for AdvanceGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn fingerprint(path: &Path) -> Result<(u64, u64)> {
    let metadata = path.metadata()?;
    let modified = metadata
        .modified()?
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64;
    Ok((metadata.len(), modified))
}

fn missing_job() -> Error {
    Error::Invalid("Không tìm thấy tác vụ.".into())
}

impl Localizer {
    pub fn open(
        root: PathBuf,
        media: Box<dyn MediaProcessor>,
        provider: Box<dyn InferenceProvider>,
    ) -> Result<Self> {
        fs::create_dir_all(&root)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
        }
        let instance = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join("instance.lock"))?;
        instance
            .try_lock()
            .map_err(|_| Error::Unavailable("Speeto đang mở trong một phiên khác."))?;
        fs::create_dir_all(root.join("objects"))?;
        let mut db = Connection::open(root.join("state.sqlite3"))?;
        db.execute_batch(
            "PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL; PRAGMA busy_timeout=3000;",
        )?;
        let mut version: u32 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version == 0 {
            let tx = db.transaction()?;
            tx.execute_batch(include_str!("../migrations/001.sql"))?;
            tx.commit()?;
            version = 1;
        }
        if version == 1 {
            let tx = db.transaction()?;
            tx.execute_batch(include_str!("../migrations/002.sql"))?;
            tx.commit()?;
            version = 2;
        }
        if version != 2 {
            return Err(Error::Unavailable("Phiên bản dữ liệu không tương thích."));
        }
        let service = Self {
            db: Mutex::new(db),
            pending_colab_login: Mutex::new(None),
            advancing: AtomicBool::new(false),
            _instance: Some(instance),
            root,
            media,
            provider,
        };
        let prefs = service.prefs();
        service.media.reload(Some(&service.root));
        service.sync_provider_prefs(&prefs);
        service.recover_interrupted()?;
        Ok(service)
    }

    /// Open an existing workspace in read-only mode without taking `instance.lock`
    /// or mutating interrupted jobs. Safe to call while the Speeto desktop app is open.
    pub fn open_readonly(
        root: PathBuf,
        media: Box<dyn MediaProcessor>,
        provider: Box<dyn InferenceProvider>,
    ) -> Result<Self> {
        let db_path = root.join("state.sqlite3");
        if !db_path.is_file() {
            return Self::open(root, media, provider);
        }
        let db = Connection::open_with_flags(
            db_path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        db.execute_batch("PRAGMA busy_timeout=3000;")?;
        let version: u32 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version != 2 {
            return Err(Error::Unavailable("Phiên bản dữ liệu không tương thích."));
        }
        let service = Self {
            db: Mutex::new(db),
            pending_colab_login: Mutex::new(None),
            advancing: AtomicBool::new(false),
            _instance: None,
            root,
            media,
            provider,
        };
        let prefs = service.prefs();
        service.media.reload(Some(&service.root));
        service.sync_provider_prefs(&prefs);
        Ok(service)
    }

    pub fn seed_demo(&self) -> Result<()> {
        let db = self.connection()?;
        let empty: bool = db.query_row("SELECT NOT EXISTS (SELECT 1 FROM jobs)", [], |row| {
            row.get(0)
        })?;
        if !empty {
            return Ok(());
        }
        let mut temporary = tempfile::NamedTempFile::new_in(&self.root)?;
        temporary.write_all(demo::VIDEO)?;
        temporary.as_file().sync_all()?;
        let destination = self.root.join("gravity-of-orbits.webm");
        temporary
            .persist(&destination)
            .map_err(|error| error.error)?;
        let source = destination.canonicalize()?;
        let record = Record {
            job: demo::project(),
            cues: Vec::new(),
            recovered: false,
            starting: false,
            queue_order: None,
            attempt: None,
            started: None,
            elapsed: 0,
            fingerprint: fingerprint(&source)?,
        };
        let source = source
            .to_str()
            .ok_or(Error::Unavailable("Thư mục dữ liệu cần là Unicode hợp lệ."))?;
        db.execute(
            "INSERT INTO jobs VALUES (?1, ?2, ?3)",
            params![record.job.id, source, serde_json::to_string(&record)?],
        )?;
        let no_glossaries: bool =
            db.query_row("SELECT NOT EXISTS (SELECT 1 FROM glossaries)", [], |row| {
                row.get(0)
            })?;
        if no_glossaries {
            let entries = parse_glossary_entries(&demo::project().settings.glossary);
            db.execute(
                "INSERT INTO glossaries (id, name, domain, entries, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    "glossary-demo-orbits",
                    "Cơ học quỹ đạo (Mẫu)",
                    "Vật lý thiên văn",
                    serde_json::to_string(&entries)?,
                    now() as i64,
                ],
            )?;
        }
        Ok(())
    }

    pub fn prefs(&self) -> Prefs {
        let path = self.root.join("prefs.json");
        let mut prefs: Prefs = fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        prefs.pad_pct = prefs.pad_pct.min(30);
        prefs.font_size = prefs.font_size.clamp(12, 36);
        prefs.max_line = prefs.max_line.clamp(16, 60);
        prefs
    }

    pub fn save_prefs(&self, mut prefs: Prefs) -> Result<Prefs> {
        prefs.pad_pct = prefs.pad_pct.min(30);
        prefs.font_size = prefs.font_size.clamp(12, 36);
        prefs.max_line = prefs.max_line.clamp(16, 60);
        let previous = self.prefs();
        let provider_changed = previous.colab_gpu != prefs.colab_gpu
            || previous.llm_model != prefs.llm_model
            || previous.drive_enabled != prefs.drive_enabled
            || previous.drive_folder != prefs.drive_folder;
        let mut temp = tempfile::NamedTempFile::new_in(&self.root)?;
        serde_json::to_writer_pretty(temp.as_file_mut(), &prefs)?;
        temp.as_file().sync_all()?;
        temp.persist(self.root.join("prefs.json"))
            .map_err(|error| error.error)?;
        if provider_changed {
            self.sync_provider_prefs(&prefs);
        }
        Ok(prefs)
    }

    fn sync_provider_prefs(&self, prefs: &Prefs) {
        let gpu = if std::env::var_os("SPEETO_COLAB_GPU").is_some_and(|v| !v.is_empty()) {
            None
        } else {
            Some(prefs.colab_gpu.candidates())
        };
        let llm = if std::env::var_os("SPEETO_LLM_MODEL").is_some_and(|v| !v.is_empty()) {
            None
        } else {
            Some(prefs.llm_model.repo_id().to_string())
        };
        let rclone_config = if prefs.drive_enabled {
            tools::default_rclone_config_path()
                .ok()
                .filter(|path| path.is_file())
        } else {
            None
        };
        self.provider.reload_colab(ColabReload {
            root: Some(self.root.clone()),
            gpu_candidates: gpu,
            llm_model: llm,
            hf_token: colab::resolve_hf_token(),
            drive_enabled: Some(prefs.drive_enabled),
            drive_folder: Some(prefs.drive_folder.clone()),
            rclone_config,
        });
    }

    pub fn health(&self) -> Health {
        let (ffmpeg, ffprobe) = self.media.available();
        Health {
            ffmpeg,
            ffprobe,
            provider: self.provider.name().into(),
            mode: "desktop".into(),
            colab_cli: self.provider.can_toggle_live() || self.provider.is_live(),
            live_provider: self.provider.is_live(),
            yt_dlp: youtube::find_yt_dlp_in(Some(&self.root)).is_some(),
        }
    }

    pub fn tools_status(&self) -> ToolsStatus {
        let prefs = self.prefs();
        tools::inspect_tools(&self.root, &prefs.drive_folder)
    }

    pub fn install_rclone(&self) -> Result<(String, ToolsStatus)> {
        let version = tools::install_or_update_rclone(&self.root)?;
        Ok((version, self.tools_status()))
    }

    pub fn connect_google_drive(&self) -> Result<(Prefs, ToolsStatus)> {
        let mut prefs = self.prefs();
        tools::connect_google_drive(&self.root, &prefs.drive_folder)?;
        prefs.drive_enabled = true;
        let saved = self.save_prefs(prefs)?;
        self.sync_provider_prefs(&saved);
        let status = tools::inspect_tools(&self.root, &saved.drive_folder);
        Ok((saved, status))
    }

    pub fn disconnect_google_drive(&self) -> Result<(Prefs, ToolsStatus)> {
        let mut prefs = self.prefs();
        tools::disconnect_google_drive(&self.root, &prefs.drive_folder)?;
        prefs.drive_enabled = false;
        let saved = self.save_prefs(prefs)?;
        let status = tools::inspect_tools(&self.root, &saved.drive_folder);
        Ok((saved, status))
    }

    pub fn warm_drive_cache(&self) -> Result<ToolsStatus> {
        let prefs = self.prefs();
        let llm_model = prefs.llm_model.repo_id();
        let drive = tools::warm_drive_cache(&self.root, &prefs.drive_folder, llm_model)?;
        let mut status = self.tools_status();
        status.drive = drive;
        Ok(status)
    }

    pub fn install_colab(&self) -> Result<(String, ToolsStatus, Health)> {
        let version = tools::install_or_update_colab(&self.root)?;
        let prefs = self.prefs();
        self.sync_provider_prefs(&prefs);
        let status = self.tools_status();
        let health = self.health();
        Ok((version, status, health))
    }

    pub fn install_yt_dlp(&self) -> Result<(String, ToolsStatus, Health)> {
        let version = tools::install_or_update_yt_dlp(&self.root)?;
        let status = self.tools_status();
        let health = self.health();
        Ok((version, status, health))
    }

    pub fn install_ffmpeg(&self) -> Result<(String, ToolsStatus, Health)> {
        let version = tools::install_or_update_ffmpeg(&self.root)?;
        self.media.reload(Some(&self.root));
        let status = self.tools_status();
        let health = self.health();
        Ok((version, status, health))
    }

    pub fn start_colab_login(&self) -> Result<ColabLoginStart> {
        self.cancel_colab_login();
        let (outcome, pending) = tools::start_colab_login(&self.root)?;
        if let Some(pending) = pending {
            if let Ok(mut guard) = self.pending_colab_login.lock() {
                *guard = Some(pending);
            }
        }
        Ok(outcome)
    }

    pub fn finish_colab_login(&self, code: &str) -> Result<ToolsStatus> {
        let pending = self
            .pending_colab_login
            .lock()
            .map_err(|_| Error::Unavailable("Phiên đăng nhập đang bận."))?
            .take()
            .ok_or_else(|| Error::Invalid("Không có phiên đăng nhập Google đang chờ.".into()))?;
        tools::finish_colab_login(pending, code)?;
        let prefs = self.prefs();
        self.sync_provider_prefs(&prefs);
        Ok(self.tools_status())
    }

    pub fn cancel_colab_login(&self) {
        if let Ok(mut guard) = self.pending_colab_login.lock() {
            guard.take();
        }
    }

    pub fn pending_drive_auth(&self) -> Option<tools::DriveAuthPrompt> {
        tools::pending_drive_auth()
    }

    pub fn confirm_drive_auth(&self) -> bool {
        tools::confirm_drive_auth()
    }

    pub fn cancel_drive_auth(&self) -> bool {
        tools::cancel_drive_auth()
    }

    pub fn logout_colab(&self) -> Result<ToolsStatus> {
        self.cancel_colab_login();
        tools::logout_colab(&self.root)?;
        Ok(self.tools_status())
    }

    pub fn stop_colab_session(&self, name: &str) -> Result<ToolsStatus> {
        tools::stop_colab_session(&self.root, name)?;
        Ok(self.tools_status())
    }

    pub fn save_and_verify_hf_token(&self, token: &str) -> Result<(String, ToolsStatus)> {
        let username = tools::verify_hf_token(token)?;
        tools::save_hf_token(token)?;
        let prefs = self.prefs();
        self.sync_provider_prefs(&prefs);
        let mut status = self.tools_status();
        status.hf.username = Some(username.clone());
        Ok((username, status))
    }

    pub fn verify_saved_hf_token(&self) -> Result<(String, ToolsStatus)> {
        let (token, _) = colab::resolve_hf_token_with_source()
            .ok_or_else(|| Error::Invalid("Chưa có token Hugging Face được lưu.".into()))?;
        let username = tools::verify_hf_token(&token)?;
        let mut status = self.tools_status();
        status.hf.username = Some(username.clone());
        Ok((username, status))
    }

    pub fn clear_hf_token(&self) -> Result<ToolsStatus> {
        tools::clear_hf_token()?;
        let prefs = self.prefs();
        self.sync_provider_prefs(&prefs);
        Ok(self.tools_status())
    }

    pub fn set_live_provider(&self, live: bool) -> Result<Health> {
        let db = self.connection()?;
        if Self::records(&db)?.iter().any(|record| {
            record.job.status == Status::Running
                || matches!(record.job.cleanup, Cleanup::Active | Cleanup::Pending)
        }) {
            return Err(Error::Invalid(
                "Hãy dừng và xác minh các tác vụ đang chạy trước khi đổi chế độ Colab.".into(),
            ));
        }
        if !self.provider.set_live(live) {
            return Err(Error::Unavailable(
                "Không tìm thấy Colab CLI trên máy để bật chế độ GPU thật.",
            ));
        }
        Ok(self.health())
    }

    fn connection(&self) -> Result<MutexGuard<'_, Connection>> {
        self.db
            .lock()
            .map_err(|_| Error::Unavailable("Cơ sở dữ liệu cục bộ đang bận."))
    }

    fn load(db: &Connection, id: &str) -> Result<(PathBuf, Record)> {
        let (source, data): (String, String) = db
            .query_row(
                "SELECT source, record FROM jobs WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or_else(missing_job)?;
        Ok((PathBuf::from(source), serde_json::from_str(&data)?))
    }

    fn records(db: &Connection) -> Result<Vec<Record>> {
        let mut statement = db.prepare("SELECT record FROM jobs")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        rows.map(|row| Ok(serde_json::from_str(&row?)?)).collect()
    }

    fn save(db: &Connection, record: &mut Record) -> Result<()> {
        record.job.updated_at = now();
        db.execute(
            "UPDATE jobs SET record=?2 WHERE id=?1",
            params![record.job.id, serde_json::to_string(record)?],
        )?;
        Ok(())
    }

    fn recover_interrupted(&self) -> Result<()> {
        let db = self.connection()?;
        for mut record in Self::records(&db)? {
            if record.job.status == Status::Running {
                record.starting = false;
                record.job.status = Status::Interrupted;
                record.job.cleanup = Cleanup::Pending;
                record.elapsed += record
                    .job
                    .updated_at
                    .saturating_sub(record.started.take().unwrap_or(record.job.updated_at));
                record.job.message = Some(
                    "Ứng dụng đã đóng khi đang xử lý. Kiểm tra phiên trước khi tiếp tục.".into(),
                );
                Self::save(&db, &mut record)?;
            }
        }
        Ok(())
    }

    pub fn list(&self) -> Result<Vec<Job>> {
        let db = self.connection()?;
        let mut jobs: Vec<Job> = Self::records(&db)?
            .into_iter()
            .map(|record| record.job)
            .collect();
        jobs.sort_by_key(|job| std::cmp::Reverse(job.updated_at));
        Ok(jobs)
    }

    pub fn get(&self, id: &str) -> Result<Job> {
        let db = self.connection()?;
        Ok(Self::load(&db, id)?.1.job)
    }

    pub fn source_path(&self, id: &str) -> Result<PathBuf> {
        let db = self.connection()?;
        let (source, record) = Self::load(&db, id)?;
        Self::check_source(&source, &record)?;
        Ok(source)
    }

    fn check_source(source: &Path, record: &Record) -> Result<()> {
        if source.canonicalize()? != source || fingerprint(source)? != record.fingerprint {
            return Err(Error::Invalid(
                "Tệp nguồn đã thay đổi. Hãy nhập lại media.".into(),
            ));
        }
        Ok(())
    }

    pub fn import(&self, path: &Path) -> Result<Job> {
        let path = validate_media_path(path)?;
        let source = path
            .to_str()
            .ok_or_else(|| Error::Invalid("Đường dẫn tệp cần là Unicode hợp lệ.".into()))?;
        let initial = fingerprint(&path)?;
        let (media, tracks) = self.media.probe(&path)?;
        if fingerprint(&path)? != initial {
            return Err(Error::Invalid("Tệp nguồn thay đổi trong lúc đọc.".into()));
        }
        let (cues, tracks) = tracks
            .into_iter()
            .map(|(track, cues)| ((track.id.clone(), cues), track))
            .unzip();
        let prefs = self.prefs();
        let mut settings = Settings::for_media(&media);
        settings.source_lang = prefs.default_source_lang;
        settings.target_lang = prefs.default_target_lang;
        let record = Record {
            job: Job {
                id: uuid::Uuid::new_v4().to_string(),
                settings,
                media,
                status: Status::Draft,
                cleanup: Cleanup::Idle,
                prepared: false,
                completed_steps: 0,
                updated_at: now(),
                tracks,
                segments: Vec::new(),
                findings: Vec::new(),
                message: None,
                dubbed: false,
            },
            cues,
            recovered: false,
            starting: false,
            queue_order: None,
            attempt: None,
            started: None,
            elapsed: 0,
            fingerprint: initial,
        };
        self.connection()?.execute(
            "INSERT INTO jobs VALUES (?1, ?2, ?3)",
            params![record.job.id, source, serde_json::to_string(&record)?],
        )?;
        Ok(record.job)
    }

    pub fn import_many(&self, paths: &[PathBuf]) -> Result<Vec<Job>> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let mut imported = Vec::with_capacity(paths.len());
        let mut last_error = None;
        for path in paths {
            match self.import(path) {
                Ok(job) => imported.push(job),
                Err(error) => last_error = Some(error),
            }
        }
        if imported.is_empty() {
            if let Some(error) = last_error {
                return Err(error);
            }
        }
        Ok(imported)
    }

    pub fn probe_youtube(&self, url: &str) -> Result<youtube::YoutubePlaylist> {
        youtube::probe_playlist_in(url, Some(&self.root))
    }

    pub fn import_youtube_item(
        &self,
        item: &youtube::YoutubeItem,
        playlist_size: usize,
    ) -> Result<Job> {
        let downloads_dir = self.root.join("downloads");
        let path = youtube::download_video_in(item, &downloads_dir, Some(&self.root))?;
        let job = self.import(&path)?;
        let mut settings = job.settings.clone();
        let clean_title = if playlist_size > 1 {
            format!("{:02} · {}", item.index, item.title)
        } else {
            item.title.clone()
        };
        settings.title = clean_title.chars().take(120).collect();
        self.settings(&job.id, settings)
    }

    pub fn enqueue_batch(&self, ids: &[String], batch: BatchSettings) -> Result<Vec<Job>> {
        if ids.is_empty() {
            return Err(Error::Invalid(
                "Hãy chọn ít nhất 1 video để đưa vào hàng đợi batch.".into(),
            ));
        }
        if !batch.simulated_consent {
            return Err(Error::Invalid(
                "Hãy xác nhận đồng ý trước khi chạy hàng loạt.".into(),
            ));
        }
        if matches!(batch.profile, Profile::LocalOnly)
            || matches!(batch.privacy, Privacy::Restricted)
        {
            return Err(Error::Unavailable(
                "Luồng chỉ chạy local chưa khả dụng cho profile hoặc dữ liệu hạn chế.",
            ));
        }
        if batch.glossary.chars().count() > MAX_GLOSSARY_CHARS
            || !(1..=180).contains(&batch.max_minutes)
            || !(0.0..=100.0).contains(&batch.max_cu)
        {
            return Err(Error::Invalid(
                "Kiểm tra giới hạn thời gian, ngân sách CU và từ điển dùng chung.".into(),
            ));
        }
        let db = self.connection()?;
        let mut next_order = Self::records(&db)?
            .into_iter()
            .filter_map(|record| record.queue_order)
            .max()
            .unwrap_or(0);
        let mut queued = Vec::new();
        for id in ids {
            let Ok((_, mut record)) = Self::load(&db, id) else {
                continue;
            };
            if matches!(
                record.job.status,
                Status::Running | Status::Review | Status::Completed | Status::Cancelling
            ) || matches!(record.job.cleanup, Cleanup::Active | Cleanup::Pending)
            {
                continue;
            }
            next_order += 1;
            record.job.settings.domain = batch.domain.clone();
            record.job.settings.audience = batch.audience.clone();
            if record.job.settings.source_lang != batch.source_lang
                || record.job.settings.target_lang != batch.target_lang
            {
                record.job.completed_steps = 0;
                record.recovered = false;
            }
            record.job.settings.source_lang = batch.source_lang;
            record.job.settings.target_lang = batch.target_lang;
            record.job.settings.profile = batch.profile;
            record.job.settings.privacy = batch.privacy;
            record.job.settings.max_minutes = batch.max_minutes;
            record.job.settings.max_cu = batch.max_cu;
            record.job.settings.glossary = batch.glossary.clone();
            record.job.settings.simulated_consent = true;
            record.job.settings.scenario = batch.scenario;
            record.job.settings.dub_voice = batch.dub_voice;
            record.job.settings.rewrite_enabled = batch.rewrite_enabled;
            record.job.status = Status::Queued;
            record.job.message = Some("Đang chờ lượt trong hàng đợi batch…".into());
            record.queue_order = Some(next_order);
            Self::save(&db, &mut record)?;
            queued.push(record.job);
        }
        if queued.is_empty() {
            return Err(Error::Invalid(
                "Không có video nào đủ điều kiện để đưa vào hàng đợi batch.".into(),
            ));
        }
        Ok(queued)
    }

    pub fn dequeue(&self, id: &str) -> Result<Job> {
        let db = self.connection()?;
        let (_, mut record) = Self::load(&db, id)?;
        if record.job.status != Status::Queued {
            return Err(Error::Invalid(
                "Tác vụ này không nằm trong hàng đợi chờ.".into(),
            ));
        }
        record.queue_order = None;
        record.job.status = if record.job.completed_steps > 0 {
            Status::Paused
        } else {
            Status::Draft
        };
        record.job.message = None;
        Self::save(&db, &mut record)?;
        Ok(record.job)
    }

    pub fn clear_queue(&self) -> Result<usize> {
        let db = self.connection()?;
        let mut count = 0usize;
        for mut record in Self::records(&db)? {
            if record.job.status == Status::Queued {
                record.queue_order = None;
                record.job.status = if record.job.completed_steps > 0 {
                    Status::Paused
                } else {
                    Status::Draft
                };
                record.job.message = None;
                Self::save(&db, &mut record)?;
                count += 1;
            }
        }
        Ok(count)
    }

    pub fn attach_subtitles(&self, id: &str, path: &Path) -> Result<Job> {
        let job = self.get(id)?;
        let (track, cues) = read_subtitles(path, job.media.duration_ms)?;
        let db = self.connection()?;
        let (_, mut record) = Self::load(&db, id)?;
        if record.job.status != Status::Draft {
            return Err(Error::Invalid(
                "Phụ đề nguồn chỉ được đổi trước khi chạy.".into(),
            ));
        }
        record.cues.retain(|(key, _)| key != &track.id);
        record.job.tracks.retain(|existing| existing.id != track.id);
        if record.job.settings.subtitle_id.as_deref() == Some(&track.id) {
            record.job.settings.subtitle_id = None;
            record.job.settings.simulated_consent = false;
        }
        record.cues.push((track.id.clone(), cues));
        record.job.tracks.push(track);
        Self::save(&db, &mut record)?;
        Ok(record.job)
    }

    pub fn settings(&self, id: &str, settings: Settings) -> Result<Job> {
        let db = self.connection()?;
        let (_, mut record) = Self::load(&db, id)?;
        if record.job.status != Status::Draft {
            return Err(Error::Invalid(
                "Thiết lập đã được cố định khi tác vụ bắt đầu.".into(),
            ));
        }
        if settings.title.trim().is_empty()
            || settings.title.chars().count() > 120
            || settings.domain.chars().count() > 100
            || settings.audience.chars().count() > 100
            || settings.glossary.chars().count() > MAX_GLOSSARY_CHARS
            || !(1..=180).contains(&settings.max_minutes)
            || !(0.0..=100.0).contains(&settings.max_cu)
        {
            return Err(Error::Invalid(
                "Kiểm tra tên, thời gian và giới hạn CU.".into(),
            ));
        }
        if settings
            .subtitle_id
            .as_ref()
            .is_some_and(|key| !record.cues.iter().any(|(id, _)| id == key))
        {
            return Err(Error::Invalid("Phụ đề đã chọn không còn khả dụng.".into()));
        }
        record.job.settings = settings;
        Self::save(&db, &mut record)?;
        Ok(record.job)
    }

    pub fn prepare(&self, id: &str) -> Result<Job> {
        let (source, record) = {
            let db = self.connection()?;
            Self::load(&db, id)?
        };
        if record.job.prepared {
            return Ok(record.job);
        }
        if !matches!(record.job.status, Status::Draft | Status::Queued)
            && !(record.job.status == Status::Running && record.starting)
        {
            return Err(Error::Invalid("Tác vụ không ở bước chuẩn bị.".into()));
        }
        Self::check_source(&source, &record)?;
        let temp = tempfile::NamedTempFile::new_in(&self.root)?;
        self.media.extract_audio(&source, temp.path())?;
        Self::check_source(&source, &record)?;
        let mut audio = File::open(temp.path())?;
        let bytes = audio.metadata()?.len();
        if bytes == 0 || bytes > 400 * 1024 * 1024 {
            return Err(Error::Invalid(
                "Âm thanh trích xuất không hợp lệ hoặc vượt quá 400 MiB.".into(),
            ));
        }
        let mut hash = blake3::Hasher::new();
        io::copy(&mut audio, &mut hash)?;
        drop(audio);
        let digest = hash.finalize().to_hex().to_string();
        temp.as_file().sync_all()?;
        let object = self.root.join("objects").join(&digest);
        if let Err(error) = temp.persist_noclobber(&object) {
            if error.error.kind() != io::ErrorKind::AlreadyExists {
                return Err(error.error.into());
            }
            let mut existing = blake3::Hasher::new();
            io::copy(&mut File::open(&object)?, &mut existing)?;
            if existing.finalize() != hash.finalize() {
                return Err(Error::Invalid("Kho âm thanh cục bộ bị thay đổi.".into()));
            }
        }
        let mut db = self.connection()?;
        let tx = db.transaction()?;
        let (_, mut current) = Self::load(&tx, id)?;
        if current.job.prepared {
            return Ok(current.job);
        }
        tx.execute(
            "INSERT OR IGNORE INTO artifacts VALUES (?1, ?2, 'audioFlac')",
            params![digest, bytes],
        )?;
        tx.execute(
            "INSERT INTO job_artifacts VALUES (?1, ?2, 'audioFlac')",
            params![id, digest],
        )?;
        current.job.prepared = true;
        Self::save(&tx, &mut current)?;
        tx.commit()?;
        Ok(current.job)
    }

    fn audio_artifact(&self, db: &Connection, id: &str) -> Result<PathBuf> {
        let (digest, bytes): (String, u64) = db.query_row(
            "SELECT a.digest, a.bytes FROM artifacts a JOIN job_artifacts ja ON a.digest = ja.digest WHERE ja.job_id = ?1 AND ja.kind = 'audioFlac'",
            [id], |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        blake3::Hash::from_hex(&digest)
            .map_err(|_| Error::Unavailable("Mã âm thanh cục bộ không hợp lệ."))?;
        let path = self.root.join("objects").join(digest);
        let metadata = path.symlink_metadata()?;
        if !metadata.file_type().is_file() || metadata.len() != bytes {
            return Err(Error::Unavailable(
                "Tệp âm thanh cục bộ không còn nguyên vẹn.",
            ));
        }
        Ok(path)
    }

    fn dub_artifact(&self, id: &str) -> Result<PathBuf> {
        let db = self.connection()?;
        let (digest, bytes): (String, u64) = db.query_row(
            "SELECT a.digest, a.bytes FROM artifacts a JOIN job_artifacts ja ON a.digest = ja.digest WHERE ja.job_id = ?1 AND ja.kind = 'dubFlac'",
            [id], |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        blake3::Hash::from_hex(&digest)
            .map_err(|_| Error::Unavailable("Mã giọng lồng cục bộ không hợp lệ."))?;
        let path = self.root.join("objects").join(digest);
        let metadata = path.symlink_metadata()?;
        if !metadata.file_type().is_file() || metadata.len() != bytes {
            return Err(Error::Unavailable(
                "Tệp giọng lồng cục bộ không còn nguyên vẹn.",
            ));
        }
        Ok(path)
    }

    fn store_dub(&self, db: &Connection, id: &str, path: &Path) -> Result<()> {
        let bytes = fs::read(path)?;
        if bytes.is_empty() || bytes.len() > 600 * 1024 * 1024 {
            return Err(Error::Invalid("Track giọng lồng không hợp lệ.".into()));
        }
        let mut hash = blake3::Hasher::new();
        hash.update(&bytes);
        let digest = hash.finalize().to_hex().to_string();
        let object = self.root.join("objects").join(&digest);
        if !object.is_file() {
            fs::write(&object, &bytes)?;
        }
        db.execute(
            "INSERT OR IGNORE INTO artifacts VALUES (?1, ?2, 'dubFlac')",
            params![digest, bytes.len() as u64],
        )?;
        db.execute(
            "INSERT OR REPLACE INTO job_artifacts VALUES (?1, ?2, 'dubFlac')",
            params![id, digest],
        )?;
        Ok(())
    }

    fn stop_run(&self, job_id: &str, attempt_id: &str, scenario: Scenario) -> Cleanup {
        if self
            .provider
            .stop(RunId {
                job_id,
                attempt_id,
                scenario,
            })
            .unwrap_or(false)
        {
            Cleanup::Stopped
        } else {
            Cleanup::Pending
        }
    }

    fn take_elapsed(record: &mut Record) {
        if let Some(start) = record.started.take() {
            record.elapsed += now().saturating_sub(start);
        }
    }

    fn can_run(db: &Connection, record: &Record) -> Result<()> {
        let settings = &record.job.settings;
        if !record.job.prepared || !settings.simulated_consent {
            return Err(Error::Invalid(
                "Hãy trích âm thanh và xác nhận cấu hình trước khi chạy.".into(),
            ));
        }
        if matches!(settings.profile, Profile::LocalOnly)
            || matches!(settings.privacy, Privacy::Restricted)
        {
            return Err(Error::Unavailable(
                "Luồng chỉ chạy local chưa khả dụng cho profile hoặc dữ liệu này.",
            ));
        }
        if settings.dub_voice && !matches!(settings.target_lang, Language::Vi | Language::En) {
            return Err(Error::Invalid(
                "Lồng giọng hiện chỉ hỗ trợ video dịch sang tiếng Việt hoặc tiếng Anh.".into(),
            ));
        }
        if record.elapsed >= u64::from(settings.max_minutes) * 60_000 {
            return Err(Error::Invalid(
                "Đã hết giới hạn thời gian được duyệt.".into(),
            ));
        }
        if Self::records(db)?.iter().any(|other| {
            other.job.id != record.job.id
                && matches!(other.job.cleanup, Cleanup::Active | Cleanup::Pending)
        }) {
            return Err(Error::Invalid(
                "Chờ tác vụ đang chạy hoặc xác minh phiên trước khi tiếp tục.".into(),
            ));
        }
        Ok(())
    }

    pub fn action(&self, id: &str, action: Action) -> Result<Job> {
        if action == Action::Prepare {
            return self.prepare(id);
        }

        enum PendingOp {
            Start {
                attempt_id: String,
                scenario: Scenario,
            },
            Pause {
                attempt_id: Option<String>,
                scenario: Scenario,
            },
            Cancel {
                attempt_id: Option<String>,
                scenario: Scenario,
                was_active: bool,
                was_pending: bool,
            },
            Reconcile {
                attempt_id: String,
                scenario: Scenario,
            },
        }

        let pending = {
            let db = self.connection()?;
            let (_, mut record) = Self::load(&db, id)?;
            let status = record.job.status;
            match action {
                Action::Start | Action::Resume
                    if (action == Action::Start && status == Status::Draft)
                        || (action == Action::Resume
                            && matches!(
                                status,
                                Status::Paused | Status::Interrupted | Status::Failed
                            )
                            && record.job.cleanup != Cleanup::Pending) =>
                {
                    Self::can_run(&db, &record)?;
                    self.audio_artifact(&db, id)?;
                    let attempt_id = uuid::Uuid::new_v4().to_string();
                    let scenario = record.job.settings.scenario;
                    record.attempt = Some(attempt_id.clone());
                    record.starting = true;
                    record.job.status = Status::Running;
                    record.job.cleanup = Cleanup::Active;
                    record.job.message = self
                        .provider
                        .is_live()
                        .then(|| "Đang kết nối phiên Google Colab GPU…".into());
                    record.started = Some(now());
                    Self::save(&db, &mut record)?;
                    PendingOp::Start {
                        attempt_id,
                        scenario,
                    }
                }
                Action::Pause if status == Status::Running => {
                    Self::take_elapsed(&mut record);
                    record.starting = false;
                    record.job.status = Status::Paused;
                    record.job.cleanup = Cleanup::Pending;
                    record.job.message = Some("Đang tạm dừng phiên xử lý…".into());
                    let attempt_id = record.attempt.clone();
                    let scenario = record.job.settings.scenario;
                    Self::save(&db, &mut record)?;
                    PendingOp::Pause {
                        attempt_id,
                        scenario,
                    }
                }
                Action::Cancel
                    if matches!(
                        status,
                        Status::Draft | Status::Running | Status::Paused | Status::Interrupted
                    ) =>
                {
                    Self::take_elapsed(&mut record);
                    record.starting = false;
                    let was_active = record.job.cleanup == Cleanup::Active;
                    let was_pending = record.job.cleanup == Cleanup::Pending;
                    let attempt_id = record.attempt.clone();
                    let scenario = record.job.settings.scenario;
                    if !was_active && !was_pending {
                        record.job.status = Status::Cancelled;
                        record.job.cleanup = Cleanup::Stopped;
                        record.job.message = Some("Tác vụ đã dừng.".into());
                        Self::save(&db, &mut record)?;
                        return Ok(record.job);
                    }
                    record.job.status = Status::Cancelling;
                    record.job.cleanup = Cleanup::Pending;
                    record.job.message = Some("Đang xác minh Colab đã dừng.".into());
                    Self::save(&db, &mut record)?;
                    PendingOp::Cancel {
                        attempt_id,
                        scenario,
                        was_active,
                        was_pending,
                    }
                }
                Action::Reconcile if record.job.cleanup == Cleanup::Pending => {
                    let run = record.run_id()?;
                    PendingOp::Reconcile {
                        attempt_id: run.attempt_id.to_string(),
                        scenario: run.scenario,
                    }
                }
                Action::Approve
                    if status == Status::Review && export::count_warnings(&record.job) == 0 =>
                {
                    record.job.status = Status::Completed;
                    Self::save(&db, &mut record)?;
                    return Ok(record.job);
                }
                _ => {
                    return Err(Error::Invalid(
                        "Hành động chưa khả dụng ở trạng thái này.".into(),
                    ))
                }
            }
        };

        // Run slow provider I/O without holding the SQLite mutex so the UI stays fully responsive.
        match pending {
            PendingOp::Start {
                attempt_id,
                scenario,
            } => {
                let start_result = self.provider.start(RunId {
                    job_id: id,
                    attempt_id: &attempt_id,
                    scenario,
                });
                let cancelled_in_flight = {
                    let db = self.connection()?;
                    let (_, mut record) = Self::load(&db, id)?;
                    if record.job.status != Status::Running
                        || record.attempt.as_deref() != Some(attempt_id.as_str())
                    {
                        true
                    } else {
                        record.starting = false;
                        match start_result {
                            Ok(()) => {
                                record.job.message = None;
                            }
                            Err(error) => {
                                Self::take_elapsed(&mut record);
                                record.job.status = Status::Failed;
                                record.job.cleanup = Cleanup::Pending;
                                let detail = error.to_string();
                                let message = if detail.trim().is_empty() {
                                    "Không thể bắt đầu phiên. Hãy xác minh phiên trước khi thử lại."
                                        .to_string()
                                } else {
                                    format!(
                                        "Không thể bắt đầu phiên: {detail} Hãy xác minh phiên trước khi thử lại."
                                    )
                                };
                                record.job.message = Some(message);
                            }
                        }
                        Self::save(&db, &mut record)?;
                        return Ok(record.job);
                    }
                };
                if cancelled_in_flight && start_result.is_ok() {
                    let _ = self.stop_run(id, &attempt_id, scenario);
                }
                self.get(id)
            }
            PendingOp::Pause {
                attempt_id,
                scenario,
            } => {
                let cleanup = attempt_id
                    .as_deref()
                    .map(|attempt| self.stop_run(id, attempt, scenario))
                    .unwrap_or(Cleanup::Pending);
                let db = self.connection()?;
                let (_, mut record) = Self::load(&db, id)?;
                if record.job.status == Status::Paused {
                    record.job.cleanup = cleanup;
                    record.job.message = Some("Tiến độ đã lưu trên máy.".into());
                    Self::save(&db, &mut record)?;
                }
                Ok(record.job)
            }
            PendingOp::Cancel {
                attempt_id,
                scenario,
                was_active,
                was_pending,
            } => {
                let confirmed = if was_pending {
                    false
                } else if was_active {
                    attempt_id.as_deref().is_some_and(|attempt| {
                        self.stop_run(id, attempt, scenario) == Cleanup::Stopped
                    })
                } else {
                    true
                };
                let db = self.connection()?;
                let (_, mut record) = Self::load(&db, id)?;
                record.job.status = if confirmed {
                    Status::Cancelled
                } else {
                    Status::Cancelling
                };
                record.job.cleanup = if confirmed {
                    Cleanup::Stopped
                } else {
                    Cleanup::Pending
                };
                record.job.message = Some(
                    if confirmed {
                        "Tác vụ đã dừng."
                    } else {
                        "Đang xác minh Colab đã dừng."
                    }
                    .into(),
                );
                Self::save(&db, &mut record)?;
                Ok(record.job)
            }
            PendingOp::Reconcile {
                attempt_id,
                scenario,
            } => {
                let confirmed = self.provider.reconcile(RunId {
                    job_id: id,
                    attempt_id: &attempt_id,
                    scenario,
                })?;
                let db = self.connection()?;
                let (_, mut record) = Self::load(&db, id)?;
                if confirmed && record.job.cleanup == Cleanup::Pending {
                    record.job.cleanup = Cleanup::Stopped;
                    if record.job.status == Status::Cancelling {
                        record.job.status = Status::Cancelled;
                        record.job.message = Some("Đã xác nhận phiên đã dừng.".into());
                    } else if record.job.status != Status::Failed
                        || record
                            .job
                            .message
                            .as_deref()
                            .is_none_or(|message| message.trim().is_empty())
                    {
                        record.job.message = Some("Đã xác nhận phiên đã dừng.".into());
                    }
                    Self::save(&db, &mut record)?;
                }
                Ok(record.job)
            }
        }
    }

    pub fn advance(&self) -> Result<()> {
        if self
            .advancing
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Ok(());
        }
        let _guard = AdvanceGuard(&self.advancing);

        struct Candidate {
            job_id: String,
            attempt_id: Option<String>,
            scenario: Scenario,
            expired: bool,
            audio: Result<PathBuf>,
            checkpoint: usize,
            duration_ms: u64,
            settings: Settings,
            source: Vec<SubtitleCue>,
            recovered: bool,
        }

        let live_provider = self.provider.is_live();
        let (candidates, has_more_queued, mut next_unprepared_queued): (
            Vec<Candidate>,
            bool,
            Option<String>,
        ) = {
            let db = self.connection()?;
            let records = Self::records(&db)?;
            let mut list = Vec::new();
            let mut queued_unprepared: Vec<(u64, u64, String)> = Vec::new();
            let mut queued_count = 0usize;
            for record in records {
                if record.job.status == Status::Queued {
                    queued_count += 1;
                    if !record.job.prepared {
                        queued_unprepared.push((
                            record.queue_order.unwrap_or(u64::MAX),
                            record.job.updated_at,
                            record.job.id,
                        ));
                    }
                    continue;
                }
                let throttled =
                    !live_provider && now().saturating_sub(record.job.updated_at) < 1450;
                if record.job.status != Status::Running || record.starting || throttled {
                    continue;
                }
                let elapsed = record.elapsed
                    + now().saturating_sub(record.started.unwrap_or(record.job.updated_at));
                let expired = elapsed >= u64::from(record.job.settings.max_minutes) * 60_000;
                let source = record
                    .cues
                    .iter()
                    .find(|(key, _)| Some(key) == record.job.settings.subtitle_id.as_ref())
                    .map(|(_, cues)| cues.clone())
                    .unwrap_or_default();
                let audio = if expired {
                    Ok(PathBuf::new())
                } else {
                    self.audio_artifact(&db, &record.job.id)
                };
                list.push(Candidate {
                    job_id: record.job.id,
                    attempt_id: record.attempt,
                    scenario: record.job.settings.scenario,
                    expired,
                    audio,
                    checkpoint: record.job.completed_steps,
                    duration_ms: record.job.media.duration_ms,
                    settings: record.job.settings,
                    source,
                    recovered: record.recovered,
                });
            }
            queued_unprepared.sort_by_key(|(order, updated, _)| (*order, *updated));
            let next_unprepared = queued_unprepared.into_iter().next().map(|(_, _, id)| id);
            (list, queued_count > 0, next_unprepared)
        };

        let mut reusable_attempt: Option<(String, Scenario)> = None;

        for candidate in candidates {
            if candidate.expired {
                let cleanup = candidate
                    .attempt_id
                    .as_deref()
                    .map(|attempt| self.stop_run(&candidate.job_id, attempt, candidate.scenario))
                    .unwrap_or(Cleanup::Pending);
                let db = self.connection()?;
                let (_, mut record) = Self::load(&db, &candidate.job_id)?;
                if record.job.status == Status::Running && record.attempt == candidate.attempt_id {
                    Self::take_elapsed(&mut record);
                    record.job.status = Status::Paused;
                    record.job.cleanup = cleanup;
                    record.job.message =
                        Some("Đã đạt giới hạn thời gian. Checkpoint đã lưu.".into());
                    Self::save(&db, &mut record)?;
                }
                continue;
            }

            let run_next_batch = || match (&candidate.audio, candidate.attempt_id.as_deref()) {
                (Ok(audio), Some(attempt_id)) => self.provider.next_batch(BatchRequest {
                    run: RunId {
                        job_id: &candidate.job_id,
                        attempt_id,
                        scenario: candidate.scenario,
                    },
                    audio_artifact: audio,
                    checkpoint: candidate.checkpoint,
                    duration_ms: candidate.duration_ms,
                    settings: &candidate.settings,
                    source: &candidate.source,
                    recovered: candidate.recovered,
                    has_more_queued,
                }),
                (Err(error), _) => Err(Error::Invalid(error.to_string())),
                (_, None) => Err(Error::Unavailable("Không tìm thấy mã phiên của tác vụ.")),
            };

            let outcome = if live_provider && candidate.scenario == Scenario::Normal {
                if let Some(next_id) = next_unprepared_queued.take() {
                    std::thread::scope(|scope| {
                        let pre_handle = scope.spawn(|| {
                            let _ = self.prepare(&next_id);
                        });
                        let res = run_next_batch();
                        let _ = pre_handle.join();
                        res
                    })
                } else {
                    run_next_batch()
                }
            } else {
                run_next_batch()
            };

            let keep_session_for_batch = if matches!(outcome, Ok(Batch::Review { .. }))
                && reusable_attempt.is_none()
                && candidate.scenario == Scenario::Normal
                && candidate.attempt_id.is_some()
            {
                let db = self.connection()?;
                let records = Self::records(&db)?;
                let still_running = records.iter().any(|r| {
                    r.job.id == candidate.job_id
                        && r.job.status == Status::Running
                        && r.attempt == candidate.attempt_id
                });
                let has_queued = records
                    .iter()
                    .any(|r| r.job.id != candidate.job_id && r.job.status == Status::Queued);
                let other_busy = records.iter().any(|r| {
                    r.job.id != candidate.job_id
                        && (r.job.status == Status::Running
                            || r.starting
                            || matches!(r.job.cleanup, Cleanup::Active | Cleanup::Pending))
                });
                still_running && has_queued && !other_busy
            } else {
                false
            };

            let review_cleanup = if matches!(outcome, Ok(Batch::Review { .. })) {
                if keep_session_for_batch {
                    Some(Cleanup::Stopped)
                } else {
                    Some(
                        candidate
                            .attempt_id
                            .as_deref()
                            .map(|attempt| {
                                self.stop_run(&candidate.job_id, attempt, candidate.scenario)
                            })
                            .unwrap_or(Cleanup::Pending),
                    )
                }
            } else {
                None
            };

            let db = self.connection()?;
            let (_, mut record) = Self::load(&db, &candidate.job_id)?;
            if record.job.status != Status::Running || record.attempt != candidate.attempt_id {
                drop(db);
                if keep_session_for_batch {
                    if let Some(attempt) = candidate.attempt_id.as_deref() {
                        let _ = self.stop_run(&candidate.job_id, attempt, candidate.scenario);
                    }
                }
                continue;
            }
            match outcome {
                Ok(Batch::Checkpoint) => record.job.completed_steps += 1,
                Ok(Batch::Disconnected { stopped }) => {
                    Self::take_elapsed(&mut record);
                    record.recovered = true;
                    record.job.status = Status::Interrupted;
                    record.job.cleanup = if stopped {
                        Cleanup::Stopped
                    } else {
                        Cleanup::Pending
                    };
                    record.job.message = Some(
                        if stopped {
                            "Mất kết nối mô phỏng. Có thể tiếp tục từ checkpoint đã lưu."
                        } else {
                            "Mất kết nối. Xác minh phiên trước khi tiếp tục."
                        }
                        .into(),
                    );
                }
                Ok(Batch::Review {
                    segments,
                    findings,
                    dub_audio,
                }) => {
                    Self::take_elapsed(&mut record);
                    record.job.completed_steps = STEPS;
                    record.job.segments = segments;
                    record.job.findings = findings;
                    record.job.status = Status::Review;
                    record.job.cleanup = review_cleanup.unwrap_or(Cleanup::Pending);
                    if keep_session_for_batch {
                        if let Some(attempt_id) = candidate.attempt_id.clone() {
                            reusable_attempt = Some((attempt_id, candidate.scenario));
                        }
                    }
                    if let Some(path) = dub_audio {
                        self.store_dub(&db, &record.job.id, &path)?;
                        record.job.dubbed = true;
                    } else if record.job.settings.dub_voice && !self.provider.is_live() {
                        let silence = crate::media::silent_wav_bytes(record.job.media.duration_ms);
                        let temp = tempfile::NamedTempFile::new_in(&self.root)?;
                        fs::write(temp.path(), &silence)?;
                        self.store_dub(&db, &record.job.id, temp.path())?;
                        record.job.dubbed = true;
                    }
                }
                Err(error) => {
                    let failure_cleanup = if candidate.scenario == Scenario::Normal {
                        let should_isolate = candidate.attempt_id.is_some()
                            && Self::records(&db).is_ok_and(|records| {
                                records.iter().any(|r| {
                                    r.job.id != candidate.job_id && r.job.status == Status::Queued
                                })
                            });
                        if should_isolate {
                            drop(db);
                            let cleanup = candidate
                                .attempt_id
                                .as_deref()
                                .map(|attempt| {
                                    self.stop_run(&candidate.job_id, attempt, candidate.scenario)
                                })
                                .unwrap_or(Cleanup::Pending);
                            let db = self.connection()?;
                            let (_, mut record) = Self::load(&db, &candidate.job_id)?;
                            if record.job.status == Status::Running
                                && record.attempt == candidate.attempt_id
                            {
                                Self::take_elapsed(&mut record);
                                record.job.status = Status::Failed;
                                record.job.cleanup = cleanup;
                                let detail = error.to_string();
                                let message = if detail.trim().is_empty() {
                                    "Provider trả về lỗi. Đã dừng phiên và tiếp tục video kế tiếp trong batch.".to_string()
                                } else {
                                    format!("Provider trả về lỗi: {detail} Đã tiếp tục video kế tiếp trong batch.")
                                };
                                record.job.message = Some(message);
                                Self::save(&db, &mut record)?;
                            }
                            continue;
                        }
                        Cleanup::Pending
                    } else {
                        Cleanup::Pending
                    };
                    Self::take_elapsed(&mut record);
                    record.job.status = Status::Failed;
                    record.job.cleanup = failure_cleanup;
                    let detail = error.to_string();
                    let message = if detail.trim().is_empty() {
                        "Provider trả về lỗi. Tiến độ trước đó đã được giữ lại.".to_string()
                    } else {
                        format!("Provider trả về lỗi: {detail} Tiến độ trước đó đã được giữ lại.")
                    };
                    record.job.message = Some(message);
                }
            }
            Self::save(&db, &mut record)?;
        }

        self.start_next_queued(reusable_attempt)?;
        Ok(())
    }

    fn start_next_queued(&self, mut reusable_attempt: Option<(String, Scenario)>) -> Result<()> {
        struct NextQueued {
            job_id: String,
            attempt_id: String,
            scenario: Scenario,
            needs_prepare: bool,
            reused_session: bool,
        }

        let (next, unused_attempt): (Option<NextQueued>, Option<(String, Scenario)>) = {
            let db = self.connection()?;
            let records = Self::records(&db)?;
            let busy = records.iter().any(|record| {
                record.job.status == Status::Running
                    || record.starting
                    || matches!(record.job.cleanup, Cleanup::Active | Cleanup::Pending)
            });
            if busy {
                (None, reusable_attempt.take())
            } else {
                let mut queued: Vec<Record> = records
                    .into_iter()
                    .filter(|record| record.job.status == Status::Queued)
                    .collect();
                queued.sort_by_key(|record| {
                    (
                        record.queue_order.unwrap_or(u64::MAX),
                        record.job.updated_at,
                    )
                });
                if let Some(mut record) = queued.into_iter().next() {
                    let scenario = record.job.settings.scenario;
                    let (attempt_id, reused_session, unused) = if scenario == Scenario::Normal {
                        if let Some((reused_id, _)) = reusable_attempt.take() {
                            (reused_id, true, None)
                        } else {
                            (uuid::Uuid::new_v4().to_string(), false, None)
                        }
                    } else {
                        (
                            uuid::Uuid::new_v4().to_string(),
                            false,
                            reusable_attempt.take(),
                        )
                    };
                    let needs_prepare = !record.job.prepared;
                    record.starting = true;
                    record.queue_order = None;
                    record.attempt = Some(attempt_id.clone());
                    record.job.status = Status::Running;
                    record.job.cleanup = Cleanup::Active;
                    record.job.message = Some(
                        if self.provider.is_live() {
                            if reused_session {
                                "Đang trích âm thanh & tái sử dụng phiên Google Colab GPU cho video tiếp theo…"
                            } else {
                                "Đang trích âm thanh & khởi tạo Google Colab GPU cho video trong batch…"
                            }
                        } else {
                            "Đang khởi chạy video tiếp theo trong hàng đợi batch…"
                        }
                        .into(),
                    );
                    Self::save(&db, &mut record)?;
                    (
                        Some(NextQueued {
                            job_id: record.job.id,
                            attempt_id,
                            scenario,
                            needs_prepare,
                            reused_session,
                        }),
                        unused,
                    )
                } else {
                    (None, reusable_attempt.take())
                }
            }
        };

        if let Some((attempt_id, scenario)) = unused_attempt {
            let _ = self.stop_run("batch-handoff", &attempt_id, scenario);
        }

        let Some(next) = next else {
            return Ok(());
        };

        let prepare_result = if next.needs_prepare {
            self.prepare(&next.job_id).map(|_| ())
        } else {
            Ok(())
        };

        let start_result = prepare_result.and_then(|()| {
            self.provider.start(RunId {
                job_id: &next.job_id,
                attempt_id: &next.attempt_id,
                scenario: next.scenario,
            })
        });

        let failure_cleanup = if start_result.is_err() && next.reused_session {
            Some(self.stop_run(&next.job_id, &next.attempt_id, next.scenario))
        } else {
            None
        };

        let db = self.connection()?;
        let (_, mut record) = Self::load(&db, &next.job_id)?;
        record.starting = false;
        if record.job.status != Status::Running
            || record.attempt.as_deref() != Some(next.attempt_id.as_str())
        {
            Self::save(&db, &mut record)?;
            if start_result.is_ok() {
                drop(db);
                let _ = self.stop_run(&next.job_id, &next.attempt_id, next.scenario);
            }
            return Ok(());
        }
        match start_result {
            Ok(()) => {
                record.started = Some(now());
                record.job.message = None;
                Self::save(&db, &mut record)?;
            }
            Err(error) => {
                record.attempt = None;
                record.started = None;
                record.job.status = Status::Failed;
                record.job.cleanup = failure_cleanup.unwrap_or(Cleanup::Idle);
                record.job.message = Some(format!("Không thể khởi chạy trong batch: {error}"));
                Self::save(&db, &mut record)?;
            }
        }
        Ok(())
    }

    pub fn edit(&self, id: &str, segment_id: &str, text: String, reviewed: bool) -> Result<Job> {
        let normalized = text.trim();
        if normalized.is_empty() || normalized.chars().count() > 6000 {
            return Err(Error::Invalid(
                "Bản dịch cần có từ 1 đến 6.000 ký tự.".into(),
            ));
        }
        let db = self.connection()?;
        let (_, mut record) = Self::load(&db, id)?;
        if !matches!(record.job.status, Status::Review | Status::Completed) {
            return Err(Error::Invalid("Tác vụ chưa sẵn sàng để rà soát.".into()));
        }
        let segment = record
            .job
            .segments
            .iter_mut()
            .find(|segment| segment.id == segment_id)
            .ok_or_else(|| Error::Invalid("Không tìm thấy đoạn phụ đề.".into()))?;
        segment.edited_translation =
            (normalized != segment.translation).then(|| normalized.to_string());
        segment.reviewed = reviewed;
        if !reviewed {
            record.job.status = Status::Review;
        }
        Self::save(&db, &mut record)?;
        Ok(record.job)
    }

    pub fn export(&self, id: &str, format: ExportFormat) -> Result<ExportPreview> {
        let job = self.get(id)?;
        let max_line = job.settings.target_lang.max_line_chars();
        export::preview(&job, format, max_line)
    }

    pub fn export_with_max(
        &self,
        id: &str,
        format: ExportFormat,
        max_line: usize,
    ) -> Result<ExportPreview> {
        export::preview(&self.get(id)?, format, max_line)
    }

    pub fn export_video(
        &self,
        id: &str,
        directory: &Path,
        pad_fraction: f64,
        font_size: u32,
        max_line: usize,
    ) -> Result<PathBuf> {
        self.export_video_with_progress(id, directory, pad_fraction, font_size, max_line, None)
    }

    pub fn export_video_with_progress(
        &self,
        id: &str,
        directory: &Path,
        pad_fraction: f64,
        font_size: u32,
        max_line: usize,
        progress: Option<std::sync::Arc<std::sync::atomic::AtomicU32>>,
    ) -> Result<PathBuf> {
        let job = self.get(id)?;
        if !matches!(job.status, Status::Review | Status::Completed) || job.segments.is_empty() {
            return Err(Error::Invalid("Cần xử lý video trước khi xuất.".into()));
        }
        if !job.media.video {
            return Err(Error::Invalid(
                "Chỉ xuất video ghép phụ đề cho dự án có hình ảnh.".into(),
            ));
        }
        let source = self.source_path(id)?;
        let stem: String = job
            .settings
            .title
            .chars()
            .take(75)
            .map(|c| {
                if c.is_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        let stem = stem.trim_matches('-');
        let stem = if stem.is_empty() { "bai-giang" } else { stem };
        let filename = format!(
            "speeto-{stem}.{}.mp4",
            job.settings.target_lang.file_suffix()
        );
        let directory = directory.canonicalize()?;
        if !directory.is_dir() {
            return Err(Error::Invalid("Chọn một thư mục xuất hợp lệ.".into()));
        }
        let destination = directory.join(filename);
        if destination.exists() {
            return Err(Error::Invalid(
                "Tên tệp đã tồn tại. Chọn thư mục khác để giữ tệp hiện có.".into(),
            ));
        }
        let dub = if job.dubbed {
            Some(self.dub_artifact(id)?)
        } else {
            None
        };
        export::render_burned_video_with_progress(
            Some(&self.root),
            &source,
            &export::srt_content(&job, max_line),
            &destination,
            pad_fraction,
            font_size,
            dub.as_deref(),
            job.media.duration_ms,
            progress,
        )?;
        Ok(destination)
    }

    pub fn save_export(&self, id: &str, format: ExportFormat, directory: &Path) -> Result<()> {
        let job = self.get(id)?;
        self.save_export_with_max(
            &job.id.clone(),
            format,
            directory,
            job.settings.target_lang.max_line_chars(),
        )
    }

    pub fn save_export_with_max(
        &self,
        id: &str,
        format: ExportFormat,
        directory: &Path,
        max_line: usize,
    ) -> Result<()> {
        let result = self.export_with_max(id, format, max_line)?;
        let directory = directory.canonicalize()?;
        if !directory.is_dir() {
            return Err(Error::Invalid("Chọn một thư mục xuất hợp lệ.".into()));
        }
        let destination = directory.join(result.filename);
        if destination.exists() {
            return Err(Error::Invalid(
                "Tên tệp đã tồn tại. Chọn thư mục khác để giữ tệp hiện có.".into(),
            ));
        }
        let mut temp = tempfile::NamedTempFile::new_in(&directory)?;
        temp.write_all(result.content.as_bytes())?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(destination).map_err(|error| {
            if error.error.kind() == io::ErrorKind::AlreadyExists {
                Error::Invalid("Tên tệp đã tồn tại. Chọn thư mục khác để giữ tệp hiện có.".into())
            } else {
                error.error.into()
            }
        })?;
        Ok(())
    }

    fn validate_glossary(
        name: &str,
        domain: &str,
        entries: Vec<GlossaryEntry>,
    ) -> Result<(String, String, Vec<GlossaryEntry>)> {
        let name = name.trim().to_string();
        let domain = domain.trim().to_string();
        if name.is_empty() || name.chars().count() > 100 || domain.chars().count() > 100 {
            return Err(Error::Invalid(
                "Tên bộ từ điển không hợp lệ (1–100 ký tự).".into(),
            ));
        }
        if entries.iter().any(|entry| {
            entry.source.trim().chars().count() > 200 || entry.target.trim().chars().count() > 200
        }) {
            return Err(Error::Invalid(
                "Thuật ngữ hoặc bản dịch không hợp lệ.".into(),
            ));
        }
        let normalized = normalize_glossary_entries(entries);
        if format_glossary_entries(&normalized).chars().count() > MAX_GLOSSARY_CHARS {
            return Err(Error::Invalid(
                "Bộ từ điển vượt quá giới hạn ký tự cho phép.".into(),
            ));
        }
        Ok((name, domain, normalized))
    }

    pub fn list_glossaries(&self) -> Result<Vec<Glossary>> {
        let db = self.connection()?;
        let mut stmt = db.prepare(
            "SELECT id, name, domain, entries, updated_at FROM glossaries ORDER BY updated_at DESC, name ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })?;
        let mut result = Vec::new();
        for row in rows {
            let (id, name, domain, raw_entries, updated_at) = row?;
            let entries: Vec<GlossaryEntry> = serde_json::from_str(&raw_entries)?;
            result.push(Glossary {
                id,
                name,
                domain,
                entries,
                updated_at: updated_at.max(0) as u64,
            });
        }
        Ok(result)
    }

    pub fn create_glossary(
        &self,
        name: String,
        domain: String,
        entries: Vec<GlossaryEntry>,
    ) -> Result<Glossary> {
        let (name, domain, entries) = Self::validate_glossary(&name, &domain, entries)?;
        let glossary = Glossary {
            id: format!("gls-{}", uuid::Uuid::new_v4().simple()),
            name,
            domain,
            entries,
            updated_at: now(),
        };
        let db = self.connection()?;
        db.execute(
            "INSERT INTO glossaries (id, name, domain, entries, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                glossary.id,
                glossary.name,
                glossary.domain,
                serde_json::to_string(&glossary.entries)?,
                glossary.updated_at as i64,
            ],
        )?;
        Ok(glossary)
    }

    pub fn update_glossary(
        &self,
        id: &str,
        name: String,
        domain: String,
        entries: Vec<GlossaryEntry>,
    ) -> Result<Glossary> {
        let (name, domain, entries) = Self::validate_glossary(&name, &domain, entries)?;
        let updated_at = now();
        let db = self.connection()?;
        let changed = db.execute(
            "UPDATE glossaries SET name = ?2, domain = ?3, entries = ?4, updated_at = ?5 WHERE id = ?1",
            params![
                id,
                name,
                domain,
                serde_json::to_string(&entries)?,
                updated_at as i64,
            ],
        )?;
        if changed == 0 {
            return Err(Error::Invalid("Không tìm thấy bộ từ điển.".into()));
        }
        Ok(Glossary {
            id: id.to_string(),
            name,
            domain,
            entries,
            updated_at,
        })
    }

    pub fn delete_glossary(&self, id: &str) -> Result<()> {
        let db = self.connection()?;
        let changed = db.execute("DELETE FROM glossaries WHERE id = ?1", [id])?;
        if changed == 0 {
            return Err(Error::Invalid("Không tìm thấy bộ từ điển.".into()));
        }
        Ok(())
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        let mut db = self.connection()?;
        let (_, record) = Self::load(&db, id)?;
        if record.job.status == Status::Running || record.starting {
            return Err(Error::Invalid(
                "Hãy tạm dừng hoặc hủy tác vụ đang chạy trước khi xóa.".into(),
            ));
        }
        if matches!(record.job.cleanup, Cleanup::Active | Cleanup::Pending) {
            return Err(Error::Invalid(
                "Hãy xác minh phiên Colab đã dừng trước khi xóa để tránh tốn CU ngoài ý muốn."
                    .into(),
            ));
        }
        let tx = db.transaction()?;
        let digests: Vec<String> = {
            let mut stmt = tx.prepare("SELECT digest FROM job_artifacts WHERE job_id = ?1")?;
            let rows = stmt.query_map([id], |row| row.get::<_, String>(0))?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };
        tx.execute("DELETE FROM jobs WHERE id = ?1", [id])?;
        let mut orphaned = Vec::new();
        for digest in digests {
            let referenced: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM job_artifacts WHERE digest = ?1)",
                [&digest],
                |row| row.get(0),
            )?;
            if !referenced {
                tx.execute("DELETE FROM artifacts WHERE digest = ?1", [&digest])?;
                orphaned.push(digest);
            }
        }
        tx.commit()?;
        drop(db);
        for digest in orphaned {
            if blake3::Hash::from_hex(&digest).is_ok() {
                let _ = fs::remove_file(self.root.join("objects").join(digest));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
