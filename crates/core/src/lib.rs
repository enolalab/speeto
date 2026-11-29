pub mod demo;
pub mod export;
pub mod media;
pub mod model;
pub mod provider;

use media::{read_subtitles, validate_media_path, MediaProcessor};
use model::*;
use provider::{Batch, BatchRequest, InferenceProvider, RunId, STEPS};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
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
    _instance: File,
    root: PathBuf,
    media: Box<dyn MediaProcessor>,
    provider: Box<dyn InferenceProvider>,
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
            .map_err(|_| Error::Unavailable("Framewise đang mở trong một phiên khác."))?;
        fs::create_dir_all(root.join("objects"))?;
        let mut db = Connection::open(root.join("state.sqlite3"))?;
        db.execute_batch(
            "PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL; PRAGMA busy_timeout=3000;",
        )?;
        let version: u32 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version == 0 {
            let tx = db.transaction()?;
            tx.execute_batch(include_str!("../migrations/001.sql"))?;
            tx.commit()?;
        } else if version != 1 {
            return Err(Error::Unavailable("Phiên bản dữ liệu không tương thích."));
        }
        let service = Self {
            db: Mutex::new(db),
            _instance: instance,
            root,
            media,
            provider,
        };
        service.recover_interrupted()?;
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
        Ok(())
    }

    pub fn health(&self) -> Health {
        let (ffmpeg, ffprobe) = self.media.available();
        Health {
            ffmpeg,
            ffprobe,
            provider: self.provider.name().into(),
            mode: "desktop".into(),
        }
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
        let record = Record {
            job: Job {
                id: uuid::Uuid::new_v4().to_string(),
                settings: Settings::for_media(&media),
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
            },
            cues,
            recovered: false,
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
            || settings.glossary.chars().count() > 4000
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
        if record.job.status != Status::Draft {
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

    fn stop_runtime(&self, record: &Record) -> Cleanup {
        if record
            .run_id()
            .and_then(|run| self.provider.stop(run))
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
        let db = self.connection()?;
        let (_, mut record) = Self::load(&db, id)?;
        let status = record.job.status;
        match action {
            Action::Start | Action::Resume
                if (action == Action::Start && status == Status::Draft)
                    || (action == Action::Resume
                        && matches!(status, Status::Paused | Status::Interrupted)
                        && record.job.cleanup != Cleanup::Pending) =>
            {
                Self::can_run(&db, &record)?;
                self.audio_artifact(&db, id)?;
                record.attempt = Some(uuid::Uuid::new_v4().to_string());
                record.job.status = Status::Running;
                record.job.cleanup = Cleanup::Active;
                record.job.message = None;
                record.started = Some(now());
                Self::save(&db, &mut record)?;
                if self.provider.start(record.run_id()?).is_err() {
                    Self::take_elapsed(&mut record);
                    record.job.status = Status::Failed;
                    record.job.cleanup = Cleanup::Pending;
                    record.job.message = Some(
                        "Không thể bắt đầu phiên. Hãy xác minh phiên trước khi thử lại.".into(),
                    );
                }
            }
            Action::Pause if status == Status::Running => {
                Self::take_elapsed(&mut record);
                record.job.status = Status::Paused;
                record.job.cleanup = self.stop_runtime(&record);
                record.job.message = Some("Tiến độ đã lưu trên máy.".into());
            }
            Action::Cancel
                if matches!(
                    status,
                    Status::Draft | Status::Running | Status::Paused | Status::Interrupted
                ) =>
            {
                Self::take_elapsed(&mut record);
                let confirmed = match record.job.cleanup {
                    Cleanup::Pending => false,
                    Cleanup::Active => self.stop_runtime(&record) == Cleanup::Stopped,
                    _ => true,
                };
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
            }
            Action::Reconcile if record.job.cleanup == Cleanup::Pending => {
                if self.provider.reconcile(record.run_id()?)? {
                    record.job.cleanup = Cleanup::Stopped;
                    record.job.message = Some("Đã xác nhận phiên mô phỏng đã dừng.".into());
                    if status == Status::Cancelling {
                        record.job.status = Status::Cancelled;
                    }
                }
            }
            Action::Approve
                if status == Status::Review && export::count_warnings(&record.job) == 0 =>
            {
                record.job.status = Status::Completed;
            }
            _ => {
                return Err(Error::Invalid(
                    "Hành động chưa khả dụng ở trạng thái này.".into(),
                ))
            }
        }
        Self::save(&db, &mut record)?;
        Ok(record.job)
    }

    pub fn advance(&self) -> Result<()> {
        let db = self.connection()?;
        for mut record in Self::records(&db)? {
            if record.job.status != Status::Running
                || now().saturating_sub(record.job.updated_at) < 1450
            {
                continue;
            }
            let elapsed = record.elapsed
                + now().saturating_sub(record.started.unwrap_or(record.job.updated_at));
            if elapsed >= u64::from(record.job.settings.max_minutes) * 60_000 {
                Self::take_elapsed(&mut record);
                record.job.status = Status::Paused;
                record.job.cleanup = self.stop_runtime(&record);
                record.job.message = Some("Đã đạt giới hạn thời gian. Checkpoint đã lưu.".into());
                Self::save(&db, &mut record)?;
                continue;
            }
            let source = record
                .cues
                .iter()
                .find(|(key, _)| Some(key) == record.job.settings.subtitle_id.as_ref())
                .map(|(_, cues)| cues.as_slice())
                .unwrap_or_default();
            let outcome = self.audio_artifact(&db, &record.job.id).and_then(|audio| {
                self.provider.next_batch(BatchRequest {
                    run: record.run_id()?,
                    audio_artifact: &audio,
                    checkpoint: record.job.completed_steps,
                    duration_ms: record.job.media.duration_ms,
                    source,
                    recovered: record.recovered,
                })
            });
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
                Ok(Batch::Review { segments, findings }) => {
                    Self::take_elapsed(&mut record);
                    record.job.completed_steps = STEPS;
                    record.job.segments = segments;
                    record.job.findings = findings;
                    record.job.status = Status::Review;
                    record.job.cleanup = self.stop_runtime(&record);
                }
                Err(_) => {
                    Self::take_elapsed(&mut record);
                    record.job.status = Status::Failed;
                    record.job.cleanup = Cleanup::Pending;
                    record.job.message =
                        Some("Provider trả về lỗi. Tiến độ trước đó đã được giữ lại.".into());
                }
            }
            Self::save(&db, &mut record)?;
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
        export::preview(&self.get(id)?, format)
    }

    pub fn save_export(&self, id: &str, format: ExportFormat, directory: &Path) -> Result<()> {
        let result = self.export(id, format)?;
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
}

#[cfg(test)]
mod tests;
