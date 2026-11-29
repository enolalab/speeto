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
