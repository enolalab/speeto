use localizer_core::colab::{ColabCli, ColabConfig};
use localizer_core::media::{Ffmpeg, MediaProcessor, ProbedMedia};
use localizer_core::model::{
    Action, Cleanup, ExportFormat, Finding, Language, Media, Segment, SourceLanguage, Status,
};
use localizer_core::provider::{Batch, BatchRequest, InferenceProvider, RunId, STEPS};
use localizer_core::{Error, Localizer, Result};
use serde::Deserialize;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

struct PyAvMedia;

impl MediaProcessor for PyAvMedia {
    fn available(&self) -> (bool, bool) {
        (true, true)
    }

    fn probe(&self, path: &Path) -> Result<ProbedMedia> {
        let script = r#"
import av, json, os, sys
p = sys.argv[1]
inp = av.open(p)
dur_ms = int(round((inp.duration / av.time_base) * 1000)) if inp.duration else 0
audio_tracks = sum(1 for s in inp.streams if s.type == "audio")
video = any(s.type == "video" for s in inp.streams)
inp.close()
print(json.dumps({
    "file_name": os.path.basename(p),
    "duration_ms": dur_ms,
    "bytes": os.path.getsize(p),
    "video": video,
    "audio_tracks": audio_tracks,
}))
"#;
        let output = Command::new("python3")
            .args(["-c", script])
            .arg(path)
            .output()?;
        if !output.status.success() {
            return Err(Error::Invalid(format!(
                "PyAV probe failed: {}",
                String::from_utf8_lossy(&output.stderr)
            )));
        }
        let value: serde_json::Value = serde_json::from_slice(&output.stdout)?;
        let media = Media {
            file_name: value["file_name"].as_str().unwrap_or("media").to_string(),
            duration_ms: value["duration_ms"].as_u64().unwrap_or(0),
            bytes: value["bytes"].as_u64().unwrap_or(0),
            video: value["video"].as_bool().unwrap_or(false),
            audio_tracks: value["audio_tracks"].as_u64().unwrap_or(0) as usize,
        };
        Ok((media, Vec::new()))
    }

    fn extract_audio(&self, source: &Path, output: &Path) -> Result<()> {
        let script = r#"
import av, sys
src, dst = sys.argv[1], sys.argv[2]
inp = av.open(src)
out = av.open(dst, mode="w", format="flac")
stream = out.add_stream("flac", rate=16000)
stream.layout = "mono"
resampler = av.AudioResampler(format="s16", layout="mono", rate=16000)
for frame in inp.decode(audio=0):
    for rframe in resampler.resample(frame):
        rframe.pts = None
        for packet in stream.encode(rframe):
            out.mux(packet)
for packet in stream.encode(None):
    out.mux(packet)
out.close()
inp.close()
"#;
        let out = Command::new("python3")
            .args(["-c", script])
            .arg(source)
            .arg(output)
            .output()?;
        if !out.status.success() {
            return Err(Error::Invalid(format!(
                "PyAV extract_audio failed: {}",
                String::from_utf8_lossy(&out.stderr)
            )));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedResult {
    segments: Vec<Segment>,
    findings: Vec<Finding>,
}

struct ReplayProvider(PathBuf);

impl InferenceProvider for ReplayProvider {
    fn name(&self) -> &'static str {
        "Colab Result Replay"
    }
    fn start(&self, _: RunId<'_>) -> Result<()> {
        Ok(())
    }
    fn next_batch(&self, request: BatchRequest<'_>) -> Result<Batch> {
        if request.checkpoint + 1 < STEPS {
            return Ok(Batch::Checkpoint);
        }
        let raw = fs::read_to_string(&self.0)?;
        let parsed: SavedResult = serde_json::from_str(&raw)?;
        Ok(Batch::Review {
            segments: parsed.segments,
            findings: parsed.findings,
            dub_audio: None,
        })
    }
    fn stop(&self, _: RunId<'_>) -> Result<bool> {
        Ok(true)
    }
    fn reconcile(&self, _: RunId<'_>) -> Result<bool> {
        Ok(true)
    }
}

const STEP_NAMES: [&str; 6] = [
    "Chuẩn bị dữ liệu",
    "Nhận dạng giọng nói (ASR)",
    "Dịch sang ngôn ngữ đầu ra",
    "Kiểm tra bản dịch (QA)",
    "Biên tập bài giảng",
    "Lưu kết quả",
];

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();
    if args.len() < 3 {
        eprintln!("Usage: colab_e2e <media_path> <output_dir> [title] [--replay <result.json>]");
        std::process::exit(2);
    }
    let media_path = PathBuf::from(&args[1]);
    let output_dir = PathBuf::from(&args[2]);
    let mut custom_title = None;
    let mut replay_path = None;
    let mut i = 3;
    while i < args.len() {
        if args[i] == "--replay" && i + 1 < args.len() {
            replay_path = Some(PathBuf::from(&args[i + 1]));
            i += 2;
        } else if custom_title.is_none() {
            custom_title = Some(args[i].clone());
            i += 1;
        } else {
            i += 1;
        }
    }

    let state_dir = output_dir.join("state");
    let export_dir = output_dir.join("exports");
    fs::create_dir_all(&export_dir)?;

    let ffmpeg = Ffmpeg::default();
    let (has_ffmpeg, has_ffprobe) = ffmpeg.available();
    let media_processor: Box<dyn MediaProcessor> = if has_ffmpeg && has_ffprobe {
        println!("[e2e] MediaProcessor: Ffmpeg");
        Box::new(ffmpeg)
    } else {
        println!("[e2e] MediaProcessor: PyAvMedia (local ffmpeg/ffprobe not found)");
        Box::new(PyAvMedia)
    };

    let provider: Box<dyn InferenceProvider> = if let Some(path) = replay_path {
        println!("[e2e] Provider: Replay from {}", path.display());
        Box::new(ReplayProvider(path))
    } else {
        let colab_config = ColabConfig {
            session_config: Some(output_dir.join("colab_sessions.json")),
            ..ColabConfig::default()
        };
        println!(
            "[e2e] Provider: Google Colab CLI ({}, gpu={:?}, asr={}, llm={})",
            colab_config.binary.display(),
            colab_config.gpu_candidates,
            colab_config.asr_model,
            colab_config.llm_model
        );
        Box::new(ColabCli::new(colab_config))
    };

    let service = Localizer::open(state_dir, media_processor, provider)?;
    let started = Instant::now();

    let mut job = service.import(&media_path)?;
    println!(
        "[e2e] Imported job {} ({}, {:.1}s, {} bytes)",
        job.id,
        job.media.file_name,
        job.media.duration_ms as f64 / 1000.0,
        job.media.bytes
    );

    let mut settings = job.settings.clone();
    if let Some(title) = custom_title {
        settings.title = title;
    }
    settings.domain = "Trí tuệ nhân tạo & Học máy".into();
    settings.audience = "Người mới bắt đầu".into();
    if matches!(
        settings.source_lang,
        SourceLanguage::Auto | SourceLanguage::En
    ) && settings.target_lang == Language::Vi
    {
        settings.glossary = [
            "machine learning → học máy",
            "supervised learning → học có giám sát",
            "unsupervised learning → học không giám sát",
            "neural network → mạng nơ-ron",
            "deep learning → học sâu",
            "AI → AI (Trí tuệ nhân tạo)",
        ]
        .join("\n");
    }
    println!(
        "[e2e] Languages: {} → {}",
        settings.source_lang.code(),
        settings.target_lang.code()
    );
    settings.simulated_consent = true;
    job = service.settings(&job.id, settings)?;

    let t_prep = Instant::now();
    job = service.prepare(&job.id)?;
    println!(
        "[e2e] Prepared 16kHz mono FLAC in CAS ({:.2}s)",
        t_prep.elapsed().as_secs_f64()
    );

    let t_start = Instant::now();
    println!("[e2e] Starting inference session...");
    job = service.action(&job.id, Action::Start)?;
    println!(
        "[e2e] Session started (status={:?}, {:.1}s)",
        job.status,
        t_start.elapsed().as_secs_f64()
    );

    while job.status == Status::Running {
        let step_idx = job.completed_steps;
        let step_name = STEP_NAMES.get(step_idx).copied().unwrap_or("...");
        println!(
            "[e2e] Running step {}/{}: {}",
            step_idx + 1,
            STEP_NAMES.len(),
            step_name
        );
        thread::sleep(Duration::from_millis(1500));
        let t_step = Instant::now();
        service.advance()?;
        job = service.get(&job.id)?;
        println!(
            "[e2e] Step {} done in {:.1}s -> status={:?}, cleanup={:?}, completed={}/{}",
            step_idx + 1,
            t_step.elapsed().as_secs_f64(),
            job.status,
            job.cleanup,
            job.completed_steps,
            STEP_NAMES.len()
        );
    }

    if job.cleanup == Cleanup::Pending {
        println!("[e2e] Reconciling remote Colab session...");
        job = service.action(&job.id, Action::Reconcile)?;
        println!(
            "[e2e] Reconciled -> status={:?}, cleanup={:?}",
            job.status, job.cleanup
        );
    }

    if job.status != Status::Review {
        eprintln!(
            "[e2e] Job did not reach Review: status={:?}, message={:?}",
            job.status, job.message
        );
        std::process::exit(1);
    }

    println!(
        "\n[e2e] SUCCESS in {:.1}s! Segments: {}, Findings: {}",
        started.elapsed().as_secs_f64(),
        job.segments.len(),
        job.findings.len()
    );

    for format in [
        ExportFormat::Srt,
        ExportFormat::Vtt,
        ExportFormat::Markdown,
        ExportFormat::Json,
        ExportFormat::Narration,
    ] {
        let preview = service.export(&job.id, format)?;
        service.save_export(&job.id, format, &export_dir)?;
        println!(
            "[e2e] Exported {} ({} bytes, {} open warnings)",
            preview.filename,
            preview.content.len(),
            preview.warnings
        );
    }

    println!("\n=== SAMPLE SEGMENTS (first 5) ===");
    for seg in job.segments.iter().take(5) {
        println!(
            "[{} -> {}] {}",
            localizer_core::export::clock(seg.start_ms, '.'),
            localizer_core::export::clock(seg.end_ms, '.'),
            seg.id
        );
        println!("  Source: {}", seg.source);
        println!("  {}: {}", job.settings.target_lang.code(), seg.translation);
        println!("  RW: {}", seg.rewrite);
        if let Some(add) = &seg.addition {
            println!("  +:  {}", add);
        }
    }

    println!("\n=== QA FINDINGS ({}) ===", job.findings.len());
    for f in &job.findings {
        println!(
            "  [{}] ({}) {} — {}",
            f.level, f.segment_id, f.title, f.detail
        );
    }

    Ok(())
}
