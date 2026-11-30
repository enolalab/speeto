use crate::model::{Finding, Segment};
use crate::provider::{Batch, BatchRequest, InferenceProvider, MockColab, RunId};
use crate::{Error, Result};
use serde::Deserialize;
use serde_json::json;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

const WORKER_SCRIPT: &str = include_str!("colab_worker.py");

#[derive(Clone, Debug)]
pub struct ColabConfig {
    pub binary: PathBuf,
    pub gpu_candidates: Vec<String>,
    pub session_config: Option<PathBuf>,
    pub asr_model: String,
    pub llm_model: String,
    pub exec_timeout_secs: u64,
}

impl Default for ColabConfig {
    fn default() -> Self {
        let gpu_candidates = match std::env::var("FRAMEWISE_COLAB_GPU") {
            Ok(value) if !value.trim().is_empty() => value
                .split(',')
                .map(|item| item.trim().to_string())
                .filter(|item| !item.is_empty())
                .collect(),
            _ => vec!["L4".into(), "T4".into()],
        };
        Self {
            binary: find_colab_binary().unwrap_or_else(|| PathBuf::from("colab")),
            gpu_candidates,
            session_config: None,
            asr_model: "large-v3-turbo".into(),
            llm_model: "Qwen/Qwen2.5-7B-Instruct".into(),
            exec_timeout_secs: 240,
        }
    }
}

pub fn find_colab_binary() -> Option<PathBuf> {
    if let Some(custom) = std::env::var_os("FRAMEWISE_COLAB") {
        let path = PathBuf::from(custom);
        if path.is_file() {
            return Some(path);
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let candidate = PathBuf::from(home).join(".local/bin/colab");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let candidate = dir.join(if cfg!(windows) { "colab.exe" } else { "colab" });
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[derive(Clone, Debug, Default)]
pub struct ColabCli {
    config: ColabConfig,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkerResult {
    segments: Vec<Segment>,
    findings: Vec<Finding>,
}

impl ColabCli {
    pub fn new(config: ColabConfig) -> Self {
        Self { config }
    }

    fn verbose() -> bool {
        std::env::var_os("FRAMEWISE_COLAB_VERBOSE").is_some()
    }

    fn session_name(run: &RunId<'_>) -> String {
        let clean: String = run
            .attempt_id
            .chars()
            .filter(|ch| ch.is_ascii_alphanumeric())
            .take(12)
            .collect();
        let suffix = if clean.is_empty() { "run" } else { &clean };
        format!("fw-{suffix}")
    }

    fn remote_dir(job_id: &str) -> String {
        let clean: String = job_id
            .chars()
            .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
            .take(48)
            .collect();
        let suffix = if clean.is_empty() { "job" } else { &clean };
        format!("/content/framewise/{suffix}")
    }

    fn run_cli(
        &self,
        args: &[String],
        stdin_data: Option<&str>,
        extra_env: &[(&str, &str)],
    ) -> Result<(String, String)> {
        let mut command = Command::new(&self.config.binary);
        for (key, value) in extra_env {
            command.env(key, value);
        }
        if let Some(cfg) = &self.config.session_config {
            command.arg("--config").arg(cfg);
        }
        command.args(args);
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        if stdin_data.is_some() {
            command.stdin(Stdio::piped());
        } else {
            command.stdin(Stdio::null());
        }

        let mut child = command.spawn().map_err(|error| {
            Error::Invalid(format!(
                "Không thể chạy Colab CLI ({}): {error}",
                self.config.binary.display()
            ))
        })?;
        if let Some(input) = stdin_data {
            if let Some(mut pipe) = child.stdin.take() {
                pipe.write_all(input.as_bytes())?;
            }
        }
        let output = child.wait_with_output()?;
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        if Self::verbose() {
            for line in stdout.lines() {
                if line.starts_with("[fw:") || line.contains("Session READY") {
                    eprintln!("{line}");
                }
            }
        }
        if !output.status.success() {
            let detail = if stderr.trim().is_empty() {
                stdout.trim()
            } else {
                stderr.trim()
            };
            if Self::verbose() {
                eprintln!("[colab:error] {detail}");
            }
            let summary = if detail.contains("Service Unavailable") || detail.contains("503") {
                "Google Colab đang tạm quá tải hoặc hết slot GPU (503 Service Unavailable). Hãy thử lại sau 15–30 giây.".to_string()
            } else if detail.contains("TooManyAssignmentsError") {
                "Tài khoản Colab đang chạm giới hạn phiên đồng thời. Hãy đóng phiên cũ rồi thử lại."
                    .to_string()
            } else {
                let last_line = detail
                    .lines()
                    .rev()
                    .find(|line| {
                        let trimmed = line.trim();
                        !trimmed.is_empty()
                            && !trimmed.starts_with('╰')
                            && !trimmed.starts_with('│')
                    })
                    .unwrap_or(detail);
                format!("Colab CLI lỗi ({}): {last_line}", output.status)
            };
            return Err(Error::Invalid(summary));
        }
        Ok((stdout, stderr))
    }

    fn upload_file(&self, session: &str, local: &Path, remote: &str) -> Result<()> {
        let local_str = local
            .to_str()
            .ok_or_else(|| Error::Invalid("Đường dẫn tệp tải lên không hợp lệ.".into()))?;
        self.run_cli(
            &[
                "upload".into(),
                "-s".into(),
                session.into(),
                local_str.into(),
                remote.into(),
            ],
            None,
            &[],
        )?;
        Ok(())
    }

    fn exec_stage(&self, session: &str, remote_dir: &str, stage: &str) -> Result<String> {
        let runner = concat!(
            "import os\n",
            "os.environ.setdefault('HF_TOKEN', '')\n",
            "_fw_path = os.path.join(os.environ['FW_DIR'], 'worker.py')\n",
            "with open(_fw_path, 'r', encoding='utf-8') as _fw_f:\n",
            "    _fw_code = _fw_f.read()\n",
            "exec(compile(_fw_code, _fw_path, 'exec'), globals())\n",
        );
        let args = vec![
            "exec".into(),
            "-s".into(),
            session.into(),
            "--timeout".into(),
            self.config.exec_timeout_secs.to_string(),
            "--env".into(),
            format!("FW_DIR={remote_dir}"),
            "--env".into(),
            format!("FW_STAGE={stage}"),
        ];
        let marker = format!("[fw:done:{stage}]");
        for attempt in 0..2 {
            match self.run_cli(&args, Some(runner), &[]) {
                Ok((stdout, _)) if stdout.contains(&marker) => return Ok(stdout),
                Ok((stdout, stderr)) => {
                    let transient = stdout.contains("Connection was lost")
                        || stderr.contains("Connection was lost")
                        || stdout.contains("TimeoutError")
                        || stderr.contains("TimeoutError")
                        || stderr.contains("timed out");
                    if attempt == 0 && transient {
                        let _ = self.run_cli(
                            &["restart-kernel".into(), "-s".into(), session.into()],
                            None,
                            &[],
                        );
                        continue;
                    }
                    if Self::verbose() {
                        eprintln!(
                            "[colab:stage-failed:{stage}]\nstdout: {stdout}\nstderr: {stderr}"
                        );
                    }
                    return Err(Error::Invalid(format!(
                        "Bước Colab '{stage}' kết thúc nhưng không có dấu xác nhận hoàn tất."
                    )));
                }
                Err(Error::Invalid(message))
                    if attempt == 0
                        && (message.contains("Connection was lost")
                            || message.contains("TimeoutError")
                            || message.contains("timed out")) =>
                {
                    let _ = self.run_cli(
                        &["restart-kernel".into(), "-s".into(), session.into()],
                        None,
                        &[],
                    );
                }
                Err(error) => return Err(error),
            }
        }
        Err(Error::Invalid(format!(
            "Không thể hoàn tất bước Colab '{stage}' sau khi kết nối lại kernel."
        )))
    }
}

impl InferenceProvider for ColabCli {
    fn name(&self) -> &'static str {
        "Google Colab CLI"
    }

    fn is_live(&self) -> bool {
        true
    }

    fn start(&self, run: RunId<'_>) -> Result<()> {
        let session = Self::session_name(&run);
        let fast_retry = [
            ("COLAB_CLI_ASSIGN_RETRIES", "2"),
            ("COLAB_CLI_RETRY_BACKOFF", "5"),
        ];
        if self.config.gpu_candidates.is_empty() {
            self.run_cli(&["new".into(), "-s".into(), session], None, &fast_retry)?;
            return Ok(());
        }
        let mut last_error = None;
        for gpu in &self.config.gpu_candidates {
            if Self::verbose() {
                eprintln!("[colab:start] Requesting GPU {gpu} for session {session}...");
            }
            let args = vec![
                "new".into(),
                "-s".into(),
                session.clone(),
                "--gpu".into(),
                gpu.clone(),
            ];
            match self.run_cli(&args, None, &fast_retry) {
                Ok(_) => return Ok(()),
                Err(error) => last_error = Some(error),
            }
        }
        Err(last_error
            .unwrap_or_else(|| Error::Unavailable("Không thể cấp phát phiên Google Colab.")))
    }

    fn next_batch(&self, request: BatchRequest<'_>) -> Result<Batch> {
        let session = Self::session_name(&request.run);
        let remote_dir = Self::remote_dir(request.run.job_id);
        match request.checkpoint {
            0 => {
                let mkdir_script = format!(
                    "import os, torch\nos.makedirs({remote_dir:?}, exist_ok=True)\nvram = torch.cuda.get_device_properties(0).total_memory / (1024**3) if torch.cuda.is_available() else 0.0\nprint(f'[fw:gpu] vram={{vram:.1f}}GiB need_bnb={{int(vram < 20.0)}}')\n"
                );
                let (probe_out, _) = self.run_cli(
                    &[
                        "exec".into(),
                        "-s".into(),
                        session.clone(),
                        "--timeout".into(),
                        "60".into(),
                    ],
                    Some(&mkdir_script),
                    &[],
                )?;
                let need_bnb = probe_out.contains("need_bnb=1")
                    && !matches!(request.settings.profile, crate::model::Profile::Economy);

                self.upload_file(
                    &session,
                    request.audio_artifact,
                    &format!("{remote_dir}/audio.flac"),
                )?;

                let mut config_file = tempfile::NamedTempFile::new()?;
                let payload = json!({
                    "jobId": request.run.job_id,
                    "title": request.settings.title,
                    "domain": request.settings.domain,
                    "audience": request.settings.audience,
                    "sourceLang": request.settings.source_lang,
                    "targetLang": request.settings.target_lang,
                    "sourceIso": request.settings.source_lang.whisper_code(),
                    "targetIso": request.settings.target_lang.iso_code(),
                    "sourceName": request.settings.source_lang.english_name(),
                    "targetName": request.settings.target_lang.english_name(),
                    "profile": request.settings.profile,
                    "glossary": request.settings.glossary,
                    "durationMs": request.duration_ms,
                    "source": request.source,
                    "asrModel": self.config.asr_model,
                    "llmModel": self.config.llm_model,
                });
                serde_json::to_writer_pretty(config_file.as_file_mut(), &payload)?;
                config_file.as_file().sync_all()?;
                self.upload_file(
                    &session,
                    config_file.path(),
                    &format!("{remote_dir}/config.json"),
                )?;

                let mut worker_file = tempfile::NamedTempFile::new()?;
                worker_file.write_all(WORKER_SCRIPT.as_bytes())?;
                worker_file.as_file().sync_all()?;
                self.upload_file(
                    &session,
                    worker_file.path(),
                    &format!("{remote_dir}/worker.py"),
                )?;

                // Install faster-whisper (Silero VAD + word timestamps for exact speech-onset sync)
                // and bitsandbytes when 4-bit quantization is needed on 16 GiB GPUs.
                let mut packages: Vec<String> = Vec::new();
                if request.source.is_empty() {
                    // This release still passes the metadata_errors argument removed in PyAV 19.
                    packages.extend(["faster-whisper==1.2.1".into(), "av<19".into()]);
                }
                if request.settings.source_lang == crate::model::SourceLanguage::Auto {
                    packages.push("langdetect==1.0.9".into());
                }
                if need_bnb {
                    packages.push("bitsandbytes".into());
                }
                if !packages.is_empty() {
                    let mut args = vec!["install".into(), "-s".into(), session];
                    args.extend(packages);
                    let _ = self.run_cli(&args, None, &[]);
                }
                Ok(Batch::Checkpoint)
            }
            1 => {
                self.exec_stage(&session, &remote_dir, "asr")?;
                Ok(Batch::Checkpoint)
            }
            2 => {
                self.exec_stage(&session, &remote_dir, "translate")?;
                Ok(Batch::Checkpoint)
            }
            3 => {
                self.exec_stage(&session, &remote_dir, "qa")?;
                Ok(Batch::Checkpoint)
            }
            4 => {
                self.exec_stage(&session, &remote_dir, "rewrite")?;
                Ok(Batch::Checkpoint)
            }
            _ => {
                self.exec_stage(&session, &remote_dir, "finalize")?;
                let temp_dir = tempfile::tempdir()?;
                let local_result = temp_dir.path().join("result.json");
                let local_str = local_result
                    .to_str()
                    .ok_or_else(|| Error::Invalid("Đường dẫn kết quả tạm không hợp lệ.".into()))?;
                self.run_cli(
                    &[
                        "download".into(),
                        "-s".into(),
                        session,
                        format!("{remote_dir}/result.json"),
                        local_str.into(),
                    ],
                    None,
                    &[],
                )?;
                let raw = fs::read_to_string(&local_result)?;
                let parsed: WorkerResult = serde_json::from_str(&raw)?;
                if parsed.segments.is_empty() {
                    return Err(Error::Invalid(
                        "Worker Colab trả về danh sách phụ đề rỗng.".into(),
                    ));
                }
                Ok(Batch::Review {
                    segments: parsed.segments,
                    findings: parsed.findings,
                })
            }
        }
    }

    fn stop(&self, run: RunId<'_>) -> Result<bool> {
        let session = Self::session_name(&run);
        match self.run_cli(&["stop".into(), "-s".into(), session], None, &[]) {
            Ok(_) => Ok(true),
            Err(Error::Invalid(message))
                if message.contains("not found") || message.contains("No active") =>
            {
                Ok(true)
            }
            Err(_) => Ok(false),
        }
    }

    fn reconcile(&self, run: RunId<'_>) -> Result<bool> {
        let session = Self::session_name(&run);
        let (listing, _) = self.run_cli(&["sessions".into()], None, &[])?;
        if !listing.contains(&session) {
            return Ok(true);
        }
        self.stop(run)
    }
}

/// Switches cleanly between real Google Colab CLI and MockColab at runtime.
pub struct SwitchableProvider {
    colab: Option<ColabCli>,
    mock: MockColab,
    live: AtomicBool,
}

impl SwitchableProvider {
    pub fn detect() -> Self {
        let binary = find_colab_binary();
        let colab = binary.map(|path| {
            ColabCli::new(ColabConfig {
                binary: path,
                ..ColabConfig::default()
            })
        });
        let preferred = std::env::var("FRAMEWISE_PROVIDER")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let live = match preferred.as_str() {
            "mock" => false,
            "colab" => colab.is_some(),
            _ => colab.is_some(),
        };
        Self {
            colab,
            mock: MockColab,
            live: AtomicBool::new(live),
        }
    }

    pub fn with_colab(colab: Option<ColabCli>, live: bool) -> Self {
        let effective = live && colab.is_some();
        Self {
            colab,
            mock: MockColab,
            live: AtomicBool::new(effective),
        }
    }

    fn active(&self) -> &dyn InferenceProvider {
        if self.live.load(Ordering::Relaxed) {
            if let Some(colab) = &self.colab {
                return colab;
            }
        }
        &self.mock
    }
}

impl InferenceProvider for SwitchableProvider {
    fn name(&self) -> &'static str {
        self.active().name()
    }

    fn is_live(&self) -> bool {
        self.colab.is_some() && self.live.load(Ordering::Relaxed)
    }

    fn can_toggle_live(&self) -> bool {
        self.colab.is_some()
    }

    fn set_live(&self, live: bool) -> bool {
        if live && self.colab.is_none() {
            return false;
        }
        self.live.store(live, Ordering::Relaxed);
        true
    }

    fn start(&self, run: RunId<'_>) -> Result<()> {
        self.active().start(run)
    }

    fn next_batch(&self, request: BatchRequest<'_>) -> Result<Batch> {
        self.active().next_batch(request)
    }

    fn stop(&self, run: RunId<'_>) -> Result<bool> {
        self.active().stop(run)
    }

    fn reconcile(&self, run: RunId<'_>) -> Result<bool> {
        self.active().reconcile(run)
    }
}
