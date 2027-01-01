use crate::colab::{find_colab_binary_in, resolve_hf_token, resolve_hf_token_with_source};
use crate::model::{
    ColabLoginStart, ColabSessionInfo, ColabStatus, DriveStatus, HfTokenStatus, ToolsStatus,
    DEFAULT_DRIVE_FOLDER,
};
use crate::youtube::find_yt_dlp_in;
use crate::{Error, Result};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const COLAB_KEYRING_SERVICE: &str = "google-colab-cli";
const COLAB_KEYRING_USER: &str = "oauth_token";
pub const RCLONE_REMOTE_NAME: &str = "speeto-drive";
const WARMUP_SESSION_NAME: &str = "fw-cache-warmup";

pub fn find_executable(name: &str) -> Option<PathBuf> {
    if let Some(home) = std::env::var_os("HOME") {
        let local = PathBuf::from(home).join(".local/bin").join(name);
        if local.is_file() {
            return Some(local);
        }
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn find_uv() -> Option<PathBuf> {
    find_executable(if cfg!(windows) { "uv.exe" } else { "uv" })
}

fn find_python() -> Option<PathBuf> {
    for name in if cfg!(windows) {
        ["python.exe", "python3.exe"]
    } else {
        ["python3", "python"]
    } {
        if let Some(path) = find_executable(name) {
            return Some(path);
        }
    }
    None
}

fn find_curl() -> Option<PathBuf> {
    find_executable(if cfg!(windows) { "curl.exe" } else { "curl" })
}

fn run_command_timeout(
    cmd: &mut Command,
    timeout: Duration,
    stdin_bytes: Option<&[u8]>,
) -> Result<Output> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    if stdin_bytes.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    let mut child = cmd.spawn()?;
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let out_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(pipe) = stdout.as_mut() {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let err_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(pipe) = stderr.as_mut() {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    if let Some(bytes) = stdin_bytes {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(bytes);
            let _ = stdin.flush();
        }
    }
    let started = Instant::now();
    let status = loop {
        match child.try_wait()? {
            Some(status) => break status,
            None if started.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = out_handle.join();
                let _ = err_handle.join();
                return Err(Error::Invalid(
                    "Quá thời gian chờ khi thực thi công cụ.".into(),
                ));
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    let stdout = out_handle.join().unwrap_or_default();
    let stderr = err_handle.join().unwrap_or_default();
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

fn last_non_empty_line(text: &str) -> Option<&str> {
    text.lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
}

pub fn parse_colab_version(text: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed
            .strip_prefix("Version:")
            .or_else(|| trimmed.strip_prefix("version:"))
        {
            let value = rest.trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    let fallback = last_non_empty_line(text)?;
    if !fallback.starts_with('[') && fallback.chars().any(|c| c.is_ascii_digit()) {
        Some(fallback.to_string())
    } else {
        None
    }
}

pub fn parse_colab_update_hint(text: &str) -> Option<String> {
    const MARKER: &str = "A new version of Colab CLI is available:";
    for line in text.lines() {
        if let Some(pos) = line.find(MARKER) {
            let tail = line[pos + MARKER.len()..].trim();
            let version = tail
                .split(|c: char| c.is_whitespace() || c == '(')
                .next()
                .unwrap_or("")
                .trim();
            if !version.is_empty() {
                return Some(version.to_string());
            }
        }
    }
    None
}

pub fn parse_colab_whoami(text: &str) -> (Option<String>, Option<String>) {
    let mut provider = None;
    let mut email = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Auth provider:") {
            let value = rest.trim();
            if !value.is_empty() {
                provider = Some(value.to_string());
            }
        } else if let Some(rest) = trimmed.strip_prefix("Email:") {
            let value = rest.trim();
            if !value.is_empty() {
                email = Some(value.to_string());
            }
        }
    }
    (provider, email)
}

pub fn parse_colab_usage(text: &str) -> (Option<String>, Option<String>, Option<usize>) {
    let mut balance = None;
    let mut rate = None;
    let mut active = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Current balance:") {
            let value = rest.trim();
            if !value.is_empty() {
                balance = Some(value.to_string());
            }
        } else if let Some(rest) = trimmed.strip_prefix("Usage rate:") {
            let value = rest.trim();
            if !value.is_empty() {
                rate = Some(value.to_string());
            }
        } else if let Some(rest) = trimmed.strip_prefix("Active assignments:") {
            active = rest.trim().parse::<usize>().ok();
        }
    }
    (balance, rate, active)
}

pub fn parse_colab_sessions(text: &str) -> Vec<ColabSessionInfo> {
    let mut sessions = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("[colab]") {
            continue;
        }
        let Some(rest) = trimmed.strip_prefix('[') else {
            continue;
        };
        let Some((name, after_bracket)) = rest.split_once(']') else {
            continue;
        };
        let name = name.trim().to_string();
        if name.is_empty() {
            continue;
        }
        let mut parts = after_bracket.split('|').map(str::trim);
        let endpoint = parts.next().unwrap_or("").to_string();
        let mut hardware = String::new();
        let mut shape = String::new();
        let mut variant = String::new();
        for part in parts {
            if let Some(val) = part.strip_prefix("Hardware:") {
                hardware = val.trim().to_string();
            } else if let Some(val) = part.strip_prefix("Shape:") {
                shape = val.trim().to_string();
            } else if let Some(val) = part.strip_prefix("Variant:") {
                variant = val.trim().to_string();
            }
        }
        sessions.push(ColabSessionInfo {
            orphaned: name == "?",
            name,
            endpoint,
            hardware,
            shape,
            variant,
        });
    }
    sessions
}

pub fn extract_oauth_url(text: &str) -> Option<String> {
    let start = text.find("https://accounts.google.com/")?;
    let tail = &text[start..];
    let end = tail
        .find(|c: char| c.is_whitespace() || c == ')' || c == ']' || c == '"')
        .unwrap_or(tail.len());
    let url = tail[..end].trim();
    if url.starts_with("https://accounts.google.com/") {
        Some(url.to_string())
    } else {
        None
    }
}

pub fn mask_token(token: &str) -> String {
    let trimmed = token.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() >= 14 {
        let prefix: String = chars[..7].iter().collect();
        let suffix: String = chars[chars.len() - 4..].iter().collect();
        format!("{prefix}…{suffix}")
    } else if chars.len() >= 6 {
        let prefix: String = chars[..3].iter().collect();
        format!("{prefix}…")
    } else {
        "••••".into()
    }
}

fn inspect_yt_dlp(root: &Path) -> (bool, Option<String>, Option<String>) {
    let Some(bin) = find_yt_dlp_in(Some(root)) else {
        return (false, None, None);
    };
    let mut cmd = Command::new(&bin);
    cmd.arg("--version");
    let version = run_command_timeout(&mut cmd, Duration::from_secs(10), None)
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| {
            let stdout = String::from_utf8_lossy(&out.stdout);
            last_non_empty_line(&stdout).map(str::to_string)
        });
    (true, version, Some(bin.display().to_string()))
}

fn inspect_colab(root: &Path) -> ColabStatus {
    let Some(bin) = find_colab_binary_in(Some(root)) else {
        return ColabStatus::default();
    };
    let mut status = ColabStatus {
        installed: true,
        binary: Some(bin.display().to_string()),
        ..ColabStatus::default()
    };

    let mut ver_cmd = Command::new(&bin);
    ver_cmd.arg("version");
    if let Ok(out) = run_command_timeout(&mut ver_cmd, Duration::from_secs(10), None) {
        let combined = format!(
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        status.version = parse_colab_version(&combined);
        status.update_available = status
            .update_available
            .or_else(|| parse_colab_update_hint(&combined));
    }

    let mut who_cmd = Command::new(&bin);
    who_cmd.args(["--auth", "oauth2", "whoami"]);
    match run_command_timeout(&mut who_cmd, Duration::from_secs(15), None) {
        Ok(out) if out.status.success() => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            let combined = format!("{stdout}\n{stderr}");
            let (provider, email) = parse_colab_whoami(&stdout);
            status.auth_provider = provider;
            status.email = email;
            status.authenticated = status.email.is_some();
            status.update_available = status
                .update_available
                .or_else(|| parse_colab_update_hint(&combined));
        }
        Ok(_) => {
            status.authenticated = false;
        }
        Err(_) => {
            status.authenticated = false;
        }
    }

    if status.authenticated {
        let mut usage_cmd = Command::new(&bin);
        usage_cmd.args(["--auth", "oauth2", "usage"]);
        if let Ok(out) = run_command_timeout(&mut usage_cmd, Duration::from_secs(20), None) {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            let combined = format!("{stdout}\n{stderr}");
            if out.status.success() {
                let (balance, rate, active) = parse_colab_usage(&stdout);
                status.balance_cu = balance;
                status.usage_rate = rate;
                status.active_assignments = active;
            }
            status.update_available = status
                .update_available
                .or_else(|| parse_colab_update_hint(&combined));
        }

        let mut sess_cmd = Command::new(&bin);
        sess_cmd.args(["--auth", "oauth2", "sessions"]);
        if let Ok(out) = run_command_timeout(&mut sess_cmd, Duration::from_secs(20), None) {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            let combined = format!("{stdout}\n{stderr}");
            if out.status.success() {
                status.sessions = parse_colab_sessions(&stdout);
            }
            status.update_available = status
                .update_available
                .or_else(|| parse_colab_update_hint(&combined));
        }
    }

    status
}

pub fn parse_ffmpeg_version(text: &str) -> Option<String> {
    let first = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    let rest = first.strip_prefix("ffmpeg version ")?;
    let token = rest.split_whitespace().next()?;
    (!token.is_empty()).then(|| token.to_string())
}

fn inspect_ffmpeg(root: &Path) -> (bool, bool, Option<String>, Option<String>) {
    let ffmpeg = crate::media::executable_in("ffmpeg", Some(root));
    let ffprobe = crate::media::executable_in("ffprobe", Some(root));
    let version = ffmpeg.as_ref().and_then(|bin| {
        let mut cmd = Command::new(bin);
        cmd.arg("-version");
        run_command_timeout(&mut cmd, Duration::from_secs(5), None)
            .ok()
            .filter(|out| out.status.success())
            .and_then(|out| parse_ffmpeg_version(&String::from_utf8_lossy(&out.stdout)))
    });
    let binary = ffmpeg.as_ref().map(|p| p.display().to_string());
    (ffmpeg.is_some(), ffprobe.is_some(), version, binary)
}

pub fn install_or_update_ffmpeg(root: &Path) -> Result<String> {
    let curl = find_curl()
        .ok_or_else(|| Error::Invalid("Cần có curl trên máy để tải FFmpeg tự động.".into()))?;
    let (url, is_zip) = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => (
            "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-linux64-gpl.tar.xz",
            false,
        ),
        ("linux", "aarch64") => (
            "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-linuxarm64-gpl.tar.xz",
            false,
        ),
        ("windows", "x86_64") => (
            "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-gpl.zip",
            true,
        ),
        _ => {
            return Err(Error::Invalid(
                "Chưa hỗ trợ tải FFmpeg tự động cho hệ điều hành này. Trên macOS hãy chạy: brew install ffmpeg".into(),
            ));
        }
    };

    let bin_names: [&str; 2] = if cfg!(windows) {
        ["ffmpeg.exe", "ffprobe.exe"]
    } else {
        ["ffmpeg", "ffprobe"]
    };
    let bin_dir = root.join("bin");
    fs::create_dir_all(&bin_dir)?;
    let stage_dir = tempfile::tempdir_in(&bin_dir)?;
    let archive_path = stage_dir.path().join(if is_zip {
        "ffmpeg.zip"
    } else {
        "ffmpeg.tar.xz"
    });

    let mut dl_cmd = Command::new(curl);
    dl_cmd
        .args(["-fsSL", "--max-time", "300", "-o"])
        .arg(&archive_path)
        .arg(url);
    let out = run_command_timeout(&mut dl_cmd, Duration::from_secs(360), None)?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let line = last_non_empty_line(&stderr).unwrap_or("Không thể tải gói FFmpeg.");
        return Err(Error::Invalid(format!("Không thể tải FFmpeg: {line}")));
    }

    let extracted_paths: Vec<PathBuf> =
        bin_names.iter().map(|n| stage_dir.path().join(n)).collect();
    if let Some(python) = find_python() {
        let script = if is_zip {
            concat!(
                "import os, shutil, sys, zipfile\n",
                "archive, ff_dst, fp_dst, ff_name, fp_name = sys.argv[1:6]\n",
                "targets = {ff_name: ff_dst, fp_name: fp_dst}\n",
                "found = set()\n",
                "with zipfile.ZipFile(archive) as zf:\n",
                "    for info in zf.infolist():\n",
                "        if info.is_dir():\n",
                "            continue\n",
                "        base = os.path.basename(info.filename)\n",
                "        if base in targets and base not in found:\n",
                "            with zf.open(info, 'r') as src, open(targets[base], 'wb') as dst:\n",
                "                shutil.copyfileobj(src, dst)\n",
                "            found.add(base)\n",
                "if found != set(targets):\n",
                "    raise RuntimeError('missing ffmpeg/ffprobe in archive')\n",
            )
        } else {
            concat!(
                "import os, shutil, sys, tarfile\n",
                "archive, ff_dst, fp_dst, ff_name, fp_name = sys.argv[1:6]\n",
                "targets = {ff_name: ff_dst, fp_name: fp_dst}\n",
                "found = set()\n",
                "with tarfile.open(archive, 'r:xz') as tf:\n",
                "    for member in tf.getmembers():\n",
                "        if not member.isfile():\n",
                "            continue\n",
                "        base = os.path.basename(member.name)\n",
                "        if base in targets and base not in found:\n",
                "            src = tf.extractfile(member)\n",
                "            if src is None:\n",
                "                continue\n",
                "            with src, open(targets[base], 'wb') as dst:\n",
                "                shutil.copyfileobj(src, dst)\n",
                "            found.add(base)\n",
                "if found != set(targets):\n",
                "    raise RuntimeError('missing ffmpeg/ffprobe in archive')\n",
            )
        };
        let mut ex_cmd = Command::new(python);
        ex_cmd
            .args(["-c", script])
            .arg(&archive_path)
            .arg(&extracted_paths[0])
            .arg(&extracted_paths[1])
            .arg(bin_names[0])
            .arg(bin_names[1]);
        let ex_out = run_command_timeout(&mut ex_cmd, Duration::from_secs(180), None)?;
        if !ex_out.status.success() {
            return Err(Error::Invalid(
                "Không thể giải nén gói FFmpeg đã tải.".into(),
            ));
        }
    } else if is_zip {
        let unzip = find_executable("unzip").ok_or_else(|| {
            Error::Invalid("Cần có Python 3 hoặc unzip để giải nén FFmpeg.".into())
        })?;
        for (name, dst) in bin_names.iter().zip(extracted_paths.iter()) {
            let mut ex_cmd = Command::new(&unzip);
            ex_cmd
                .args(["-p"])
                .arg(&archive_path)
                .arg(format!("*/bin/{name}"));
            let ex_out = run_command_timeout(&mut ex_cmd, Duration::from_secs(120), None)?;
            if !ex_out.status.success() || ex_out.stdout.is_empty() {
                return Err(Error::Invalid(
                    "Không thể giải nén gói FFmpeg đã tải.".into(),
                ));
            }
            fs::write(dst, &ex_out.stdout)?;
        }
    } else {
        let tar = find_executable("tar")
            .ok_or_else(|| Error::Invalid("Cần có Python 3 hoặc tar để giải nén FFmpeg.".into()))?;
        for (name, dst) in bin_names.iter().zip(extracted_paths.iter()) {
            let mut ex_cmd = Command::new(&tar);
            ex_cmd
                .arg("-xJf")
                .arg(&archive_path)
                .args(["--wildcards", "--no-anchored", "-O"])
                .arg(format!("*/bin/{name}"));
            let ex_out = run_command_timeout(&mut ex_cmd, Duration::from_secs(180), None)?;
            if !ex_out.status.success() || ex_out.stdout.is_empty() {
                return Err(Error::Invalid(
                    "Không thể giải nén gói FFmpeg đã tải.".into(),
                ));
            }
            fs::write(dst, &ex_out.stdout)?;
        }
    }

    let mut final_ffmpeg = None;
    for (name, extracted_path) in bin_names.iter().zip(extracted_paths.iter()) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(extracted_path, fs::Permissions::from_mode(0o755))?;
        }
        let final_path = bin_dir.join(name);
        let mut temp = tempfile::NamedTempFile::new_in(&bin_dir)?;
        let mut src = fs::File::open(extracted_path)?;
        std::io::copy(&mut src, temp.as_file_mut())?;
        temp.as_file().sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o755))?;
        }
        temp.persist(&final_path).map_err(|err| err.error)?;
        if *name == bin_names[0] {
            final_ffmpeg = Some(final_path);
        }
    }

    let ffmpeg_bin = final_ffmpeg
        .ok_or_else(|| Error::Invalid("Không thể lưu tệp FFmpeg sau khi giải nén.".into()))?;
    let mut ver_cmd = Command::new(&ffmpeg_bin);
    ver_cmd.arg("-version");
    let ver = run_command_timeout(&mut ver_cmd, Duration::from_secs(10), None)
        .ok()
        .filter(|res| res.status.success())
        .and_then(|res| parse_ffmpeg_version(&String::from_utf8_lossy(&res.stdout)))
        .unwrap_or_else(|| "installed".into());
    Ok(ver)
}

pub fn inspect_tools(root: &Path, drive_folder: &str) -> ToolsStatus {
    let hf = match resolve_hf_token_with_source() {
        Some((token, source)) => HfTokenStatus {
            configured: true,
            source: Some(source),
            masked: Some(mask_token(&token)),
            username: None,
        },
        None => HfTokenStatus::default(),
    };
    let (yt_dlp_installed, yt_dlp_version, yt_dlp_binary) = inspect_yt_dlp(root);
    let (ffmpeg_installed, ffprobe_installed, ffmpeg_version, ffmpeg_binary) = inspect_ffmpeg(root);
    ToolsStatus {
        colab: inspect_colab(root),
        hf,
        drive: inspect_drive(root, drive_folder),
        yt_dlp_installed,
        yt_dlp_version,
        yt_dlp_binary,
        ffmpeg_installed,
        ffprobe_installed,
        ffmpeg_version,
        ffmpeg_binary,
        uv_available: find_uv().is_some(),
        python_available: find_python().is_some(),
    }
}

pub fn validate_drive_folder(raw: &str) -> Result<String> {
    let cleaned = raw.trim().trim_matches('/').trim();
    if cleaned.is_empty() {
        return Ok(DEFAULT_DRIVE_FOLDER.to_string());
    }
    if cleaned.chars().count() > 100
        || cleaned.contains("..")
        || cleaned.contains(':')
        || cleaned.contains('\\')
        || cleaned
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '"' | '\'' | '*' | '?'))
    {
        return Err(Error::Invalid(
            "Tên thư mục Google Drive không hợp lệ.".into(),
        ));
    }
    Ok(cleaned.to_string())
}

pub fn find_rclone_in(root: Option<&Path>) -> Option<PathBuf> {
    if let Some(custom) = std::env::var_os("SPEETO_RCLONE") {
        let path = PathBuf::from(custom);
        if path.is_file() {
            return Some(path);
        }
    }
    let name = if cfg!(windows) {
        "rclone.exe"
    } else {
        "rclone"
    };
    if let Some(root) = root {
        let candidate = root.join("bin").join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    find_executable(name)
}

pub fn default_rclone_config_path() -> Result<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        return Ok(PathBuf::from(xdg).join("speeto").join("rclone.conf"));
    }
    if let Some(home) = std::env::var_os("HOME") {
        return Ok(PathBuf::from(home).join(".config/speeto/rclone.conf"));
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return Ok(PathBuf::from(appdata).join("speeto").join("rclone.conf"));
    }
    Err(Error::Unavailable(
        "Không tìm thấy thư mục cấu hình trên máy.",
    ))
}

pub fn parse_rclone_version(text: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("rclone v") {
            let ver = rest.split_whitespace().next().unwrap_or("").trim();
            if !ver.is_empty() {
                return Some(ver.to_string());
            }
        }
    }
    None
}

pub fn extract_rclone_token_json(text: &str) -> Option<String> {
    let candidate = if let (Some(start), Some(end)) = (text.find("--->"), text.find("<---")) {
        if end > start + 4 {
            text[start + 4..end].trim()
        } else {
            text
        }
    } else {
        text
    };
    for line in candidate.lines().chain(std::iter::once(candidate)) {
        let trimmed = line.trim();
        if let (Some(l), Some(r)) = (trimmed.find('{'), trimmed.rfind('}')) {
            if r > l {
                let slice = &trimmed[l..=r];
                if let Ok(value) = serde_json::from_str::<serde_json::Value>(slice) {
                    if value
                        .get("access_token")
                        .and_then(|v| v.as_str())
                        .is_some_and(|s| !s.is_empty())
                    {
                        return serde_json::to_string(&value).ok();
                    }
                }
            }
        }
    }
    None
}

pub fn format_rclone_config(token_json: &str) -> String {
    format!("[{RCLONE_REMOTE_NAME}]\ntype = drive\nscope = drive\ntoken = {token_json}\n")
}

pub fn parse_rclone_about_json(text: &str) -> (Option<u64>, Option<u64>, Option<u64>) {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(text) else {
        return (None, None, None);
    };
    (
        val.get("total").and_then(|v| v.as_u64()),
        val.get("used").and_then(|v| v.as_u64()),
        val.get("free").and_then(|v| v.as_u64()),
    )
}

pub fn parse_rclone_dirs(text: &str) -> Vec<String> {
    text.lines()
        .map(|line| line.trim().trim_end_matches('/').trim().to_string())
        .filter(|name| !name.is_empty())
        .collect()
}

pub fn format_bytes(bytes: u64) -> String {
    const TB: f64 = 1024.0 * 1024.0 * 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= TB {
        format!("{:.1} TB", b / TB)
    } else if b >= GB {
        format!("{:.1} GB", b / GB)
    } else {
        format!("{:.0} MB", (b / MB).max(0.0))
    }
}

fn rclone_config_connected_text(raw: &str) -> bool {
    raw.contains(&format!("[{RCLONE_REMOTE_NAME}]")) && raw.contains("token =")
}

pub fn load_rclone_config() -> Option<(String, String)> {
    if let Some(raw) = crate::secrets::get_secret(crate::secrets::RCLONE_CONF_KEY) {
        if rclone_config_connected_text(&raw) {
            return Some((raw, crate::secrets::os_store_label().into()));
        }
    }
    if let Ok(path) = default_rclone_config_path() {
        if let Ok(raw) = fs::read_to_string(&path) {
            if rclone_config_connected_text(&raw) {
                if crate::secrets::set_secret(crate::secrets::RCLONE_CONF_KEY, &raw).is_ok() {
                    let _ = fs::remove_file(&path);
                    return Some((raw, crate::secrets::os_store_label().into()));
                }
                return Some((raw, path.display().to_string()));
            }
        }
    }
    None
}

pub fn inspect_drive(root: &Path, folder: &str) -> DriveStatus {
    let folder = validate_drive_folder(folder).unwrap_or_else(|_| DEFAULT_DRIVE_FOLDER.to_string());
    let mut status = DriveStatus {
        folder: folder.clone(),
        ..DriveStatus::default()
    };
    let Some(bin) = find_rclone_in(Some(root)) else {
        return status;
    };
    status.rclone_installed = true;
    status.rclone_binary = Some(bin.display().to_string());
    let mut ver_cmd = Command::new(&bin);
    ver_cmd.arg("version");
    if let Ok(out) = run_command_timeout(&mut ver_cmd, Duration::from_secs(10), None) {
        if out.status.success() {
            status.rclone_version = parse_rclone_version(&String::from_utf8_lossy(&out.stdout));
        }
    }

    let Some((conf_text, source_label)) = load_rclone_config() else {
        return status;
    };
    let Ok(conf_tmp) = crate::secrets::temp_secret_file(&conf_text) else {
        return status;
    };
    let conf_path = conf_tmp.path();
    status.connected = true;
    status.config_path = Some(source_label);

    let mut about_cmd = Command::new(&bin);
    about_cmd.arg("--config").arg(conf_path).args([
        "about",
        &format!("{RCLONE_REMOTE_NAME}:"),
        "--json",
    ]);
    if let Ok(out) = run_command_timeout(&mut about_cmd, Duration::from_secs(15), None) {
        if out.status.success() {
            let (total, used, free) =
                parse_rclone_about_json(&String::from_utf8_lossy(&out.stdout));
            status.total_bytes = total;
            status.used_bytes = used;
            status.free_bytes = free;
        }
    }

    let mut root_ls = Command::new(&bin);
    root_ls.arg("--config").arg(conf_path).args([
        "lsf",
        "--dirs-only",
        &format!("{RCLONE_REMOTE_NAME}:{folder}"),
    ]);
    if let Ok(out) = run_command_timeout(&mut root_ls, Duration::from_secs(15), None) {
        if out.status.success() {
            let dirs = parse_rclone_dirs(&String::from_utf8_lossy(&out.stdout));
            status.has_wheels = dirs.iter().any(|d| d == "wheels");
        }
    }

    let mut models_ls = Command::new(&bin);
    models_ls.arg("--config").arg(conf_path).args([
        "lsf",
        "--dirs-only",
        &format!("{RCLONE_REMOTE_NAME}:{folder}/models"),
    ]);
    if let Ok(out) = run_command_timeout(&mut models_ls, Duration::from_secs(15), None) {
        if out.status.success() {
            status.cached_models = parse_rclone_dirs(&String::from_utf8_lossy(&out.stdout));
        }
    }

    let mut gguf_ls = Command::new(&bin);
    gguf_ls.arg("--config").arg(conf_path).args([
        "lsf",
        "--files-only",
        &format!("{RCLONE_REMOTE_NAME}:{folder}/gguf"),
    ]);
    if let Ok(out) = run_command_timeout(&mut gguf_ls, Duration::from_secs(15), None) {
        if out.status.success() {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                let name = line.trim();
                if let Some(stem) = name.strip_suffix(".gguf") {
                    if !stem.is_empty() && !status.cached_models.iter().any(|m| m == stem) {
                        status.cached_models.push(stem.to_string());
                    }
                }
            }
        }
    }

    status
}

pub fn install_or_update_rclone(root: &Path) -> Result<String> {
    let curl = find_curl()
        .ok_or_else(|| Error::Invalid("Cần có curl để tải rclone cho Google Drive.".into()))?;
    let os_slug = match std::env::consts::OS {
        "linux" => "linux",
        "macos" => "osx",
        "windows" => "windows",
        other => {
            return Err(Error::Invalid(format!(
                "Hệ điều hành chưa được hỗ trợ tải rclone tự động: {other}."
            )));
        }
    };
    let arch_slug = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => {
            return Err(Error::Invalid(format!(
                "Kiến trúc CPU chưa được hỗ trợ tải rclone tự động: {other}."
            )));
        }
    };
    let url = format!("https://downloads.rclone.org/rclone-current-{os_slug}-{arch_slug}.zip");
    let bin_name = if cfg!(windows) {
        "rclone.exe"
    } else {
        "rclone"
    };
    let bin_dir = root.join("bin");
    fs::create_dir_all(&bin_dir)?;
    let stage_dir = tempfile::tempdir_in(&bin_dir)?;
    let zip_path = stage_dir.path().join("rclone.zip");
    let extracted_path = stage_dir.path().join(bin_name);

    let mut dl_cmd = Command::new(curl);
    dl_cmd
        .args(["-fsSL", "--max-time", "150", "-o"])
        .arg(&zip_path)
        .arg(&url);
    let out = run_command_timeout(&mut dl_cmd, Duration::from_secs(180), None)?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let line = last_non_empty_line(&stderr).unwrap_or("Không thể tải rclone.");
        return Err(Error::Invalid(format!("Không thể tải rclone: {line}")));
    }

    // Safely extract ONLY the single rclone binary member (prevents Zip Slip).
    if let Some(python) = find_python() {
        let script = concat!(
            "import sys, zipfile\n",
            "zip_path, dst_path, bin_name = sys.argv[1], sys.argv[2], sys.argv[3]\n",
            "with zipfile.ZipFile(zip_path) as zf:\n",
            "    member = next((n for n in zf.namelist() if n.endswith('/' + bin_name) or n == bin_name), None)\n",
            "    if not member:\n",
            "        raise RuntimeError('rclone binary not found in archive')\n",
            "    with open(dst_path, 'wb') as out:\n",
            "        out.write(zf.read(member))\n",
        );
        let mut ex_cmd = Command::new(python);
        ex_cmd
            .args(["-c", script])
            .arg(&zip_path)
            .arg(&extracted_path)
            .arg(bin_name);
        let ex_out = run_command_timeout(&mut ex_cmd, Duration::from_secs(60), None)?;
        if !ex_out.status.success() {
            return Err(Error::Invalid(
                "Không thể giải nén tệp rclone đã tải.".into(),
            ));
        }
    } else if let Some(unzip) = find_executable("unzip") {
        let mut ex_cmd = Command::new(unzip);
        ex_cmd
            .args(["-p"])
            .arg(&zip_path)
            .arg(format!("*/{bin_name}"));
        let ex_out = run_command_timeout(&mut ex_cmd, Duration::from_secs(60), None)?;
        if !ex_out.status.success() || ex_out.stdout.is_empty() {
            return Err(Error::Invalid(
                "Không thể giải nén tệp rclone đã tải.".into(),
            ));
        }
        fs::write(&extracted_path, &ex_out.stdout)?;
    } else {
        return Err(Error::Invalid(
            "Cần có Python 3 hoặc unzip để giải nén rclone.".into(),
        ));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&extracted_path, fs::Permissions::from_mode(0o755))?;
    }
    let final_path = bin_dir.join(bin_name);
    let mut temp = tempfile::NamedTempFile::new_in(&bin_dir)?;
    let mut src = fs::File::open(&extracted_path)?;
    std::io::copy(&mut src, temp.as_file_mut())?;
    temp.as_file().sync_all()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o755))?;
    }
    temp.persist(&final_path).map_err(|err| err.error)?;

    let mut ver_cmd = Command::new(&final_path);
    ver_cmd.arg("version");
    let ver = run_command_timeout(&mut ver_cmd, Duration::from_secs(10), None)
        .ok()
        .and_then(|res| parse_rclone_version(&String::from_utf8_lossy(&res.stdout)))
        .unwrap_or_else(|| "installed".into());
    Ok(ver)
}

fn write_rclone_config(token_json: &str) -> Result<String> {
    let conf = format_rclone_config(token_json);
    crate::secrets::set_secret(crate::secrets::RCLONE_CONF_KEY, &conf)?;
    if let Ok(legacy) = default_rclone_config_path() {
        if legacy.is_file() {
            let _ = fs::remove_file(legacy);
        }
    }
    Ok(conf)
}

pub fn connect_google_drive(root: &Path, folder: &str) -> Result<DriveStatus> {
    let folder = validate_drive_folder(folder)?;
    if find_rclone_in(Some(root)).is_none() {
        let _ = install_or_update_rclone(root)?;
    }
    let bin = find_rclone_in(Some(root))
        .ok_or_else(|| Error::Invalid("Chưa tìm thấy rclone trên máy.".into()))?;
    let mut auth_cmd = Command::new(&bin);
    auth_cmd.args(["authorize", "drive"]);
    let out = run_command_timeout(&mut auth_cmd, Duration::from_secs(180), None)?;
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if !out.status.success() {
        let detail = last_non_empty_line(&combined).unwrap_or("Không thể kết nối Google Drive.");
        return Err(Error::Invalid(format!(
            "Kết nối Google Drive thất bại: {detail}"
        )));
    }
    let token_json = extract_rclone_token_json(&combined)
        .ok_or_else(|| Error::Invalid("Không đọc được token OAuth từ rclone.".into()))?;
    let conf = write_rclone_config(&token_json)?;
    let conf_tmp = crate::secrets::temp_secret_file(&conf)?;

    for sub in ["models", "wheels", "jobs"] {
        let mut mk = Command::new(&bin);
        mk.arg("--config")
            .arg(conf_tmp.path())
            .args(["mkdir", &format!("{RCLONE_REMOTE_NAME}:{folder}/{sub}")]);
        let _ = run_command_timeout(&mut mk, Duration::from_secs(20), None);
    }
    Ok(inspect_drive(root, &folder))
}

pub fn disconnect_google_drive(root: &Path, folder: &str) -> Result<DriveStatus> {
    let _ = crate::secrets::delete_secret(crate::secrets::RCLONE_CONF_KEY);
    if let Ok(conf_path) = default_rclone_config_path() {
        if conf_path.is_file() {
            fs::remove_file(conf_path)?;
        }
    }
    Ok(inspect_drive(root, folder))
}

struct StopSessionGuard {
    colab_bin: PathBuf,
    session_name: String,
}

impl Drop for StopSessionGuard {
    fn drop(&mut self) {
        let mut cmd = Command::new(&self.colab_bin);
        cmd.args(["--auth", "oauth2", "stop", "-s", &self.session_name]);
        let _ = run_command_timeout(&mut cmd, Duration::from_secs(30), None);
    }
}

pub fn warm_drive_cache(root: &Path, folder: &str, llm_model: &str) -> Result<DriveStatus> {
    let folder = validate_drive_folder(folder)?;
    let colab_bin = find_colab_binary_in(Some(root))
        .ok_or_else(|| Error::Invalid("Chưa tìm thấy Colab CLI trên máy.".into()))?;

    let mut new_cmd = Command::new(&colab_bin);
    new_cmd.args(["--auth", "oauth2", "new", "-s", WARMUP_SESSION_NAME]);
    let new_out = run_command_timeout(&mut new_cmd, Duration::from_secs(120), None)?;
    if !new_out.status.success() {
        let stderr = String::from_utf8_lossy(&new_out.stderr);
        let detail = last_non_empty_line(&stderr)
            .unwrap_or("Không thể khởi tạo phiên Colab CPU để nạp cache.");
        return Err(Error::Invalid(format!(
            "Không thể khởi tạo phiên Colab CPU: {detail}"
        )));
    }
    let _guard = StopSessionGuard {
        colab_bin: colab_bin.clone(),
        session_name: WARMUP_SESSION_NAME.to_string(),
    };

    // Mount Google Drive via official `colab drivemount` (no rclone inside Colab VM).
    run_colab_drivemount(
        &colab_bin,
        None,
        WARMUP_SESSION_NAME,
        "/content/drive",
        true,
        Duration::from_secs(120),
    )?;

    let prep_code = "import os\nos.makedirs('/content/fw_warmup', exist_ok=True)\n";
    let mut prep_cmd = Command::new(&colab_bin);
    prep_cmd.args([
        "--auth",
        "oauth2",
        "exec",
        "-s",
        WARMUP_SESSION_NAME,
        "--timeout",
        "60",
    ]);
    let _ = run_command_timeout(
        &mut prep_cmd,
        Duration::from_secs(90),
        Some(prep_code.as_bytes()),
    )?;

    if let Some(token) = resolve_hf_token() {
        let mut temp = tempfile::NamedTempFile::new()?;
        temp.write_all(token.as_bytes())?;
        temp.as_file().sync_all()?;
        let mut up_tok = Command::new(&colab_bin);
        up_tok
            .args(["--auth", "oauth2", "upload", "-s", WARMUP_SESSION_NAME])
            .arg(temp.path())
            .arg("/content/fw_warmup/.hf_token");
        let _ = run_command_timeout(&mut up_tok, Duration::from_secs(60), None);
    }

    let models: Vec<(&str, String)> = vec![(
        "mobiuslabsgmbh/faster-whisper-large-v3-turbo",
        "whisper-large-v3-turbo".to_string(),
    )];
    let primary_gguf = crate::model::LlmModelPreset::gguf_spec_for_repo(llm_model)
        .unwrap_or_else(|| crate::model::LlmModelPreset::Gemma4_12B.gguf_spec());
    let mut gguf_files: Vec<(&str, &str)> = vec![primary_gguf];
    let e4b_gguf = crate::model::LlmModelPreset::Gemma4E4b.gguf_spec();
    if !gguf_files
        .iter()
        .any(|(repo, file)| repo.eq_ignore_ascii_case(e4b_gguf.0) && *file == e4b_gguf.1)
    {
        gguf_files.push(e4b_gguf);
    }
    let models_json = serde_json::to_string(&models)?;
    let gguf_json = serde_json::to_string(&gguf_files)?;
    let script = format!(
        concat!(
            "import json, os, shutil, subprocess, sys, threading\n",
            "BASE = '/content/fw_warmup'\n",
            "TMP = '/tmp/fw_warm'\n",
            "TOK = os.path.join(BASE, '.hf_token')\n",
            "DRIVE_MODELS = os.path.join('/content/drive/MyDrive', {folder:?}, 'models')\n",
            "DRIVE_GGUF = os.path.join('/content/drive/MyDrive', {folder:?}, 'gguf')\n",
            "MODELS = json.loads({models_json:?})\n",
            "GGUF_FILES = json.loads({gguf_json:?})\n",
            "os.makedirs(TMP, exist_ok=True)\n",
            "os.makedirs(DRIVE_MODELS, exist_ok=True)\n",
            "os.makedirs(DRIVE_GGUF, exist_ok=True)\n",
            "_hb_stop = threading.Event()\n",
            "def _hb_loop():\n",
            "    while not _hb_stop.wait(20):\n",
            "        print('[fw:warmup] working...', flush=True)\n",
            "threading.Thread(target=_hb_loop, daemon=True).start()\n",
            "try:\n",
            "    if os.path.isfile(TOK):\n",
            "        os.environ['HF_TOKEN'] = open(TOK, encoding='utf-8').read().strip()\n",
            "    os.environ['HF_XET_HIGH_PERFORMANCE'] = '1'\n",
            "    subprocess.run([sys.executable, '-m', 'pip', 'install', '--no-cache-dir', '-q', '-U', 'huggingface_hub'], check=True)\n",
            "    from huggingface_hub import hf_hub_download, snapshot_download\n",
            "    for repo_id, slug in MODELS:\n",
            "        drive_dst = os.path.join(DRIVE_MODELS, slug)\n",
            "        if os.path.isdir(drive_dst) and any(os.scandir(drive_dst)):\n",
            "            print(f'[fw:warmup] skip existing {{slug}}', flush=True)\n",
            "            continue\n",
            "        tmp_dst = os.path.join(TMP, slug)\n",
            "        os.makedirs(tmp_dst, exist_ok=True)\n",
            "        print(f'[fw:warmup] downloading {{repo_id}}...', flush=True)\n",
            "        snapshot_download(repo_id=repo_id, local_dir=tmp_dst, token=os.environ.get('HF_TOKEN') or None)\n",
            "        print(f'[fw:warmup] saving {{slug}} to Google Drive...', flush=True)\n",
            "        if os.path.isdir(drive_dst):\n",
            "            shutil.rmtree(drive_dst, ignore_errors=True)\n",
            "        shutil.copytree(tmp_dst, drive_dst)\n",
            "        shutil.rmtree(tmp_dst, ignore_errors=True)\n",
            "    for repo_id, filename in GGUF_FILES:\n",
            "        drive_file = os.path.join(DRIVE_GGUF, filename)\n",
            "        if os.path.isfile(drive_file) and os.path.getsize(drive_file) > 100 * 1024 * 1024:\n",
            "            print(f'[fw:warmup] skip existing gguf {{filename}}', flush=True)\n",
            "            continue\n",
            "        print(f'[fw:warmup] downloading GGUF {{repo_id}}/{{filename}}...', flush=True)\n",
            "        local_file = hf_hub_download(repo_id=repo_id, filename=filename, local_dir=TMP, token=os.environ.get('HF_TOKEN') or None)\n",
            "        print(f'[fw:warmup] saving GGUF {{filename}} to Google Drive...', flush=True)\n",
            "        part_file = drive_file + '.part'\n",
            "        shutil.copyfile(local_file, part_file)\n",
            "        os.replace(part_file, drive_file)\n",
            "        os.remove(local_file)\n",
            "    print('[fw:warmup:done]', flush=True)\n",
            "finally:\n",
            "    _hb_stop.set()\n",
            "    if os.path.isfile(TOK):\n",
            "        os.remove(TOK)\n",
            "    shutil.rmtree(TMP, ignore_errors=True)\n",
        ),
        folder = folder,
        models_json = models_json,
        gguf_json = gguf_json,
    );

    let mut exec_cmd = Command::new(&colab_bin);
    exec_cmd.args([
        "--auth",
        "oauth2",
        "exec",
        "-s",
        WARMUP_SESSION_NAME,
        "--timeout",
        "900",
    ]);
    let exec_out = run_command_timeout(
        &mut exec_cmd,
        Duration::from_secs(960),
        Some(script.as_bytes()),
    )?;
    let stdout = String::from_utf8_lossy(&exec_out.stdout);
    if !exec_out.status.success() || !stdout.contains("[fw:warmup:done]") {
        let stderr = String::from_utf8_lossy(&exec_out.stderr);
        let detail = last_non_empty_line(&stderr)
            .or_else(|| last_non_empty_line(&stdout))
            .unwrap_or("Nạp cache lên Google Drive thất bại.");
        return Err(Error::Invalid(format!(
            "Nạp cache Google Drive lỗi: {detail}"
        )));
    }
    drop(_guard);
    Ok(inspect_drive(root, &folder))
}

fn ensure_venv_pip(python: &Path, venv_dir: &Path) -> Result<PathBuf> {
    let pip = if cfg!(windows) {
        venv_dir.join("Scripts").join("pip.exe")
    } else {
        venv_dir.join("bin").join("pip")
    };
    if !pip.is_file() {
        if let Some(parent) = venv_dir.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut cmd = Command::new(python);
        cmd.args(["-m", "venv"]).arg(venv_dir);
        let out = run_command_timeout(&mut cmd, Duration::from_secs(120), None)?;
        if !out.status.success() {
            let detail = String::from_utf8_lossy(&out.stderr);
            let line = last_non_empty_line(&detail).unwrap_or("Không thể tạo môi trường Python.");
            return Err(Error::Invalid(format!("Cài đặt thất bại: {line}")));
        }
    }
    Ok(pip)
}

pub fn install_or_update_colab(root: &Path) -> Result<String> {
    if cfg!(windows) {
        return Err(Error::Invalid(
            "Google Colab CLI hiện chỉ hỗ trợ Linux và macOS.".into(),
        ));
    }
    let out = if let Some(uv) = find_uv() {
        let mut cmd = Command::new(uv);
        cmd.args(["tool", "install", "--upgrade", "google-colab-cli"]);
        run_command_timeout(&mut cmd, Duration::from_secs(240), None)?
    } else if let Some(python) = find_python() {
        let pip = ensure_venv_pip(&python, &root.join("tools").join("colab-venv"))?;
        let mut cmd = Command::new(pip);
        cmd.args(["install", "--upgrade", "google-colab-cli"]);
        run_command_timeout(&mut cmd, Duration::from_secs(300), None)?
    } else {
        return Err(Error::Invalid(
            "Cần có uv hoặc Python 3 trên máy để cài Google Colab CLI.".into(),
        ));
    };

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let line = last_non_empty_line(&stderr)
            .or_else(|| last_non_empty_line(&stdout))
            .unwrap_or("Không thể cài đặt Google Colab CLI.");
        return Err(Error::Invalid(format!(
            "Không thể cài Google Colab CLI: {line}"
        )));
    }

    let bin = find_colab_binary_in(Some(root)).ok_or_else(|| {
        Error::Invalid("Đã cài Google Colab CLI nhưng chưa tìm thấy tệp thực thi.".into())
    })?;
    let mut ver_cmd = Command::new(bin);
    ver_cmd.arg("version");
    let ver = run_command_timeout(&mut ver_cmd, Duration::from_secs(10), None)
        .ok()
        .and_then(|res| {
            let stdout = String::from_utf8_lossy(&res.stdout);
            parse_colab_version(&stdout)
        })
        .unwrap_or_else(|| "unknown".into());
    Ok(ver)
}

pub fn install_or_update_yt_dlp(root: &Path) -> Result<String> {
    if let Some(uv) = find_uv() {
        let mut cmd = Command::new(uv);
        cmd.args(["tool", "install", "--upgrade", "yt-dlp"]);
        let out = run_command_timeout(&mut cmd, Duration::from_secs(180), None)?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let line = last_non_empty_line(&stderr).unwrap_or("Không thể cài đặt yt-dlp.");
            return Err(Error::Invalid(format!("Không thể cài yt-dlp: {line}")));
        }
    } else if let Some(curl) = find_curl() {
        let (asset, target_name) = if cfg!(target_os = "macos") {
            ("yt-dlp_macos", "yt-dlp")
        } else if cfg!(windows) {
            ("yt-dlp.exe", "yt-dlp.exe")
        } else {
            ("yt-dlp", "yt-dlp")
        };
        let url = format!("https://github.com/yt-dlp/yt-dlp/releases/latest/download/{asset}");
        let bin_dir = root.join("bin");
        fs::create_dir_all(&bin_dir)?;
        let temp = tempfile::NamedTempFile::new_in(&bin_dir)?;
        let temp_path = temp.into_temp_path();
        let mut cmd = Command::new(curl);
        cmd.args(["-fsSL", "--max-time", "150", "-o"])
            .arg(&*temp_path)
            .arg(url);
        let out = run_command_timeout(&mut cmd, Duration::from_secs(180), None)?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let line = last_non_empty_line(&stderr).unwrap_or("Không thể tải yt-dlp.");
            return Err(Error::Invalid(format!("Không thể tải yt-dlp: {line}")));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&*temp_path, fs::Permissions::from_mode(0o755))?;
        }
        temp_path
            .persist(bin_dir.join(target_name))
            .map_err(|err| err.error)?;
    } else if let Some(python) = find_python() {
        let pip = ensure_venv_pip(&python, &root.join("tools").join("yt-dlp-venv"))?;
        let mut cmd = Command::new(pip);
        cmd.args(["install", "--upgrade", "yt-dlp"]);
        let out = run_command_timeout(&mut cmd, Duration::from_secs(240), None)?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let line = last_non_empty_line(&stderr).unwrap_or("Không thể cài đặt yt-dlp.");
            return Err(Error::Invalid(format!("Không thể cài yt-dlp: {line}")));
        }
    } else {
        return Err(Error::Invalid(
            "Cần có uv, curl hoặc Python 3 để tải yt-dlp.".into(),
        ));
    }

    let (_, version, _) = inspect_yt_dlp(root);
    version.ok_or_else(|| Error::Invalid("Đã cài yt-dlp nhưng chưa tìm thấy tệp thực thi.".into()))
}

pub struct PendingColabLogin {
    child: Child,
    stdin: Option<ChildStdin>,
    rx: Receiver<String>,
    transcript: String,
}

impl Drop for PendingColabLogin {
    fn drop(&mut self) {
        self.stdin.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriveAuthPrompt {
    pub url: String,
    pub session: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DriveAuthDecision {
    Continue,
    Cancel,
}

struct PendingDriveAuthState {
    prompt: DriveAuthPrompt,
    responder: Option<mpsc::Sender<DriveAuthDecision>>,
}

struct DriveAuthBridge {
    ui_attached: AtomicBool,
    open_browser: AtomicBool,
    state: Mutex<Option<PendingDriveAuthState>>,
}

impl DriveAuthBridge {
    fn new(ui_attached: bool) -> Self {
        Self {
            ui_attached: AtomicBool::new(ui_attached),
            open_browser: AtomicBool::new(true),
            state: Mutex::new(None),
        }
    }

    fn is_ui_attached(&self) -> bool {
        self.ui_attached.load(Ordering::SeqCst)
    }

    fn set_ui_attached(&self, enabled: bool) {
        self.ui_attached.store(enabled, Ordering::SeqCst);
    }

    fn should_open_browser(&self) -> bool {
        self.open_browser.load(Ordering::SeqCst)
    }

    fn set_open_browser(&self, enabled: bool) {
        self.open_browser.store(enabled, Ordering::SeqCst);
    }

    fn pending(&self) -> Option<DriveAuthPrompt> {
        self.state
            .lock()
            .ok()
            .and_then(|guard| guard.as_ref().map(|item| item.prompt.clone()))
    }

    fn set_pending(&self, prompt: DriveAuthPrompt, responder: mpsc::Sender<DriveAuthDecision>) {
        if let Ok(mut guard) = self.state.lock() {
            *guard = Some(PendingDriveAuthState {
                prompt,
                responder: Some(responder),
            });
        }
    }

    fn respond(&self, decision: DriveAuthDecision) -> bool {
        let sender = if let Ok(mut guard) = self.state.lock() {
            let tx = guard.as_mut().and_then(|item| item.responder.take());
            if decision == DriveAuthDecision::Cancel {
                *guard = None;
            }
            tx
        } else {
            None
        };
        sender.is_some_and(|tx| tx.send(decision).is_ok())
    }

    fn clear(&self) {
        if let Ok(mut guard) = self.state.lock() {
            *guard = None;
        }
    }
}

struct DriveAuthClearGuard<'a>(&'a DriveAuthBridge);

impl Drop for DriveAuthClearGuard<'_> {
    fn drop(&mut self) {
        self.0.clear();
    }
}

fn global_drive_auth() -> &'static DriveAuthBridge {
    static BRIDGE: OnceLock<DriveAuthBridge> = OnceLock::new();
    BRIDGE.get_or_init(|| DriveAuthBridge::new(false))
}

pub fn enable_interactive_drive_auth() {
    configure_interactive_drive_auth(true, true);
}

pub fn configure_interactive_drive_auth(enabled: bool, open_browser: bool) {
    let bridge = global_drive_auth();
    bridge.set_ui_attached(enabled);
    bridge.set_open_browser(open_browser);
}

pub fn pending_drive_auth() -> Option<DriveAuthPrompt> {
    global_drive_auth().pending()
}

pub fn confirm_drive_auth() -> bool {
    global_drive_auth().respond(DriveAuthDecision::Continue)
}

pub fn cancel_drive_auth() -> bool {
    global_drive_auth().respond(DriveAuthDecision::Cancel)
}

pub fn extract_drive_auth_url(text: &str) -> Option<String> {
    let search_slice = text
        .find("Google Drive Authorization needed")
        .or_else(|| text.find("Please visit:"))
        .map(|idx| &text[idx..])
        .or_else(|| {
            text.find("https://accounts.google.com/")
                .map(|idx| &text[idx..])
        })?;
    let start = search_slice.find("https://")?;
    let tail = &search_slice[start..];
    let end = tail
        .find(|c: char| c.is_whitespace() || matches!(c, ')' | ']' | '"' | '\''))
        .unwrap_or(tail.len());
    let url = tail[..end].trim();
    if url.starts_with("https://") && url.len() > "https://".len() {
        Some(url.to_string())
    } else {
        None
    }
}

pub fn run_colab_drivemount(
    colab_bin: &Path,
    session_config: Option<&Path>,
    session: &str,
    mount_point: &str,
    use_oauth2: bool,
    mount_timeout: Duration,
) -> Result<()> {
    run_colab_drivemount_with_bridge(
        colab_bin,
        session_config,
        session,
        mount_point,
        use_oauth2,
        mount_timeout,
        Duration::from_secs(300),
        global_drive_auth().should_open_browser(),
        global_drive_auth(),
    )
}

#[allow(clippy::too_many_arguments)]
fn run_colab_drivemount_with_bridge(
    colab_bin: &Path,
    session_config: Option<&Path>,
    session: &str,
    mount_point: &str,
    use_oauth2: bool,
    mount_timeout: Duration,
    auth_wait_timeout: Duration,
    open_browser: bool,
    bridge: &DriveAuthBridge,
) -> Result<()> {
    let mut cmd = Command::new(colab_bin);
    cmd.env("PYTHONUNBUFFERED", "1");
    #[cfg(unix)]
    {
        // Prevent colab_cli's webbrowser.open() from spawning a browser child
        // that inherits stdout/stderr pipes; Speeto opens the URL cleanly itself.
        cmd.env("BROWSER", "true");
    }
    if let Some(cfg) = session_config {
        cmd.arg("--config").arg(cfg);
    }
    if use_oauth2 {
        cmd.args(["--auth", "oauth2"]);
    }
    cmd.args(["drivemount", "-s", session, mount_point])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        extern "C" {
            fn setsid() -> i32;
        }
        // SAFETY: setsid(2) is POSIX async-signal-safe and detaches the child
        // from any controlling terminal so colab_cli reads from piped stdin
        // instead of opening /dev/tty.
        unsafe {
            cmd.pre_exec(|| {
                let _ = setsid();
                Ok(())
            });
        }
    }

    let mut child = cmd.spawn()?;
    let mut stdin = child.stdin.take();
    let (tx, rx) = mpsc::channel::<String>();
    if let Some(stdout) = child.stdout.take() {
        let tx_out = tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout)
                .lines()
                .map_while(std::result::Result::ok)
            {
                let _ = tx_out.send(line);
            }
        });
    }
    if let Some(stderr) = child.stderr.take() {
        std::thread::spawn(move || {
            for line in BufReader::new(stderr)
                .lines()
                .map_while(std::result::Result::ok)
            {
                let _ = tx.send(line);
            }
        });
    }

    let mut deadline = Instant::now() + mount_timeout;
    let mut prompted = false;
    let mut transcript = String::new();
    let mut pending_rx: Option<Receiver<DriveAuthDecision>> = None;
    let mut _clear_guard: Option<DriveAuthClearGuard<'_>> = None;

    loop {
        while let Ok(line) = rx.try_recv() {
            transcript.push_str(&line);
            transcript.push('\n');
        }

        if !prompted {
            if let Some(url) = extract_drive_auth_url(&transcript) {
                prompted = true;
                if !bridge.is_ui_attached() {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(Error::Invalid(
                        "Cần cấp quyền Google Drive cho Colab CLI (chế độ không có giao diện)."
                            .into(),
                    ));
                }
                if open_browser {
                    let _ = open_url_in_browser(&url);
                }
                let (resp_tx, resp_rx) = mpsc::channel();
                bridge.set_pending(
                    DriveAuthPrompt {
                        url,
                        session: session.to_string(),
                    },
                    resp_tx,
                );
                _clear_guard = Some(DriveAuthClearGuard(bridge));
                pending_rx = Some(resp_rx);
                deadline = Instant::now() + auth_wait_timeout;
            }
        }

        if let Some(decision_rx) = &pending_rx {
            match decision_rx.try_recv() {
                Ok(DriveAuthDecision::Continue) => {
                    if let Some(mut pipe) = stdin.take() {
                        let _ = pipe.write_all(b"\n");
                        let _ = pipe.flush();
                    }
                    pending_rx = None;
                    deadline = Instant::now() + mount_timeout;
                }
                Ok(DriveAuthDecision::Cancel) | Err(mpsc::TryRecvError::Disconnected) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(Error::Invalid("Đã bỏ qua cấp quyền Google Drive.".into()));
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }

        if let Some(status) = child.try_wait()? {
            std::thread::sleep(Duration::from_millis(80));
            while let Ok(line) = rx.try_recv() {
                transcript.push_str(&line);
                transcript.push('\n');
            }
            if status.success()
                && !transcript.contains("Drive credentials could not be propagated")
                && !transcript.contains("mount failed")
            {
                return Ok(());
            }
            if transcript.contains("Drive credentials could not be propagated") {
                return Err(Error::Invalid(
                    "Không thể xác thực Google Drive với Colab — hãy chọn đúng tài khoản Google đang dùng với Colab rồi thử lại."
                        .into(),
                ));
            }
            let detail = last_non_empty_line(&transcript)
                .unwrap_or("Không thể gắn Google Drive trên Colab.");
            return Err(Error::Invalid(format!(
                "Không thể gắn Google Drive trên Colab: {detail}"
            )));
        }

        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            let msg = if pending_rx.is_some() {
                "Hết thời gian chờ xác nhận cấp quyền Google Drive."
            } else {
                "Quá thời gian chờ khi gắn Google Drive trên Colab."
            };
            return Err(Error::Invalid(msg.into()));
        }

        std::thread::sleep(Duration::from_millis(50));
    }
}

pub fn open_url_in_browser(url: &str) -> Result<()> {
    let trimmed = url.trim();
    if !trimmed.starts_with("https://") {
        return Err(Error::Invalid("Đường dẫn đăng nhập không hợp lệ.".into()));
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(trimmed)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
    }
    #[cfg(target_os = "windows")]
    {
        Command::new("cmd")
            .args(["/C", "start", "", trimmed])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open")
            .arg(trimmed)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
    }
    Ok(())
}

pub fn start_colab_login(root: &Path) -> Result<(ColabLoginStart, Option<PendingColabLogin>)> {
    let bin = find_colab_binary_in(Some(root))
        .ok_or_else(|| Error::Invalid("Chưa tìm thấy Colab CLI trên máy.".into()))?;
    let mut cmd = Command::new(bin);
    cmd.env("PYTHONUNBUFFERED", "1")
        .args(["--auth", "oauth2", "whoami"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn()?;
    let stdin = child.stdin.take();
    let (tx, rx) = mpsc::channel::<String>();
    if let Some(stdout) = child.stdout.take() {
        let tx_out = tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout)
                .lines()
                .map_while(std::result::Result::ok)
            {
                let _ = tx_out.send(line);
            }
        });
    }
    if let Some(stderr) = child.stderr.take() {
        std::thread::spawn(move || {
            for line in BufReader::new(stderr)
                .lines()
                .map_while(std::result::Result::ok)
            {
                let _ = tx.send(line);
            }
        });
    }

    let mut pending = PendingColabLogin {
        child,
        stdin,
        rx,
        transcript: String::new(),
    };

    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(25) {
        while let Ok(line) = pending.rx.try_recv() {
            pending.transcript.push_str(&line);
            pending.transcript.push('\n');
        }
        if let Some(url) = extract_oauth_url(&pending.transcript) {
            let _ = open_url_in_browser(&url);
            return Ok((ColabLoginStart::NeedCode { url }, Some(pending)));
        }
        if let Some(exit) = pending.child.try_wait()? {
            std::thread::sleep(Duration::from_millis(80));
            while let Ok(line) = pending.rx.try_recv() {
                pending.transcript.push_str(&line);
                pending.transcript.push('\n');
            }
            if exit.success() {
                let status = inspect_colab(root);
                return Ok((ColabLoginStart::AlreadySignedIn(Box::new(status)), None));
            }
            let detail = last_non_empty_line(&pending.transcript)
                .unwrap_or("Không thể bắt đầu đăng nhập Google Colab.");
            return Err(Error::Invalid(format!(
                "Đăng nhập Google Colab lỗi: {detail}"
            )));
        }
        std::thread::sleep(Duration::from_millis(60));
    }
    Err(Error::Invalid(
        "Hết thời gian chờ liên kết đăng nhập Google Colab.".into(),
    ))
}

pub fn finish_colab_login(mut pending: PendingColabLogin, code: &str) -> Result<()> {
    let trimmed = code.trim();
    if trimmed.is_empty() || trimmed.contains('\n') || trimmed.contains('\r') {
        return Err(Error::Invalid("Mã xác thực Google không hợp lệ.".into()));
    }
    if let Some(mut stdin) = pending.stdin.take() {
        writeln!(stdin, "{trimmed}")?;
        stdin.flush()?;
    }
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(30) {
        while let Ok(line) = pending.rx.try_recv() {
            pending.transcript.push_str(&line);
            pending.transcript.push('\n');
        }
        if let Some(status) = pending.child.try_wait()? {
            std::thread::sleep(Duration::from_millis(80));
            while let Ok(line) = pending.rx.try_recv() {
                pending.transcript.push_str(&line);
                pending.transcript.push('\n');
            }
            if status.success() {
                return Ok(());
            }
            let detail = last_non_empty_line(&pending.transcript)
                .unwrap_or("Mã xác thực không đúng hoặc đã hết hạn.");
            return Err(Error::Invalid(format!(
                "Xác thực Google Colab thất bại: {detail}"
            )));
        }
        std::thread::sleep(Duration::from_millis(60));
    }
    Err(Error::Invalid(
        "Quá thời gian xác thực Google Colab.".into(),
    ))
}

fn colab_python_interpreter(colab_bin: &Path) -> Option<PathBuf> {
    if let Ok(raw) = fs::read_to_string(colab_bin) {
        if let Some(first) = raw.lines().next().and_then(|l| l.strip_prefix("#!")) {
            let trimmed = first.trim();
            if !trimmed.starts_with("/usr/bin/env") {
                let candidate = PathBuf::from(trimmed);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    find_python()
}

pub fn logout_colab(root: &Path) -> Result<()> {
    if let Some(bin) = find_colab_binary_in(Some(root)) {
        if let Some(python) = colab_python_interpreter(&bin) {
            let script = format!(
                concat!(
                    "try:\n",
                    "    import keyring\n",
                    "    keyring.delete_password({service:?}, {user:?})\n",
                    "except Exception:\n",
                    "    pass\n",
                ),
                service = COLAB_KEYRING_SERVICE,
                user = COLAB_KEYRING_USER,
            );
            let mut cmd = Command::new(python);
            cmd.args(["-c", &script]);
            let _ = run_command_timeout(&mut cmd, Duration::from_secs(15), None);
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let legacy = PathBuf::from(home).join(".config/colab-cli/token.json");
        if legacy.is_file() {
            let _ = fs::remove_file(legacy);
        }
    }
    Ok(())
}

pub fn stop_colab_session(root: &Path, name: &str) -> Result<()> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed == "?"
        || !trimmed
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
    {
        return Err(Error::Invalid("Tên phiên Colab không hợp lệ.".into()));
    }
    let bin = find_colab_binary_in(Some(root))
        .ok_or_else(|| Error::Invalid("Chưa tìm thấy Colab CLI trên máy.".into()))?;
    let mut cmd = Command::new(bin);
    cmd.args(["--auth", "oauth2", "stop", "-s", trimmed]);
    let out = run_command_timeout(&mut cmd, Duration::from_secs(45), None)?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let line = last_non_empty_line(&stderr)
            .or_else(|| last_non_empty_line(&stdout))
            .unwrap_or("Không thể dừng phiên Colab.");
        return Err(Error::Invalid(format!(
            "Không thể dừng phiên Colab: {line}"
        )));
    }
    Ok(())
}

pub fn default_hf_token_path() -> Result<PathBuf> {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        return Ok(PathBuf::from(xdg).join("speeto").join("hf_token"));
    }
    if let Some(home) = std::env::var_os("HOME") {
        return Ok(PathBuf::from(home).join(".config/speeto/hf_token"));
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return Ok(PathBuf::from(appdata).join("speeto").join("hf_token"));
    }
    Err(Error::Unavailable(
        "Không tìm thấy thư mục cấu hình trên máy.",
    ))
}

pub fn validate_hf_token_format(token: &str) -> Result<String> {
    let trimmed = token.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control() || matches!(ch, '"' | '\\'))
    {
        return Err(Error::Invalid("Token Hugging Face không hợp lệ.".into()));
    }
    Ok(trimmed.to_string())
}

pub fn save_hf_token(token: &str) -> Result<()> {
    let clean = validate_hf_token_format(token)?;
    crate::secrets::set_secret(crate::secrets::HF_TOKEN_KEY, &clean)?;
    if let Ok(legacy) = default_hf_token_path() {
        if legacy.is_file() {
            let _ = fs::remove_file(legacy);
        }
    }
    Ok(())
}

pub fn clear_hf_token() -> Result<()> {
    let _ = crate::secrets::delete_secret(crate::secrets::HF_TOKEN_KEY);
    if let Ok(path) = default_hf_token_path() {
        if path.is_file() {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

pub fn verify_hf_token(token: &str) -> Result<String> {
    let clean = validate_hf_token_format(token)?;
    let raw = if let Some(curl) = find_curl() {
        let cfg = format!("header = \"Authorization: Bearer {clean}\"\n");
        let mut cmd = Command::new(curl);
        cmd.args([
            "-fsS",
            "--max-time",
            "15",
            "-K",
            "-",
            "https://huggingface.co/api/whoami-v2",
        ]);
        let out = run_command_timeout(&mut cmd, Duration::from_secs(20), Some(cfg.as_bytes()))?;
        if !out.status.success() {
            return Err(Error::Invalid(
                "Token Hugging Face không hợp lệ hoặc không kết nối được tới Hugging Face.".into(),
            ));
        }
        String::from_utf8_lossy(&out.stdout).into_owned()
    } else if let Some(python) = find_python() {
        let script = concat!(
            "import os, urllib.request\n",
            "req = urllib.request.Request(\n",
            "    'https://huggingface.co/api/whoami-v2',\n",
            "    headers={'Authorization': 'Bearer ' + os.environ['FW_VERIFY_HF_TOKEN']},\n",
            ")\n",
            "with urllib.request.urlopen(req, timeout=15) as r:\n",
            "    print(r.read().decode('utf-8'))\n",
        );
        let mut cmd = Command::new(python);
        cmd.env("FW_VERIFY_HF_TOKEN", &clean).args(["-c", script]);
        let out = run_command_timeout(&mut cmd, Duration::from_secs(20), None)?;
        if !out.status.success() {
            return Err(Error::Invalid(
                "Token Hugging Face không hợp lệ hoặc không kết nối được tới Hugging Face.".into(),
            ));
        }
        String::from_utf8_lossy(&out.stdout).into_owned()
    } else {
        return Err(Error::Invalid(
            "Cần có curl hoặc Python 3 để kiểm tra token Hugging Face.".into(),
        ));
    };

    let parsed: serde_json::Value = serde_json::from_str(&raw).map_err(|_| {
        Error::Invalid(
            "Token Hugging Face không hợp lệ hoặc không kết nối được tới Hugging Face.".into(),
        )
    })?;
    parsed
        .get("name")
        .and_then(|value| value.as_str())
        .filter(|name| !name.trim().is_empty())
        .map(str::to_string)
        .ok_or_else(|| {
            Error::Invalid(
                "Token Hugging Face không hợp lệ hoặc không kết nối được tới Hugging Face.".into(),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_colab_version_and_update_hint() {
        let sample = "\n[colab] A new version of Colab CLI is available: 0.8.1 (current: 0.8.0)\n[colab] Run 'colab update' to update.\n\nVersion: 0.8.0\n";
        assert_eq!(parse_colab_version(sample).as_deref(), Some("0.8.0"));
        assert_eq!(parse_colab_update_hint(sample).as_deref(), Some("0.8.1"));
    }

    #[test]
    fn parses_colab_whoami_and_usage() {
        let whoami = "Auth provider: oauth2\nEmail:         user@example.com\nExpires in:    59m\n";
        assert_eq!(
            parse_colab_whoami(whoami),
            (Some("oauth2".into()), Some("user@example.com".into()))
        );
        let usage =
            "Current balance: 591.44 compute units\nUsage rate: 0.00/hr\nActive assignments: 2\n";
        assert_eq!(
            parse_colab_usage(usage),
            (
                Some("591.44 compute units".into()),
                Some("0.00/hr".into()),
                Some(2),
            )
        );
    }

    #[test]
    fn parses_colab_sessions_including_orphaned() {
        let raw = "\
[colab] A new version of Colab CLI is available: 0.8.1 (current: 0.8.0)
[fw-abc123] ep-1 | Hardware: L4 | Shape: Standard | Variant: GPU | Status: IDLE
[?] ep-2 | Hardware: T4 | Shape: High-RAM | Variant: GPU
";
        let sessions = parse_colab_sessions(raw);
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[0].name, "fw-abc123");
        assert_eq!(sessions[0].hardware, "L4");
        assert!(!sessions[0].orphaned);
        assert_eq!(sessions[1].name, "?");
        assert_eq!(sessions[1].hardware, "T4");
        assert!(sessions[1].orphaned);
    }

    #[test]
    fn extracts_oauth_url_and_masks_tokens() {
        let text = "To authorize colab-cli, visit:\n  https://accounts.google.com/o/oauth2/auth?client_id=123&scope=openid\nAfter approving...";
        assert_eq!(
            extract_oauth_url(text).as_deref(),
            Some("https://accounts.google.com/o/oauth2/auth?client_id=123&scope=openid")
        );
        let sample = format!("{}_{}", "hf", "1234567890abcdefghij");
        assert_eq!(mask_token(&sample), "hf_1234…ghij");
        assert_eq!(mask_token("hf_short"), "hf_…");
        assert_eq!(mask_token("1234"), "••••");
    }

    #[test]
    fn parses_rclone_outputs_and_validates_drive_folder() {
        assert_eq!(
            parse_rclone_version("rclone v1.69.1\n- os/version: ubuntu 24.04\n").as_deref(),
            Some("1.69.1")
        );
        let auth_out = "Paste the following into your remote machine --->\n{\"access_token\":\"abc\",\"token_type\":\"Bearer\",\"refresh_token\":\"xyz\"}\n<---End paste\n";
        let tok = extract_rclone_token_json(auth_out).unwrap();
        assert!(tok.contains("\"access_token\":\"abc\""));
        let conf = format_rclone_config(&tok);
        assert!(conf.contains("[speeto-drive]"));
        assert!(conf.contains("type = drive"));

        let about = r#"{"total":5497558138880,"used":107374182400,"free":5390183956480}"#;
        assert_eq!(
            parse_rclone_about_json(about),
            (Some(5497558138880), Some(107374182400), Some(5390183956480))
        );
        assert_eq!(format_bytes(5497558138880), "5.0 TB");
        assert_eq!(format_bytes(107374182400), "100.0 GB");
        assert_eq!(
            parse_rclone_dirs("gemma-4-12B-it/\nwhisper-large-v3-turbo/\n\n"),
            vec!["gemma-4-12B-it", "whisper-large-v3-turbo"]
        );

        assert_eq!(validate_drive_folder("  /Speeto/  ").unwrap(), "Speeto");
        assert_eq!(validate_drive_folder("").unwrap(), "Speeto");
        assert!(validate_drive_folder("../secret").is_err());
        assert!(validate_drive_folder("bad:name").is_err());
    }

    #[test]
    fn parse_ffmpeg_version_handles_release_and_btbn_builds() {
        assert_eq!(
            parse_ffmpeg_version(
                "ffmpeg version 6.1.1-3ubuntu5 Copyright (c) 2000-2023 the FFmpeg developers\n"
            )
            .as_deref(),
            Some("6.1.1-3ubuntu5")
        );
        assert_eq!(
            parse_ffmpeg_version(
                "\nffmpeg version N-119234-g1234567-20250412 Copyright (c) 2000-2025\n"
            )
            .as_deref(),
            Some("N-119234-g1234567-20250412")
        );
        assert_eq!(parse_ffmpeg_version("ffprobe version 6.1.1"), None);
        assert_eq!(parse_ffmpeg_version(""), None);
    }

    #[test]
    fn extract_drive_auth_url_parses_colab_drivemount_output() {
        let output = "\
[colab] Intercepted Drive Auth Request. Connecting to https://colab.research.google.com...

[colab] REQUIRED: Google Drive Authorization needed.
Please visit:

https://accounts.google.com/o/oauth2/auth?client_id=abc&scope=https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fdrive&state=xyz

[colab] Opened the authorization page in your default browser.
Press Enter after you have granted access... ";
        assert_eq!(
            extract_drive_auth_url(output).as_deref(),
            Some("https://accounts.google.com/o/oauth2/auth?client_id=abc&scope=https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fdrive&state=xyz")
        );
        assert_eq!(extract_drive_auth_url("no url here"), None);
    }

    #[cfg(unix)]
    #[test]
    fn run_colab_drivemount_waits_for_user_confirm_and_resumes() {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("mock_colab");
        fs::write(
            &script,
            concat!(
                "#!/usr/bin/env python3\n",
                "import sys\n",
                "print('[colab] REQUIRED: Google Drive Authorization needed.')\n",
                "print('Please visit:')\n",
                "print('')\n",
                "print('https://accounts.google.com/o/oauth2/v2/auth?drive=1')\n",
                "print('')\n",
                "sys.stdout.write('Press Enter after you have granted access... ')\n",
                "sys.stdout.flush()\n",
                "sys.stdin.readline()\n",
                "print('[colab] Credentials propagated. Resuming mount...')\n",
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

        let bridge = Arc::new(DriveAuthBridge::new(true));
        let bridge_worker = Arc::clone(&bridge);
        let script_path = script.clone();
        let handle = std::thread::spawn(move || {
            run_colab_drivemount_with_bridge(
                &script_path,
                None,
                "test-session",
                "/content/drive",
                false,
                Duration::from_secs(5),
                Duration::from_secs(10),
                false,
                &bridge_worker,
            )
        });

        let started = Instant::now();
        let prompt = loop {
            if let Some(p) = bridge.pending() {
                break p;
            }
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "timed out waiting for Drive auth prompt"
            );
            std::thread::sleep(Duration::from_millis(25));
        };
        assert_eq!(
            prompt.url,
            "https://accounts.google.com/o/oauth2/v2/auth?drive=1"
        );
        assert_eq!(prompt.session, "test-session");
        assert!(bridge.respond(DriveAuthDecision::Continue));

        let res = handle.join().unwrap();
        assert!(res.is_ok(), "expected Ok, got: {res:?}");
        assert!(bridge.pending().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn run_colab_drivemount_handles_user_cancel() {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("mock_colab");
        fs::write(
            &script,
            concat!(
                "#!/usr/bin/env python3\n",
                "import sys\n",
                "print('[colab] REQUIRED: Google Drive Authorization needed.')\n",
                "print('Please visit:')\n",
                "print('https://accounts.google.com/o/oauth2/v2/auth?drive=cancel')\n",
                "sys.stdout.flush()\n",
                "sys.stdin.readline()\n",
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

        let bridge = Arc::new(DriveAuthBridge::new(true));
        let bridge_worker = Arc::clone(&bridge);
        let script_path = script.clone();
        let handle = std::thread::spawn(move || {
            run_colab_drivemount_with_bridge(
                &script_path,
                None,
                "cancel-session",
                "/content/drive",
                false,
                Duration::from_secs(5),
                Duration::from_secs(10),
                false,
                &bridge_worker,
            )
        });

        let started = Instant::now();
        while bridge.pending().is_none() {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "timed out waiting for Drive auth prompt"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(bridge.respond(DriveAuthDecision::Cancel));
        assert!(bridge.pending().is_none());

        let res = handle.join().unwrap();
        assert!(res.is_err());
        assert!(bridge.pending().is_none());
    }

    #[test]
    fn drive_auth_bridge_toggles_ui_and_browser_flags() {
        let bridge = DriveAuthBridge::new(false);
        assert!(!bridge.is_ui_attached());
        assert!(bridge.should_open_browser());

        bridge.set_ui_attached(true);
        bridge.set_open_browser(false);
        assert!(bridge.is_ui_attached());
        assert!(!bridge.should_open_browser());

        configure_interactive_drive_auth(true, false);
        assert!(global_drive_auth().is_ui_attached());
        assert!(!global_drive_auth().should_open_browser());

        configure_interactive_drive_auth(false, true);
        assert!(!global_drive_auth().is_ui_attached());
        assert!(global_drive_auth().should_open_browser());
    }
}
