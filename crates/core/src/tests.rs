use super::*;
use crate::media::{subtitle_track, Ffmpeg, ProbedMedia};
use crate::provider::MockColab;
use std::path::Path;

struct FakeMedia;

impl MediaProcessor for FakeMedia {
    fn available(&self) -> (bool, bool) {
        (true, true)
    }

    fn probe(&self, path: &Path) -> Result<ProbedMedia> {
        Ok((
            Media {
                file_name: "lesson.mp4".into(),
                bytes: path.metadata()?.len(),
                duration_ms: 1500,
                video: true,
                audio_tracks: 1,
            },
            vec![],
        ))
    }

    fn extract_audio(&self, _: &Path, output: &Path) -> Result<()> {
        fs::write(output, b"mock FLAC")?;
        Ok(())
    }
}

fn open(root: &Path) -> Localizer {
    Localizer::open(root.join("local"), Box::new(FakeMedia), Box::new(MockColab)).unwrap()
}

fn draft(root: &Path, service: &Localizer) -> Job {
    let media = root.join("lesson.mp4");
    if !media.exists() {
        fs::write(&media, b"synthetic media").unwrap();
    }
    service.import(&media).unwrap()
}

#[test]
fn language_preferences_persist_and_apply_to_new_imports() {
    let dir = tempfile::tempdir().unwrap();
    let service = open(dir.path());
    let original = draft(dir.path(), &service);
    let prefs = Prefs {
        ui_lang: Language::Kr,
        default_source_lang: SourceLanguage::Fr,
        default_target_lang: Language::Br,
        colab_gpu: ColabGpuOrder::T4ThenL4,
        llm_model: LlmModelPreset::Gemma4E4b,
        drive_enabled: true,
        drive_folder: "SpeetoCache".into(),
        onboarding_dismissed: true,
        pad_pct: 22,
        font_size: 24,
        max_line: 36,
    };
    service.save_prefs(prefs.clone()).unwrap();
    drop(service);

    let service = open(dir.path());
    assert_eq!(service.prefs(), prefs);
    let new = draft(dir.path(), &service);
    assert_eq!(new.settings.source_lang, SourceLanguage::Fr);
    assert_eq!(new.settings.target_lang, Language::Br);
    let original = service.get(&original.id).unwrap();
    assert_eq!(original.settings.source_lang, SourceLanguage::Auto);
    assert_eq!(original.settings.target_lang, Language::Vi);
}

fn prepare(service: &Localizer, job: Job, scenario: Scenario) -> Job {
    let mut settings = job.settings;
    settings.scenario = scenario;
    settings.simulated_consent = true;
    service.settings(&job.id, settings).unwrap();
    service.prepare(&job.id).unwrap()
}

fn tick(service: &Localizer, id: &str) {
    {
        let db = service.connection().unwrap();
        let (_, mut record) = Localizer::load(&db, id).unwrap();
        record.job.updated_at = now() - 1800;
        db.execute(
            "UPDATE jobs SET record=?2 WHERE id=?1",
            params![id, serde_json::to_string(&record).unwrap()],
        )
        .unwrap();
    }
    service.advance().unwrap();
}

#[test]
fn resume_reuses_committed_checkpoints_and_keeps_source() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let service = open(root);
    let job = draft(root, &service);
    assert!(service.action(&job.id, Action::Start).is_err());

    let subtitles = root.join("lesson.srt");
    fs::write(
        &subtitles,
        "1\n00:00:00,100 --> 00:00:01,400\nOriginal English\n",
    )
    .unwrap();
    let mut job = service.attach_subtitles(&job.id, &subtitles).unwrap();
    job.settings.subtitle_id = Some("external".into());
    let job = prepare(&service, job, Scenario::Disconnect);
    service.action(&job.id, Action::Start).unwrap();
    for _ in 0..3 {
        tick(&service, &job.id);
    }
    let interrupted = service.get(&job.id).unwrap();
    assert_eq!(interrupted.status, Status::Interrupted);
    assert_eq!(interrupted.completed_steps, 2);

    drop(service);
    let service = open(root);
    assert_eq!(service.get(&job.id).unwrap().completed_steps, 2);
    service.action(&job.id, Action::Resume).unwrap();
    for _ in 2..STEPS {
        tick(&service, &job.id);
    }
    let review = service.get(&job.id).unwrap();
    assert_eq!(review.status, Status::Review);
    assert_eq!(review.segments[0].source, "Original English");
    assert_eq!(review.segments[0].start_ms, 100);
    assert_eq!(
        service
            .export(&job.id, ExportFormat::Markdown)
            .unwrap()
            .warnings,
        1
    );
    assert!(service.action(&job.id, Action::Approve).is_err());

    let revised = service
        .edit(
            &job.id,
            &review.segments[0].id,
            "Bản dịch đã sửa".into(),
            true,
        )
        .unwrap();
    assert_eq!(revised.segments[0].source, review.segments[0].source);
    assert_eq!(
        revised.segments[0].translation,
        review.segments[0].translation
    );
    assert_eq!(
        service.action(&job.id, Action::Approve).unwrap().status,
        Status::Completed
    );
    let srt = service.export(&job.id, ExportFormat::Srt).unwrap();
    assert!(srt
        .content
        .contains("00:00:00,100 --> 00:00:01,400\nBản dịch đã sửa"));
    service
        .save_export(&job.id, ExportFormat::Srt, root)
        .unwrap();
    assert!(service
        .save_export(&job.id, ExportFormat::Srt, root)
        .is_err());
    assert_eq!(
        fs::read_to_string(root.join(srt.filename)).unwrap(),
        srt.content
    );
    assert_eq!(
        fs::read(root.join("lesson.mp4")).unwrap(),
        b"synthetic media"
    );
}

#[test]
fn unconfirmed_runtime_blocks_second_job_until_reconciled() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let service = open(root);
    let first = prepare(&service, draft(root, &service), Scenario::Cleanup);
    let second = prepare(&service, draft(root, &service), Scenario::Normal);
    service.action(&first.id, Action::Start).unwrap();
    assert!(service.action(&second.id, Action::Start).is_err());
    let cancelling = service.action(&first.id, Action::Cancel).unwrap();
    assert_eq!(cancelling.status, Status::Cancelling);
    assert_eq!(cancelling.cleanup, Cleanup::Pending);
    assert!(service.action(&second.id, Action::Start).is_err());
    assert_eq!(
        service.action(&first.id, Action::Reconcile).unwrap().status,
        Status::Cancelled
    );
    assert_eq!(
        service.action(&second.id, Action::Start).unwrap().status,
        Status::Running
    );
    tick(&service, &second.id);
    assert!(Localizer::open(root.join("local"), Box::new(FakeMedia), Box::new(MockColab)).is_err());
    drop(service);

    let service = open(root);
    let interrupted = service.get(&second.id).unwrap();
    assert_eq!(interrupted.status, Status::Interrupted);
    assert_eq!(interrupted.completed_steps, 1);
    assert!(service.action(&second.id, Action::Resume).is_err());
    service.action(&second.id, Action::Reconcile).unwrap();
    assert_eq!(
        service
            .action(&second.id, Action::Resume)
            .unwrap()
            .completed_steps,
        1
    );
}

#[test]
fn blocked_privacy_and_invalid_subtitle_timing_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let service = open(dir.path());
    let mut job = draft(dir.path(), &service);
    job.settings.privacy = Privacy::Restricted;
    let job = prepare(&service, job, Scenario::Normal);
    assert!(service.action(&job.id, Action::Start).is_err());
    let bad = "1\n00:00:01,000 --> 00:00:02,000\nOut of range\n";
    assert!(subtitle_track("bad".into(), "Bad".into(), bad, 1200).is_err());
    let vtt = "WEBVTT\n\n00:00.000 --> 00:00.700\nOne\n\n00:00.500 --> 00:00.800\nTwo\n";
    let (track, cues) = subtitle_track("en".into(), "English".into(), vtt, 1000).unwrap();
    assert_eq!(track.coverage, 80);
    assert_eq!(cues.len(), 2);
}

#[test]
#[ignore = "requires FFmpeg and FFprobe installed"]
fn real_ffmpeg_reads_and_extracts_sample_into_cas() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/orbit-demo.webm");
    let service = Localizer::open(
        root.join("local"),
        Box::<Ffmpeg>::default(),
        Box::new(MockColab),
    )
    .unwrap();
    assert!(service.health().ffmpeg && service.health().ffprobe);
    let job = service.import(&source).unwrap();
    assert!(job.media.video);
    assert_eq!(job.media.audio_tracks, 1);
    assert!((81_000..=83_000).contains(&job.media.duration_ms));
    let before = fs::read(&source).unwrap();
    assert!(service.prepare(&job.id).unwrap().prepared);
    let objects = root.join("local/objects");
    let mut files = fs::read_dir(objects).unwrap();
    let audio = fs::read(files.next().unwrap().unwrap().path()).unwrap();
    assert!(audio.starts_with(b"fLaC"));
    assert!(files.next().is_none());
    assert_eq!(fs::read(&source).unwrap(), before);
}

#[test]
fn demo_is_playable_and_preserves_manual_edits_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let service = open(dir.path());
    service.seed_demo().unwrap();
    let job = service.get(demo::ID).unwrap();
    assert_eq!(
        fs::read(service.source_path(&job.id).unwrap()).unwrap(),
        demo::VIDEO
    );
    service
        .edit(&job.id, "seg-3", "Lực hướng tâm".into(), true)
        .unwrap();
    drop(service);
    let service = open(dir.path());
    service.seed_demo().unwrap();
    let jobs = service.list().unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(
        jobs[0].segments[2].edited_translation.as_deref(),
        Some("Lực hướng tâm")
    );
}

#[test]
fn switchable_provider_toggles_only_when_idle_and_colab_available() {
    use crate::colab::{ColabCli, ColabConfig, SwitchableProvider};

    let dir = tempfile::tempdir().unwrap();
    let provider =
        SwitchableProvider::with_colab(Some(ColabCli::new(ColabConfig::default())), false);
    let service = Localizer::open(
        dir.path().join("local"),
        Box::new(FakeMedia),
        Box::new(provider),
    )
    .unwrap();

    let h0 = service.health();
    assert!(h0.colab_cli);
    assert!(!h0.live_provider);
    assert_eq!(h0.provider, "Colab mô phỏng");

    let h1 = service.set_live_provider(true).unwrap();
    assert!(h1.live_provider);
    assert_eq!(h1.provider, "Google Colab CLI");

    let h2 = service.set_live_provider(false).unwrap();
    assert!(!h2.live_provider);

    // Switching must be blocked while a job is running.
    let job = prepare(&service, draft(dir.path(), &service), Scenario::Normal);
    service.action(&job.id, Action::Start).unwrap();
    assert!(service.set_live_provider(true).is_err());

    // After cancelling cleanly, switching works again.
    service.action(&job.id, Action::Cancel).unwrap();
    assert!(service.set_live_provider(true).unwrap().live_provider);
}

#[test]
fn db_remains_responsive_while_provider_is_running() {
    use std::sync::{mpsc, Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    struct BlockingProvider {
        entered: mpsc::Sender<&'static str>,
        release: Mutex<mpsc::Receiver<()>>,
    }

    impl InferenceProvider for BlockingProvider {
        fn name(&self) -> &'static str {
            "Blocking Provider"
        }

        fn is_live(&self) -> bool {
            true
        }

        fn start(&self, _: RunId<'_>) -> Result<()> {
            let _ = self.entered.send("start");
            let _ = self.release.lock().unwrap().recv();
            Ok(())
        }

        fn next_batch(&self, _: BatchRequest<'_>) -> Result<Batch> {
            let _ = self.entered.send("batch");
            let _ = self.release.lock().unwrap().recv();
            Ok(Batch::Checkpoint)
        }

        fn stop(&self, _: RunId<'_>) -> Result<bool> {
            Ok(true)
        }

        fn reconcile(&self, _: RunId<'_>) -> Result<bool> {
            Ok(true)
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let service = Arc::new(
        Localizer::open(
            dir.path().join("local"),
            Box::new(FakeMedia),
            Box::new(BlockingProvider {
                entered: entered_tx,
                release: Mutex::new(release_rx),
            }),
        )
        .unwrap(),
    );
    let job = prepare(&service, draft(dir.path(), &service), Scenario::Normal);
    let job_id = job.id.clone();

    // Start runs provider.start() in background without holding the DB mutex.
    let s1 = Arc::clone(&service);
    let id1 = job_id.clone();
    let handle = thread::spawn(move || s1.action(&id1, Action::Start).unwrap());
    assert_eq!(
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
        "start"
    );

    // While provider.start() is blocked, UI operations (list, import, advance) must NOT block!
    let jobs = service.list().unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].status, Status::Running);
    // advance() must safely skip a job whose provider.start() is still in flight.
    service.advance().unwrap();
    let other = draft(dir.path(), &service);
    assert_ne!(other.id, job_id);

    release_tx.send(()).unwrap();
    let started = handle.join().unwrap();
    assert_eq!(started.status, Status::Running);

    // Now test advance() blocking inside provider.next_batch(): DB must still stay unlocked!
    {
        let db = service.connection().unwrap();
        let (_, mut record) = Localizer::load(&db, &job_id).unwrap();
        record.job.updated_at = now() - 2000;
        db.execute(
            "UPDATE jobs SET record=?2 WHERE id=?1",
            params![&job_id, serde_json::to_string(&record).unwrap()],
        )
        .unwrap();
    }
    let s2 = Arc::clone(&service);
    let handle2 = thread::spawn(move || s2.advance().unwrap());
    assert_eq!(
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
        "batch"
    );

    // UI reads and writes to another job must complete immediately while batch is running.
    assert_eq!(service.list().unwrap().len(), 2);
    let mut other_settings = other.settings;
    other_settings.title = "Edited while Colab runs".into();
    assert_eq!(
        service
            .settings(&other.id, other_settings)
            .unwrap()
            .settings
            .title,
        "Edited while Colab runs"
    );

    release_tx.send(()).unwrap();
    handle2.join().unwrap();
    assert_eq!(service.get(&job_id).unwrap().completed_steps, 1);
}

#[test]
fn delete_removes_inactive_job_and_cleans_unreferenced_artifacts() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("state");
    let service = Localizer::open(root.clone(), Box::new(FakeMedia), Box::new(MockColab)).unwrap();
    let job = prepare(&service, draft(dir.path(), &service), Scenario::Normal);
    let source = service.source_path(&job.id).unwrap();
    let objects_before: Vec<_> = fs::read_dir(root.join("objects"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(objects_before.len(), 1);

    // Cannot delete a running job.
    let running = service.action(&job.id, Action::Start).unwrap();
    assert_eq!(running.status, Status::Running);
    assert!(service.delete(&job.id).is_err());

    // Pause cleanly stops MockColab -> now delete succeeds.
    let paused = service.action(&job.id, Action::Pause).unwrap();
    assert_eq!(paused.status, Status::Paused);
    assert_eq!(paused.cleanup, Cleanup::Stopped);
    service.delete(&job.id).unwrap();

    assert!(service.list().unwrap().is_empty());
    assert!(service.get(&job.id).is_err());
    // Orphaned CAS object removed, original source media preserved.
    let objects_after: Vec<_> = fs::read_dir(root.join("objects")).unwrap().collect();
    assert!(objects_after.is_empty());
    assert!(source.is_file());
}

#[test]
fn batch_queue_runs_multiple_videos_sequentially_to_review() {
    let dir = tempfile::tempdir().unwrap();
    let service = Localizer::open(
        dir.path().join("state"),
        Box::new(FakeMedia),
        Box::new(MockColab),
    )
    .unwrap();
    let job1 = draft(dir.path(), &service);
    let job2 = draft(dir.path(), &service);
    let job3 = draft(dir.path(), &service);

    let batch = BatchSettings {
        domain: "Kỹ thuật phần mềm".into(),
        audience: "Sinh viên".into(),
        source_lang: SourceLanguage::Auto,
        target_lang: Language::Jp,
        profile: Profile::Balanced,
        privacy: Privacy::Internal,
        max_minutes: 30,
        max_cu: 5.0,
        glossary: "machine learning → học máy".into(),
        simulated_consent: true,
        scenario: Scenario::Normal,
        dub_voice: false,
        rewrite_enabled: false,
    };

    let queued = service
        .enqueue_batch(&[job1.id.clone(), job2.id.clone(), job3.id.clone()], batch)
        .unwrap();
    assert_eq!(queued.len(), 3);
    assert!(queued.iter().all(|j| j.status == Status::Queued
        && j.settings.source_lang == SourceLanguage::Auto
        && j.settings.target_lang == Language::Jp));

    // Dequeue job3 before running -> back to Draft.
    let removed = service.dequeue(&job3.id).unwrap();
    assert_eq!(removed.status, Status::Draft);

    // Advance repeatedly: job1 auto-prepares, starts, completes to Review; then job2 auto-starts and completes!
    for _ in 0..40 {
        {
            let db = service.connection().unwrap();
            for mut record in Localizer::records(&db).unwrap() {
                if record.job.status == Status::Running {
                    record.job.updated_at = now() - 2000;
                    db.execute(
                        "UPDATE jobs SET record=?2 WHERE id=?1",
                        params![record.job.id, serde_json::to_string(&record).unwrap()],
                    )
                    .unwrap();
                }
            }
        }
        service.advance().unwrap();
        if service.get(&job1.id).unwrap().status == Status::Review
            && service.get(&job2.id).unwrap().status == Status::Review
        {
            break;
        }
    }

    let j1 = service.get(&job1.id).unwrap();
    let j2 = service.get(&job2.id).unwrap();
    let j3 = service.get(&job3.id).unwrap();
    assert_eq!(j1.status, Status::Review);
    assert_eq!(j2.status, Status::Review);
    assert_eq!(j3.status, Status::Draft);
    assert_eq!(j1.settings.glossary, "machine learning → học máy");
    assert_eq!(j2.settings.domain, "Kỹ thuật phần mềm");
    let srt = service.export(&j1.id, ExportFormat::Srt).unwrap();
    assert!(srt.filename.ends_with(".ja.srt"));
    assert!(srt.content.contains("翻訳サンプル"));
    let markdown = service.export(&j1.id, ExportFormat::Markdown).unwrap();
    assert!(markdown
        .content
        .contains("シミュレーション結果 (AUTO → JP)"));
}

#[test]
fn silent_wav_has_valid_header_and_expected_size() {
    let bytes = crate::media::silent_wav_bytes(1500);
    assert_eq!(&bytes[0..4], b"RIFF");
    assert_eq!(&bytes[8..12], b"WAVE");
    assert_eq!(&bytes[12..16], b"fmt ");
    assert_eq!(
        u32::from_le_bytes(bytes[24..28].try_into().unwrap()),
        24_000
    );
    assert_eq!(bytes.len(), 44 + 1500 * 24 * 2);
    assert!(bytes[44..].iter().all(|byte| *byte == 0));
}

#[test]
fn mock_run_with_dub_voice_stores_silent_dub_track() {
    let dir = tempfile::tempdir().unwrap();
    let service = open(dir.path());
    let job = draft(dir.path(), &service);
    let mut settings = job.settings.clone();
    settings.dub_voice = true;
    settings.simulated_consent = true;
    service.settings(&job.id, settings).unwrap();
    service.prepare(&job.id).unwrap();
    service.action(&job.id, Action::Start).unwrap();
    for _ in 0..STEPS {
        tick(&service, &job.id);
    }
    let review = service.get(&job.id).unwrap();
    assert_eq!(review.status, Status::Review);
    assert!(review.dubbed);
    let db = service.connection().unwrap();
    let count: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM job_artifacts WHERE job_id = ?1 AND kind = 'dubFlac'",
            [&review.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 1);
}

#[test]
fn dub_voice_rejected_for_unsupported_target_language() {
    let dir = tempfile::tempdir().unwrap();
    let service = open(dir.path());
    let job = draft(dir.path(), &service);
    let mut settings = job.settings.clone();
    settings.target_lang = Language::Jp;
    settings.dub_voice = true;
    settings.simulated_consent = true;
    service.settings(&job.id, settings).unwrap();
    service.prepare(&job.id).unwrap();
    let error = service.action(&job.id, Action::Start).unwrap_err();
    assert!(error.to_string().contains("Lồng giọng"));
}

#[test]
#[ignore = "requires FFmpeg and FFprobe installed"]
fn real_export_video_uses_dubbed_track() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let service = Localizer::open(
        root.join("local"),
        Box::<Ffmpeg>::default(),
        Box::new(MockColab),
    )
    .unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/orbit-demo.webm");
    let job = service.import(&source).unwrap();
    let mut settings = job.settings.clone();
    settings.dub_voice = true;
    settings.simulated_consent = true;
    service.settings(&job.id, settings).unwrap();
    service.prepare(&job.id).unwrap();
    service.action(&job.id, Action::Start).unwrap();
    for _ in 0..STEPS {
        tick(&service, &job.id);
    }
    let review = service.get(&job.id).unwrap();
    assert_eq!(review.status, Status::Review);
    assert!(review.dubbed);
    let out = root.join("out");
    std::fs::create_dir(&out).unwrap();
    let video = service.export_video(&job.id, &out, 0.0, 20, 42).unwrap();
    assert!(video.is_file());
    let probe = std::process::Command::new("ffprobe")
        .args([
            "-hide_banner",
            "-v",
            "error",
            "-show_entries",
            "stream=codec_type",
            "-of",
            "csv=p=0",
        ])
        .arg(&video)
        .output()
        .unwrap();
    assert!(probe.status.success());
    let streams = String::from_utf8(probe.stdout).unwrap();
    assert!(streams.lines().any(|line| line.trim() == "video"));
    assert!(streams.lines().any(|line| line.trim() == "audio"));
    let duration = std::process::Command::new("ffprobe")
        .args([
            "-hide_banner",
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "csv=p=0",
        ])
        .arg(&video)
        .output()
        .unwrap();
    assert!(duration.status.success());
    let seconds: f64 = String::from_utf8(duration.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(
        (81.0..=83.0).contains(&seconds),
        "dubbed export truncated: {seconds}s"
    );
}

#[test]
fn glossary_parse_and_merge_deduplicates_preserving_order() {
    let raw = "
      machine learning → học máy
      gradient descent => hạ gradient
      Epoch = kỷ nguyên
      invalid line without separator
       → empty source
      source only =
      MACHINE LEARNING → học máy nâng cao
    ";
    let parsed = parse_glossary_entries(raw);
    assert_eq!(
        parsed,
        vec![
            GlossaryEntry {
                source: "MACHINE LEARNING".into(),
                target: "học máy nâng cao".into(),
            },
            GlossaryEntry {
                source: "gradient descent".into(),
                target: "hạ gradient".into(),
            },
            GlossaryEntry {
                source: "Epoch".into(),
                target: "kỷ nguyên".into(),
            },
        ]
    );

    let merged = merge_glossary_text(
        "gradient descent → hạ gradient\nloss → hàm mất mát",
        "LOSS → hàm tổn thất\noverfitting → quá khớp",
    );
    let merged_entries = parse_glossary_entries(&merged);
    assert_eq!(
        merged_entries,
        vec![
            GlossaryEntry {
                source: "gradient descent".into(),
                target: "hạ gradient".into(),
            },
            GlossaryEntry {
                source: "LOSS".into(),
                target: "hàm tổn thất".into(),
            },
            GlossaryEntry {
                source: "overfitting".into(),
                target: "quá khớp".into(),
            },
        ]
    );
}

#[test]
fn glossary_crud_persists_across_reopen_and_migrates_v1_to_v2() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("local");
    std::fs::create_dir_all(&root).unwrap();

    // Seed a v1 database first to verify clean 1 -> 2 migration.
    {
        let db = rusqlite::Connection::open(root.join("state.sqlite3")).unwrap();
        db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL;")
            .unwrap();
        db.execute_batch(include_str!("../migrations/001.sql"))
            .unwrap();
        let v: u32 = db
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(v, 1);
    }

    let service = Localizer::open(root.clone(), Box::new(FakeMedia), Box::new(MockColab)).unwrap();
    {
        let db = rusqlite::Connection::open(root.join("state.sqlite3")).unwrap();
        let v: u32 = db
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(v, 2);
    }

    // Fresh workspace seeds starter demo glossary once.
    service.seed_demo().unwrap();
    let seeded = service.list_glossaries().unwrap();
    assert_eq!(seeded.len(), 1);
    assert_eq!(seeded[0].id, "glossary-demo-orbits");
    assert_eq!(seeded[0].entries.len(), 3);

    // Reject invalid inputs.
    assert!(service
        .create_glossary("   ".into(), "Toán học".into(), Vec::new())
        .is_err());
    assert!(service
        .create_glossary(
            "Dài".into(),
            "Toán học".into(),
            vec![GlossaryEntry {
                source: "a".repeat(201),
                target: "b".into(),
            }]
        )
        .is_err());

    // Create, update (rename + dedup), and reopen.
    let created = service
        .create_glossary(
            "AI Cơ bản".into(),
            "Kỹ thuật phần mềm".into(),
            vec![GlossaryEntry {
                source: "epoch".into(),
                target: "kỷ nguyên".into(),
            }],
        )
        .unwrap();
    let updated = service
        .update_glossary(
            &created.id,
            "AI & Học máy".into(),
            "Kỹ thuật phần mềm".into(),
            vec![
                GlossaryEntry {
                    source: "epoch".into(),
                    target: "kỷ nguyên".into(),
                },
                GlossaryEntry {
                    source: "EPOCH".into(),
                    target: "vòng huấn luyện".into(),
                },
                GlossaryEntry {
                    source: "overfitting".into(),
                    target: "quá khớp".into(),
                },
            ],
        )
        .unwrap();
    assert_eq!(updated.name, "AI & Học máy");
    assert_eq!(updated.entries.len(), 2);
    assert_eq!(updated.entries[0].target, "vòng huấn luyện");
    drop(service);

    let reopened = Localizer::open(root.clone(), Box::new(FakeMedia), Box::new(MockColab)).unwrap();
    let listed = reopened.list_glossaries().unwrap();
    assert_eq!(listed.len(), 2);
    assert!(listed
        .iter()
        .any(|g| g.id == created.id && g.name == "AI & Học máy"));

    // Delete demo glossary and verify seed_demo does not resurrect it while jobs exist.
    reopened.delete_glossary("glossary-demo-orbits").unwrap();
    reopened.seed_demo().unwrap();
    let after = reopened.list_glossaries().unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].id, created.id);
    assert!(reopened.delete_glossary("missing-id").is_err());
}

#[test]
fn prefs_backward_compat_and_switchable_provider_reload() {
    let legacy: Prefs = serde_json::from_str(
        r#"{"uiLang":"en","defaultSourceLang":"en","defaultTargetLang":"vi"}"#,
    )
    .unwrap();
    assert_eq!(legacy.ui_lang, Language::En);
    assert_eq!(legacy.colab_gpu, ColabGpuOrder::L4ThenT4);
    assert_eq!(legacy.llm_model, LlmModelPreset::Gemma4_12B);
    assert!(!legacy.drive_enabled);
    assert_eq!(legacy.drive_folder, DEFAULT_DRIVE_FOLDER);
    assert!(!legacy.onboarding_dismissed);
    assert_eq!(legacy.pad_pct, DEFAULT_PAD_PCT);
    assert_eq!(legacy.font_size, DEFAULT_FONT_SIZE);
    assert_eq!(legacy.max_line, DEFAULT_MAX_LINE);

    let updated = Prefs {
        onboarding_dismissed: true,
        pad_pct: 20,
        font_size: 26,
        max_line: 34,
        ..legacy
    };
    let encoded = serde_json::to_string(&updated).unwrap();
    let decoded: Prefs = serde_json::from_str(&encoded).unwrap();
    assert!(decoded.onboarding_dismissed);
    assert_eq!(decoded.pad_pct, 20);
    assert_eq!(decoded.font_size, 26);
    assert_eq!(decoded.max_line, 34);

    use crate::colab::SwitchableProvider;
    let provider = SwitchableProvider::with_colab(None, false);
    assert!(!provider.can_toggle_live());
    assert!(!provider.is_live());

    // Create a fake colab executable inside a temp root directory and verify reload discovers it.
    let dir = tempfile::tempdir().unwrap();
    let bin_dir = dir.path().join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let fake_colab = bin_dir.join(if cfg!(windows) { "colab.exe" } else { "colab" });
    std::fs::write(&fake_colab, "#!/bin/sh\necho ok\n").unwrap();
    provider.reload_colab(ColabReload {
        root: Some(dir.path().to_path_buf()),
        gpu_candidates: Some(ColabGpuOrder::T4ThenL4.candidates()),
        llm_model: Some(LlmModelPreset::Gemma4E4b.repo_id().into()),
        hf_token: Some("hf_testtoken".into()),
        drive_enabled: Some(true),
        drive_folder: Some("MyCache".into()),
        rclone_config: None,
    });
    // Installing CLI makes live toggle available without silently flipping simulation mode on.
    assert!(provider.can_toggle_live());
    assert!(!provider.is_live());
    assert!(provider.set_live(true));
    assert!(provider.is_live());
}

#[test]
fn reconcile_preserves_failure_message_and_allows_resume() {
    struct FailOnceAtStepProvider {
        fail_at: usize,
        failed: AtomicBool,
    }

    impl InferenceProvider for FailOnceAtStepProvider {
        fn name(&self) -> &'static str {
            "FailOnce"
        }

        fn start(&self, run: RunId<'_>) -> Result<()> {
            MockColab.start(run)
        }

        fn next_batch(&self, request: BatchRequest<'_>) -> Result<Batch> {
            if request.checkpoint == self.fail_at && !self.failed.swap(true, Ordering::SeqCst) {
                return Err(Error::Invalid("worker.py missing on fresh VM".into()));
            }
            MockColab.next_batch(request)
        }

        fn stop(&self, run: RunId<'_>) -> Result<bool> {
            MockColab.stop(run)
        }

        fn reconcile(&self, run: RunId<'_>) -> Result<bool> {
            MockColab.reconcile(run)
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let provider = FailOnceAtStepProvider {
        fail_at: 2,
        failed: AtomicBool::new(false),
    };
    let service =
        Localizer::open(root.join("local"), Box::new(FakeMedia), Box::new(provider)).unwrap();
    let job = prepare(&service, draft(root, &service), Scenario::Normal);
    service.action(&job.id, Action::Start).unwrap();
    for _ in 0..3 {
        tick(&service, &job.id);
    }

    let failed = service.get(&job.id).unwrap();
    assert_eq!(failed.status, Status::Failed);
    assert_eq!(failed.cleanup, Cleanup::Pending);
    assert_eq!(failed.completed_steps, 2);
    let original_message = failed.message.clone().unwrap();
    assert!(original_message.contains("worker.py missing on fresh VM"));

    let reconciled = service.action(&job.id, Action::Reconcile).unwrap();
    assert_eq!(reconciled.status, Status::Failed);
    assert_eq!(reconciled.cleanup, Cleanup::Stopped);
    assert_eq!(
        reconciled.message.as_deref(),
        Some(original_message.as_str())
    );

    let resumed = service.action(&job.id, Action::Resume).unwrap();
    assert_eq!(resumed.status, Status::Running);
    assert_eq!(resumed.completed_steps, 2);
    for _ in 2..STEPS {
        tick(&service, &job.id);
    }
    let review = service.get(&job.id).unwrap();
    assert_eq!(review.status, Status::Review);
}

#[test]
fn batch_queue_reuses_single_session_and_stops_once_at_end() {
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Trace {
        starts: Vec<(String, String)>,
        stops: Vec<(String, String)>,
    }

    struct RecordingProvider {
        trace: Arc<Mutex<Trace>>,
    }

    impl InferenceProvider for RecordingProvider {
        fn name(&self) -> &'static str {
            "Recording"
        }

        fn start(&self, run: RunId<'_>) -> Result<()> {
            self.trace
                .lock()
                .unwrap()
                .starts
                .push((run.job_id.into(), run.attempt_id.into()));
            Ok(())
        }

        fn next_batch(&self, request: BatchRequest<'_>) -> Result<Batch> {
            MockColab.next_batch(request)
        }

        fn stop(&self, run: RunId<'_>) -> Result<bool> {
            self.trace
                .lock()
                .unwrap()
                .stops
                .push((run.job_id.into(), run.attempt_id.into()));
            Ok(true)
        }

        fn reconcile(&self, _: RunId<'_>) -> Result<bool> {
            Ok(true)
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let trace = Arc::new(Mutex::new(Trace::default()));
    let service = Localizer::open(
        dir.path().join("state"),
        Box::new(FakeMedia),
        Box::new(RecordingProvider {
            trace: Arc::clone(&trace),
        }),
    )
    .unwrap();
    let j1 = draft(dir.path(), &service);
    let j2 = draft(dir.path(), &service);
    let j3 = draft(dir.path(), &service);
    let batch = BatchSettings {
        domain: "AI".into(),
        audience: "Beginners".into(),
        source_lang: SourceLanguage::En,
        target_lang: Language::Vi,
        profile: Profile::Balanced,
        privacy: Privacy::Internal,
        max_minutes: 30,
        max_cu: 5.0,
        glossary: String::new(),
        simulated_consent: true,
        scenario: Scenario::Normal,
        dub_voice: false,
        rewrite_enabled: false,
    };
    service
        .enqueue_batch(&[j1.id.clone(), j2.id.clone(), j3.id.clone()], batch)
        .unwrap();

    for _ in 0..40 {
        {
            let db = service.connection().unwrap();
            for mut record in Localizer::records(&db).unwrap() {
                if record.job.status == Status::Running {
                    record.job.updated_at = now() - 2000;
                    db.execute(
                        "UPDATE jobs SET record=?2 WHERE id=?1",
                        params![record.job.id, serde_json::to_string(&record).unwrap()],
                    )
                    .unwrap();
                }
            }
        }
        service.advance().unwrap();
        if [j1.id.as_str(), j2.id.as_str(), j3.id.as_str()]
            .into_iter()
            .all(|id| service.get(id).unwrap().status == Status::Review)
        {
            break;
        }
    }

    for id in [&j1.id, &j2.id, &j3.id] {
        let job = service.get(id).unwrap();
        assert_eq!(job.status, Status::Review);
        assert_eq!(job.cleanup, Cleanup::Stopped);
    }

    let recorded = trace.lock().unwrap();
    assert_eq!(recorded.starts.len(), 3, "starts: {:?}", recorded.starts);
    let first_attempt = &recorded.starts[0].1;
    assert!(
        recorded.starts.iter().all(|(_, a)| a == first_attempt),
        "expected all 3 batch items to share one attempt_id, got: {:?}",
        recorded.starts
    );
    assert_eq!(
        recorded.stops.len(),
        1,
        "expected stop() to be called only once at the end of batch, got: {:?}",
        recorded.stops
    );
    assert_eq!(recorded.stops[0].1, *first_attempt);
}

#[test]
fn batch_handoff_stops_session_when_queue_cleared_or_prepare_fails() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    struct ToggleFailMedia {
        fail_extract: Arc<AtomicBool>,
    }

    impl MediaProcessor for ToggleFailMedia {
        fn available(&self) -> (bool, bool) {
            (true, true)
        }

        fn probe(&self, path: &Path) -> Result<ProbedMedia> {
            FakeMedia.probe(path)
        }

        fn extract_audio(&self, _: &Path, output: &Path) -> Result<()> {
            if self.fail_extract.load(Ordering::SeqCst) {
                return Err(Error::Invalid("corrupt source media".into()));
            }
            fs::write(output, b"mock FLAC")?;
            Ok(())
        }
    }

    struct RecordingProvider {
        stops: Arc<Mutex<Vec<String>>>,
    }

    impl InferenceProvider for RecordingProvider {
        fn name(&self) -> &'static str {
            "Recording"
        }

        fn start(&self, _: RunId<'_>) -> Result<()> {
            Ok(())
        }

        fn next_batch(&self, request: BatchRequest<'_>) -> Result<Batch> {
            MockColab.next_batch(request)
        }

        fn stop(&self, run: RunId<'_>) -> Result<bool> {
            self.stops.lock().unwrap().push(run.attempt_id.into());
            Ok(true)
        }

        fn reconcile(&self, _: RunId<'_>) -> Result<bool> {
            Ok(true)
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let fail_extract = Arc::new(AtomicBool::new(false));
    let stops = Arc::new(Mutex::new(Vec::new()));
    let service = Localizer::open(
        dir.path().join("state"),
        Box::new(ToggleFailMedia {
            fail_extract: Arc::clone(&fail_extract),
        }),
        Box::new(RecordingProvider {
            stops: Arc::clone(&stops),
        }),
    )
    .unwrap();
    let j1 = draft(dir.path(), &service);
    let j2 = draft(dir.path(), &service);
    let batch = BatchSettings {
        domain: "AI".into(),
        audience: "Beginners".into(),
        source_lang: SourceLanguage::En,
        target_lang: Language::Vi,
        profile: Profile::Balanced,
        privacy: Privacy::Internal,
        max_minutes: 30,
        max_cu: 5.0,
        glossary: String::new(),
        simulated_consent: true,
        scenario: Scenario::Normal,
        dub_voice: false,
        rewrite_enabled: false,
    };
    service
        .enqueue_batch(&[j1.id.clone(), j2.id.clone()], batch)
        .unwrap();

    // Let j1 start & prepare cleanly, then break audio extraction before j2 prepares on handoff.
    service.advance().unwrap();
    assert_eq!(service.get(&j1.id).unwrap().status, Status::Running);
    fail_extract.store(true, Ordering::SeqCst);

    for _ in 0..20 {
        {
            let db = service.connection().unwrap();
            for mut record in Localizer::records(&db).unwrap() {
                if record.job.status == Status::Running {
                    record.job.updated_at = now() - 2000;
                    db.execute(
                        "UPDATE jobs SET record=?2 WHERE id=?1",
                        params![record.job.id, serde_json::to_string(&record).unwrap()],
                    )
                    .unwrap();
                }
            }
        }
        service.advance().unwrap();
        if service.get(&j1.id).unwrap().status == Status::Review
            && service.get(&j2.id).unwrap().status == Status::Failed
        {
            break;
        }
    }

    assert_eq!(service.get(&j1.id).unwrap().status, Status::Review);
    assert_eq!(service.get(&j2.id).unwrap().status, Status::Failed);
    assert_eq!(service.get(&j2.id).unwrap().cleanup, Cleanup::Stopped);
    assert_eq!(
        stops.lock().unwrap().len(),
        1,
        "handed-off session must be stopped when next queued job fails prepare"
    );
}

#[test]
fn batch_fault_isolation_continues_to_next_queued_job_on_failure() {
    use std::sync::{Arc, Mutex};

    struct FlakyProvider {
        fail_job_id: String,
        stops: Arc<Mutex<Vec<String>>>,
    }

    impl InferenceProvider for FlakyProvider {
        fn name(&self) -> &'static str {
            "Flaky"
        }

        fn start(&self, _: RunId<'_>) -> Result<()> {
            Ok(())
        }

        fn next_batch(&self, request: BatchRequest<'_>) -> Result<Batch> {
            if request.run.job_id == self.fail_job_id && request.checkpoint == 2 {
                return Err(Error::Invalid("simulated step failure".into()));
            }
            MockColab.next_batch(request)
        }

        fn stop(&self, run: RunId<'_>) -> Result<bool> {
            self.stops.lock().unwrap().push(run.job_id.into());
            Ok(true)
        }

        fn reconcile(&self, _: RunId<'_>) -> Result<bool> {
            Ok(true)
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let stops = Arc::new(Mutex::new(Vec::new()));
    let service = Localizer::open(
        dir.path().join("state"),
        Box::new(FakeMedia),
        Box::new(FlakyProvider {
            fail_job_id: "placeholder".into(),
            stops: Arc::clone(&stops),
        }),
    )
    .unwrap();
    let j1 = draft(dir.path(), &service);
    let j2 = draft(dir.path(), &service);
    let j3 = draft(dir.path(), &service);
    drop(service);

    let service = Localizer::open(
        dir.path().join("state"),
        Box::new(FakeMedia),
        Box::new(FlakyProvider {
            fail_job_id: j1.id.clone(),
            stops: Arc::clone(&stops),
        }),
    )
    .unwrap();
    let batch = BatchSettings {
        domain: "AI".into(),
        audience: "Beginners".into(),
        source_lang: SourceLanguage::En,
        target_lang: Language::Vi,
        profile: Profile::Balanced,
        privacy: Privacy::Internal,
        max_minutes: 30,
        max_cu: 5.0,
        glossary: String::new(),
        simulated_consent: true,
        scenario: Scenario::Normal,
        dub_voice: false,
        rewrite_enabled: false,
    };
    service
        .enqueue_batch(&[j1.id.clone(), j2.id.clone(), j3.id.clone()], batch)
        .unwrap();

    for _ in 0..50 {
        {
            let db = service.connection().unwrap();
            for mut record in Localizer::records(&db).unwrap() {
                if record.job.status == Status::Running {
                    record.job.updated_at = now() - 2000;
                    db.execute(
                        "UPDATE jobs SET record=?2 WHERE id=?1",
                        params![record.job.id, serde_json::to_string(&record).unwrap()],
                    )
                    .unwrap();
                }
            }
        }
        service.advance().unwrap();
        if service.get(&j1.id).unwrap().status == Status::Failed
            && service.get(&j2.id).unwrap().status == Status::Review
            && service.get(&j3.id).unwrap().status == Status::Review
        {
            break;
        }
    }

    assert_eq!(service.get(&j1.id).unwrap().status, Status::Failed);
    assert_eq!(service.get(&j1.id).unwrap().cleanup, Cleanup::Stopped);
    assert_eq!(service.get(&j2.id).unwrap().status, Status::Review);
    assert_eq!(service.get(&j3.id).unwrap().status, Status::Review);
    assert_eq!(stops.lock().unwrap().len(), 2);
}

#[test]
fn live_batch_pre_prepares_next_queued_job_during_advance() {
    struct LiveMockProvider;

    impl InferenceProvider for LiveMockProvider {
        fn name(&self) -> &'static str {
            "LiveMock"
        }

        fn is_live(&self) -> bool {
            true
        }

        fn start(&self, _: RunId<'_>) -> Result<()> {
            Ok(())
        }

        fn next_batch(&self, request: BatchRequest<'_>) -> Result<Batch> {
            assert!(
                request.has_more_queued || request.checkpoint > 0,
                "expected has_more_queued signal"
            );
            MockColab.next_batch(request)
        }

        fn stop(&self, _: RunId<'_>) -> Result<bool> {
            Ok(true)
        }

        fn reconcile(&self, _: RunId<'_>) -> Result<bool> {
            Ok(true)
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let service = Localizer::open(
        dir.path().join("state"),
        Box::new(FakeMedia),
        Box::new(LiveMockProvider),
    )
    .unwrap();
    let j1 = draft(dir.path(), &service);
    let j2 = draft(dir.path(), &service);
    let batch = BatchSettings {
        domain: "AI".into(),
        audience: "Beginners".into(),
        source_lang: SourceLanguage::En,
        target_lang: Language::Vi,
        profile: Profile::Balanced,
        privacy: Privacy::Internal,
        max_minutes: 30,
        max_cu: 5.0,
        glossary: String::new(),
        simulated_consent: true,
        scenario: Scenario::Normal,
        dub_voice: false,
        rewrite_enabled: false,
    };
    service
        .enqueue_batch(&[j1.id.clone(), j2.id.clone()], batch)
        .unwrap();

    // First advance starts & prepares j1.
    service.advance().unwrap();
    assert_eq!(service.get(&j1.id).unwrap().status, Status::Running);
    assert!(!service.get(&j2.id).unwrap().prepared);

    // Second advance MUST NOT be blocked by the 1450ms mock throttle, and MUST pre-prepare j2 in parallel!
    service.advance().unwrap();
    assert_eq!(service.get(&j1.id).unwrap().completed_steps, 1);
    assert_eq!(service.get(&j2.id).unwrap().status, Status::Queued);
    assert!(
        service.get(&j2.id).unwrap().prepared,
        "j2 should be pre-prepared while j1 runs on live provider"
    );
}
