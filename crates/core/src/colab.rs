use crate::model::{ColabReload, Finding, Segment, DEFAULT_DRIVE_FOLDER};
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
const DEFAULT_ASR_MODEL: &str = "large-v3-turbo";
const DEFAULT_LLM_MODEL: &str = "google/gemma-4-12B-it";
const DEFAULT_DRIVE_DIR: &str = "/content/drive/MyDrive/Speeto";

#[derive(Clone, Debug)]
pub struct ColabConfig {
    pub binary: PathBuf,
    pub gpu_candidates: Vec<String>,
    pub session_config: Option<PathBuf>,
    pub asr_model: String,
    pub llm_model: String,
    pub hf_token: Option<String>,
    pub drive_dir: String,
    pub drive_enabled: bool,
    pub drive_folder: String,
    pub rclone_config: Option<PathBuf>,
    pub exec_timeout_secs: u64,
}

impl Default for ColabConfig {
    fn default() -> Self {
        let gpu_candidates = match std::env::var("SPEETO_COLAB_GPU") {
            Ok(value) if !value.trim().is_empty() => value
                .split(',')
                .map(|item| item.trim().to_string())
                .filter(|item| !item.is_empty())
                .collect(),
            _ => vec!["L4".into(), "T4".into()],
        };
        let asr_model =
            env_non_empty("SPEETO_ASR_MODEL").unwrap_or_else(|| DEFAULT_ASR_MODEL.to_string());
        let llm_model =
            env_non_empty("SPEETO_LLM_MODEL").unwrap_or_else(|| DEFAULT_LLM_MODEL.to_string());
        let drive_dir =
            env_non_empty("SPEETO_DRIVE_DIR").unwrap_or_else(|| DEFAULT_DRIVE_DIR.to_string());
        let exec_timeout_secs = env_non_empty("SPEETO_COLAB_TIMEOUT")
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|&secs| secs >= 60)
            .unwrap_or(420);
        Self {
            binary: find_colab_binary().unwrap_or_else(|| PathBuf::from("colab")),
            gpu_candidates,
            session_config: None,
            asr_model,
            llm_model,
            hf_token: resolve_hf_token(),
            drive_dir,
            drive_enabled: false,
            drive_folder: DEFAULT_DRIVE_FOLDER.to_string(),
            rclone_config: None,
            exec_timeout_secs,
        }
    }
}

fn env_non_empty(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

pub fn resolve_hf_token_with_source() -> Option<(String, String)> {
    if let Some(token) = env_non_empty("SPEETO_HF_TOKEN") {
        return Some((token, "SPEETO_HF_TOKEN".into()));
    }
    if let Some(token) = env_non_empty("HF_TOKEN") {
        return Some((token, "HF_TOKEN".into()));
    }
    if let Some(token) = crate::secrets::get_secret(crate::secrets::HF_TOKEN_KEY) {
        let trimmed = token.trim().to_string();
        if !trimmed.is_empty() {
            return Some((trimmed, crate::secrets::os_store_label().into()));
        }
    }
    let mut legacy_candidates: Vec<PathBuf> = Vec::new();
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        legacy_candidates.push(PathBuf::from(xdg).join("speeto").join("hf_token"));
    }
    if let Some(home) = std::env::var_os("HOME") {
        legacy_candidates.push(PathBuf::from(home).join(".config/speeto/hf_token"));
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        legacy_candidates.push(PathBuf::from(appdata).join("speeto").join("hf_token"));
    }
    for path in legacy_candidates {
        if let Ok(raw) = fs::read_to_string(&path) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                if crate::secrets::set_secret(crate::secrets::HF_TOKEN_KEY, trimmed).is_ok() {
                    let _ = fs::remove_file(&path);
                    return Some((trimmed.to_string(), crate::secrets::os_store_label().into()));
                }
                return Some((trimmed.to_string(), "~/.config/speeto/hf_token".into()));
            }
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let hf_cli = PathBuf::from(home).join(".cache/huggingface/token");
        if let Ok(raw) = fs::read_to_string(hf_cli) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                return Some((trimmed.to_string(), "~/.cache/huggingface/token".into()));
            }
        }
    }
    None
}

pub fn resolve_hf_token() -> Option<String> {
    resolve_hf_token_with_source().map(|(token, _)| token)
}

pub fn find_colab_binary_in(root: Option<&Path>) -> Option<PathBuf> {
    if let Some(custom) = std::env::var_os("SPEETO_COLAB") {
        let path = PathBuf::from(custom);
        if path.is_file() {
            return Some(path);
        }
    }
    if let Some(root) = root {
        let name = if cfg!(windows) { "colab.exe" } else { "colab" };
        for candidate in [
            root.join("bin").join(name),
            root.join("tools").join("colab-venv").join("bin").join(name),
        ] {
            if candidate.is_file() {
                return Some(candidate);
            }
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

pub fn find_colab_binary() -> Option<PathBuf> {
    find_colab_binary_in(None)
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
        std::env::var_os("SPEETO_COLAB_VERBOSE").is_some()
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
        format!("/content/speeto/{suffix}")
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
                let wheels_dir = format!("{}/wheels", self.config.drive_dir.trim_end_matches('/'));
                let probe_script = format!(
                    concat!(
                        "import os, re, torch\n",
                        "os.makedirs({remote_dir:?}, exist_ok=True)\n",
                        "vram = torch.cuda.get_device_properties(0).total_memory / (1024**3) if torch.cuda.is_available() else 0.0\n",
                        "tf_ok = False\n",
                        "try:\n",
                        "    import transformers\n",
                        "    parts = [int(x) for x in re.findall(r'\\d+', transformers.__version__)[:3]]\n",
                        "    parts += [0] * (3 - len(parts))\n",
                        "    tf_ok = tuple(parts) >= (5, 10, 1)\n",
                        "except Exception:\n",
                        "    tf_ok = False\n",
                        "has_wheels = os.path.isdir({wheels_dir:?})\n",
                        "print(f'[fw:gpu] vram={{vram:.1f}}GiB need_bnb={{int(vram < 32.0)}} need_tf={{int(not tf_ok)}} has_wheels={{int(has_wheels)}}')\n",
                    ),
                    remote_dir = remote_dir,
                    wheels_dir = wheels_dir,
                );
                let (probe_out, _) = self.run_cli(
                    &[
                        "exec".into(),
                        "-s".into(),
                        session.clone(),
                        "--timeout".into(),
                        "60".into(),
                    ],
                    Some(&probe_script),
                    &[],
                )?;
                let is_gemma4 = self
                    .config
                    .llm_model
                    .to_ascii_lowercase()
                    .contains("gemma-4")
                    || self
                        .config
                        .llm_model
                        .to_ascii_lowercase()
                        .contains("gemma4");
                let need_bnb = probe_out.contains("need_bnb=1");
                let need_tf = is_gemma4 && probe_out.contains("need_tf=1");
                let mut has_wheels = probe_out.contains("has_wheels=1");
                let mut effective_wheels_dir = wheels_dir;

                let rclone_temp = if self.config.drive_enabled {
                    if self
                        .config
                        .rclone_config
                        .as_ref()
                        .is_some_and(|path| path.is_file())
                    {
                        None
                    } else {
                        crate::secrets::get_secret(crate::secrets::RCLONE_CONF_KEY)
                            .and_then(|conf| crate::secrets::temp_secret_file(&conf).ok())
                    }
                } else {
                    None
                };
                let rclone_conf_path = self
                    .config
                    .rclone_config
                    .as_deref()
                    .filter(|path| path.is_file())
                    .or_else(|| rclone_temp.as_ref().map(|tmp| tmp.path()));
                let use_rclone = self.config.drive_enabled && rclone_conf_path.is_some();

                self.upload_file(
                    &session,
                    request.audio_artifact,
                    &format!("{remote_dir}/audio.flac"),
                )?;

                if use_rclone {
                    if let Some(conf_path) = rclone_conf_path {
                        self.upload_file(
                            &session,
                            conf_path,
                            &format!("{remote_dir}/.rclone.conf"),
                        )?;
                        if !has_wheels {
                            let drive_folder = self.config.drive_folder.trim().trim_matches('/');
                            let folder = if drive_folder.is_empty() {
                                DEFAULT_DRIVE_FOLDER
                            } else {
                                drive_folder
                            };
                            let rclone_setup = format!(
                                concat!(
                                    "import io, os, shutil, subprocess, urllib.request, zipfile\n",
                                    "conf = {conf:?}\n",
                                    "if os.path.isfile(conf):\n",
                                    "    os.chmod(conf, 0o600)\n",
                                    "rclone_bin = shutil.which('rclone') or '/usr/local/bin/rclone'\n",
                                    "if not os.path.isfile(rclone_bin):\n",
                                    "    req = urllib.request.Request('https://downloads.rclone.org/rclone-current-linux-amd64.zip', headers={{'User-Agent': 'curl/8.0'}})\n",
                                    "    data = urllib.request.urlopen(req, timeout=60).read()\n",
                                    "    with zipfile.ZipFile(io.BytesIO(data)) as zf:\n",
                                    "        member = next((n for n in zf.namelist() if n.endswith('/rclone')), None)\n",
                                    "        if member:\n",
                                    "            with open('/usr/local/bin/rclone', 'wb') as out:\n",
                                    "                out.write(zf.read(member))\n",
                                    "            os.chmod('/usr/local/bin/rclone', 0o755)\n",
                                    "            rclone_bin = '/usr/local/bin/rclone'\n",
                                    "if os.path.isfile(rclone_bin) and os.path.isfile(conf):\n",
                                    "    remote_wheels = f'speeto-drive:{folder}/wheels'\n",
                                    "    ls = subprocess.run([rclone_bin, '--config', conf, 'lsf', remote_wheels], capture_output=True, text=True, timeout=30)\n",
                                    "    if ls.returncode == 0 and ls.stdout.strip():\n",
                                    "        os.makedirs('/tmp/fw_wheels', exist_ok=True)\n",
                                    "        cp = subprocess.run([rclone_bin, '--config', conf, 'copy', '--transfers', '8', '--fast-list', remote_wheels, '/tmp/fw_wheels'], capture_output=True, text=True, timeout=180)\n",
                                    "        if cp.returncode == 0:\n",
                                    "            print('[fw:wheels] rclone_ready=1')\n",
                                ),
                                conf = format!("{remote_dir}/.rclone.conf"),
                                folder = folder,
                            );
                            if let Ok((out, _)) = self.run_cli(
                                &[
                                    "exec".into(),
                                    "-s".into(),
                                    session.clone(),
                                    "--timeout".into(),
                                    "240".into(),
                                ],
                                Some(&rclone_setup),
                                &[],
                            ) {
                                if out.contains("rclone_ready=1") {
                                    has_wheels = true;
                                    effective_wheels_dir = "/tmp/fw_wheels".to_string();
                                }
                            }
                        }
                    }
                }

                if let Some(token) = &self.config.hf_token {
                    let mut token_file = tempfile::NamedTempFile::new()?;
                    token_file.write_all(token.as_bytes())?;
                    token_file.as_file().sync_all()?;
                    self.upload_file(
                        &session,
                        token_file.path(),
                        &format!("{remote_dir}/.hf_token"),
                    )?;
                }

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
                    "driveDir": self.config.drive_dir,
                    "driveEnabled": self.config.drive_enabled,
                    "driveFolder": self.config.drive_folder,
                    "rcloneRemote": crate::tools::RCLONE_REMOTE_NAME,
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

                // Install faster-whisper (Silero VAD + word timestamps for exact speech-onset sync),
                // transformers>=5.10.1 + accelerate for Gemma 4,
                // and bitsandbytes when 4-bit NF4 quantization is needed (T4/L4).
                let mut packages: Vec<String> = Vec::new();
                if request.source.is_empty() {
                    // This release still passes the metadata_errors argument removed in PyAV 19.
                    packages.extend(["faster-whisper==1.2.1".into(), "av<19".into()]);
                }
                if request.settings.source_lang == crate::model::SourceLanguage::Auto {
                    packages.push("langdetect==1.0.9".into());
                }
                if request.settings.dub_voice {
                    packages.extend(["vieneu".into(), "soundfile".into()]);
                }
                if need_tf {
                    packages.extend(["transformers>=5.10.1".into(), "accelerate".into()]);
                }
                if need_bnb {
                    packages.push("bitsandbytes".into());
                }
                if !packages.is_empty() {
                    if has_wheels {
                        let pkg_json = serde_json::to_string(&packages)?;
                        let install_script = format!(
                            concat!(
                                "import json, shutil, subprocess, sys\n",
                                "pkgs = json.loads({pkg_json:?})\n",
                                "wheels = {wheels_dir:?}\n",
                                "if shutil.which('uv'):\n",
                                "    cmd = ['uv', 'pip', 'install', '--system', '--find-links', wheels] + pkgs\n",
                                "else:\n",
                                "    cmd = [sys.executable, '-m', 'pip', 'install', '-q', '--find-links', wheels] + pkgs\n",
                                "subprocess.run(cmd, check=True)\n",
                                "print('[fw:install] Installed packages using Drive wheelhouse.')\n",
                            ),
                            pkg_json = pkg_json,
                            wheels_dir = effective_wheels_dir,
                        );
                        if let Err(err) = self.run_cli(
                            &[
                                "exec".into(),
                                "-s".into(),
                                session.clone(),
                                "--timeout".into(),
                                "240".into(),
                            ],
                            Some(&install_script),
                            &[],
                        ) {
                            if Self::verbose() {
                                eprintln!("[colab:install] Drive wheelhouse install failed ({err}); falling back to colab install...");
                            }
                            let mut args = vec!["install".into(), "-s".into(), session];
                            args.extend(packages);
                            let res = self.run_cli(&args, None, &[]);
                            if need_tf {
                                res?;
                            }
                        }
                    } else {
                        let mut args = vec!["install".into(), "-s".into(), session];
                        args.extend(packages);
                        let res = self.run_cli(&args, None, &[]);
                        if need_tf {
                            res?;
                        }
                    }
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
                let dub_audio = if request.settings.dub_voice {
                    if !matches!(
                        request.settings.target_lang,
                        crate::model::Language::Vi | crate::model::Language::En
                    ) {
                        return Err(Error::Invalid(
                            "Lồng giọng hiện chỉ hỗ trợ video dịch sang tiếng Việt hoặc tiếng Anh."
                                .into(),
                        ));
                    }
                    self.exec_stage(&session, &remote_dir, "tts")?;
                    let dir = tempfile::tempdir()?.keep();
                    let local_dub = dir.join("dubbed.wav");
                    self.run_cli(
                        &[
                            "download".into(),
                            "-s".into(),
                            session.clone(),
                            format!("{remote_dir}/dubbed.wav"),
                            local_dub
                                .to_str()
                                .ok_or_else(|| {
                                    Error::Invalid("Đường dẫn kết quả tạm không hợp lệ.".into())
                                })?
                                .into(),
                        ],
                        None,
                        &[],
                    )?;
                    Some(local_dub)
                } else {
                    None
                };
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
                    dub_audio,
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
    colab: std::sync::RwLock<Option<ColabCli>>,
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
        let preferred = std::env::var("SPEETO_PROVIDER")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let live = match preferred.as_str() {
            "mock" => false,
            "colab" => colab.is_some(),
            _ => colab.is_some(),
        };
        Self {
            colab: std::sync::RwLock::new(colab),
            mock: MockColab,
            live: AtomicBool::new(live),
        }
    }

    pub fn with_colab(colab: Option<ColabCli>, live: bool) -> Self {
        let effective = live && colab.is_some();
        Self {
            colab: std::sync::RwLock::new(colab),
            mock: MockColab,
            live: AtomicBool::new(effective),
        }
    }

    fn current_colab(&self) -> Option<ColabCli> {
        if !self.live.load(Ordering::Relaxed) {
            return None;
        }
        self.colab
            .read()
            .ok()
            .and_then(|guard| guard.as_ref().cloned())
    }
}

impl InferenceProvider for SwitchableProvider {
    fn name(&self) -> &'static str {
        if self.current_colab().is_some() {
            "Google Colab CLI"
        } else {
            self.mock.name()
        }
    }

    fn is_live(&self) -> bool {
        self.live.load(Ordering::Relaxed)
            && self.colab.read().ok().is_some_and(|guard| guard.is_some())
    }

    fn can_toggle_live(&self) -> bool {
        self.colab.read().ok().is_some_and(|guard| guard.is_some())
    }

    fn set_live(&self, live: bool) -> bool {
        if live && !self.can_toggle_live() {
            return false;
        }
        self.live.store(live, Ordering::Relaxed);
        true
    }

    fn reload_colab(&self, reload: ColabReload) {
        let next = find_colab_binary_in(reload.root.as_deref()).map(|binary| {
            let mut cfg = ColabConfig {
                binary,
                ..ColabConfig::default()
            };
            if let Some(gpus) = reload.gpu_candidates {
                if !gpus.is_empty() {
                    cfg.gpu_candidates = gpus;
                }
            }
            if let Some(model) = reload.llm_model {
                if !model.trim().is_empty() {
                    cfg.llm_model = model;
                }
            }
            cfg.hf_token = reload.hf_token.or_else(resolve_hf_token);
            if let Some(enabled) = reload.drive_enabled {
                cfg.drive_enabled = enabled;
            }
            if let Some(folder) = reload.drive_folder {
                let clean = folder.trim().trim_matches('/');
                if !clean.is_empty() {
                    cfg.drive_folder = clean.to_string();
                }
            }
            cfg.rclone_config = reload.rclone_config;
            ColabCli::new(cfg)
        });
        if let Ok(mut guard) = self.colab.write() {
            let had_none = guard.is_none();
            *guard = next;
            if guard.is_none() {
                self.live.store(false, Ordering::Relaxed);
            } else if had_none {
                // Keep live flag untouched so installing the CLI never unexpectedly flips mode.
            }
        }
    }

    fn start(&self, run: RunId<'_>) -> Result<()> {
        if let Some(colab) = self.current_colab() {
            colab.start(run)
        } else {
            self.mock.start(run)
        }
    }

    fn next_batch(&self, request: BatchRequest<'_>) -> Result<Batch> {
        if let Some(colab) = self.current_colab() {
            colab.next_batch(request)
        } else {
            self.mock.next_batch(request)
        }
    }

    fn stop(&self, run: RunId<'_>) -> Result<bool> {
        if let Some(colab) = self.current_colab() {
            colab.stop(run)
        } else {
            self.mock.stop(run)
        }
    }

    fn reconcile(&self, run: RunId<'_>) -> Result<bool> {
        if let Some(colab) = self.current_colab() {
            colab.reconcile(run)
        } else {
            self.mock.reconcile(run)
        }
    }
}
