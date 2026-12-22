use crate::model::{Media, SubtitleCue, SubtitleTrack};
use crate::{Error, Result};
use serde_json::Value;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::RwLock;
use std::thread;
use std::time::{Duration, Instant};

const MAX_MEDIA_MS: u64 = 180 * 60 * 1000;
const MAX_MEDIA_BYTES: u64 = 12 * 1024 * 1024 * 1024;
const OUTPUT_LIMIT: usize = 4 * 1024 * 1024;
const FORMAT_LIST: &str = "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,mp3,wav,flac,aac,ogg";

pub type ProbedMedia = (Media, Vec<(SubtitleTrack, Vec<SubtitleCue>)>);

pub trait MediaProcessor: Send + Sync {
    fn available(&self) -> (bool, bool);
    fn probe(&self, path: &Path) -> Result<ProbedMedia>;
    fn extract_audio(&self, source: &Path, output: &Path) -> Result<()>;
    fn reload(&self, _root: Option<&Path>) {}
}

pub struct Ffmpeg {
    bins: RwLock<(Option<PathBuf>, Option<PathBuf>)>,
}

impl Ffmpeg {
    pub fn new(root: Option<&Path>) -> Self {
        Self {
            bins: RwLock::new((
                executable_in("ffmpeg", root),
                executable_in("ffprobe", root),
            )),
        }
    }

    #[cfg(test)]
    pub(crate) fn paths(&self) -> (Option<PathBuf>, Option<PathBuf>) {
        self.bins.read().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl Default for Ffmpeg {
    fn default() -> Self {
        Self::new(None)
    }
}

fn is_valid_executable_path(path: &Path) -> bool {
    path.is_absolute()
        && path.is_file()
        && (!cfg!(windows)
            || path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")))
}

pub fn executable_in(name: &str, root: Option<&Path>) -> Option<PathBuf> {
    let file_name = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    let override_key = format!("SPEETO_{}", name.to_ascii_uppercase());
    if let Some(custom) = std::env::var_os(override_key).map(PathBuf::from) {
        if is_valid_executable_path(&custom) {
            return Some(custom);
        }
    }
    if let Some(root) = root {
        let base = if root.is_absolute() {
            root.to_path_buf()
        } else if let Ok(cwd) = std::env::current_dir() {
            cwd.join(root)
        } else {
            root.to_path_buf()
        };
        let candidate = base.join("bin").join(&file_name);
        if is_valid_executable_path(&candidate) {
            return Some(candidate);
        }
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        if home.is_absolute() {
            let candidate = home.join(".local/bin").join(&file_name);
            if is_valid_executable_path(&candidate) {
                return Some(candidate);
            }
        }
    }
    #[cfg(target_os = "windows")]
    let system: Vec<PathBuf> = std::env::var_os("ProgramFiles")
        .map(|dir| {
            PathBuf::from(dir)
                .join("FFmpeg")
                .join("bin")
                .join(&file_name)
        })
        .into_iter()
        .collect();
    #[cfg(not(target_os = "windows"))]
    let system = vec![
        PathBuf::from("/usr/bin").join(&file_name),
        PathBuf::from("/usr/local/bin").join(&file_name),
        PathBuf::from("/opt/homebrew/bin").join(&file_name),
    ];
    if let Some(path) = system.into_iter().find(|p| is_valid_executable_path(p)) {
        return Some(path);
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            if !dir.is_absolute() {
                continue;
            }
            let candidate = dir.join(&file_name);
            if is_valid_executable_path(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn drain(mut pipe: impl Read) -> io::Result<(Vec<u8>, bool)> {
    let mut bytes = Vec::new();
    let mut buffer = [0; 8192];
    let mut overflow = false;
    loop {
        let count = pipe.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        let capacity = OUTPUT_LIMIT.saturating_sub(bytes.len());
        bytes.extend_from_slice(&buffer[..count.min(capacity)]);
        overflow |= count > capacity;
    }
    Ok((bytes, overflow))
}

pub(crate) fn run(command: &mut Command, timeout: Duration) -> Result<Vec<u8>> {
    #[cfg(windows)]
    use std::os::windows::process::CommandExt;
    command.env_clear().env("LC_ALL", "C");
    #[cfg(windows)]
    {
        command.creation_flags(0x08000000);
        if let Some(root) = std::env::var_os("SystemRoot") {
            command.env("SystemRoot", root);
        }
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = child.stdout.take().expect("stdout is piped");
    let stderr = child.stderr.take().expect("stderr is piped");
    let out = thread::spawn(move || drain(stdout));
    let err = thread::spawn(move || drain(stderr));
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(30)),
            result => {
                let _ = child.kill();
                let _ = child.wait();
                break match result {
                    Err(error) => Err(Error::Io(error)),
                    _ => Err(Error::Invalid(
                        "FFmpeg / FFprobe vượt thời gian xử lý.".into(),
                    )),
                };
            }
        }
    };
    let (bytes, out_overflow) = out
        .join()
        .map_err(|_| Error::Invalid("Không thể đọc phản hồi media.".into()))??;
    let (_, err_overflow) = err
        .join()
        .map_err(|_| Error::Invalid("Không thể đọc phản hồi media.".into()))??;
    if !status?.success() || out_overflow || err_overflow {
        return Err(Error::Invalid(
            "Không thể đọc tệp media. Hãy kiểm tra định dạng và quyền truy cập.".into(),
        ));
    }
    Ok(bytes)
}

fn input_options(command: &mut Command) -> &mut Command {
    command.args([
        "-hide_banner",
        "-v",
        "error",
        "-protocol_whitelist",
        "file,pipe",
        "-format_whitelist",
        FORMAT_LIST,
        "-max_alloc",
        "134217728",
    ])
}

/// Silent 24 kHz mono WAV used as a stand-in dubbed track in simulation mode.
pub(crate) fn silent_wav_bytes(duration_ms: u64) -> Vec<u8> {
    const RATE: u32 = 24_000;
    let samples = (duration_ms.saturating_mul(RATE as u64) / 1000).min(32_000_000) as usize;
    let data_len = (samples * 2) as u32;
    let mut bytes = Vec::with_capacity(44 + samples * 2);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&RATE.to_le_bytes());
    bytes.extend_from_slice(&(RATE * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    bytes.resize(44 + samples * 2, 0);
    bytes
}

pub fn validate_media_path(path: &Path) -> Result<PathBuf> {
    let path = path.canonicalize()?;
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ![
        "mp4", "mov", "mkv", "webm", "mp3", "wav", "flac", "m4a", "aac", "ogg", "opus",
    ]
    .contains(&extension.as_str())
    {
        return Err(Error::Invalid(
            "Chọn MP4, MOV, MKV, WebM, MP3, WAV, FLAC, M4A, AAC, OGG hoặc Opus.".into(),
        ));
    }
    let metadata = path.metadata()?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > MAX_MEDIA_BYTES {
        return Err(Error::Invalid(
            "Tệp media phải có dữ liệu và tối đa 12 GiB.".into(),
        ));
    }
    Ok(path)
}

impl MediaProcessor for Ffmpeg {
    fn reload(&self, root: Option<&Path>) {
        let mut bins = self.bins.write().unwrap_or_else(|e| e.into_inner());
        *bins = (
            executable_in("ffmpeg", root),
            executable_in("ffprobe", root),
        );
    }

    fn available(&self) -> (bool, bool) {
        let bins = self.bins.read().unwrap_or_else(|e| e.into_inner());
        (bins.0.is_some(), bins.1.is_some())
    }

    fn probe(&self, path: &Path) -> Result<ProbedMedia> {
        let (ffmpeg, ffprobe) = self.bins.read().unwrap_or_else(|e| e.into_inner()).clone();
        let exe = ffprobe.as_ref().ok_or(Error::Unavailable(
            "Cần cài FFprobe để đọc thông tin video.",
        ))?;
        let mut command = Command::new(exe);
        input_options(&mut command)
            .args(["-show_format", "-show_streams", "-of", "json", "-i"])
            .arg(path);
        let result: Value = serde_json::from_slice(&run(&mut command, Duration::from_secs(25))?)?;
        let stream = result["streams"]
            .as_array()
            .ok_or_else(|| Error::Invalid("Không tìm thấy track media.".into()))?;
        let duration_ms = result["format"]["duration"]
            .as_str()
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|duration| {
                duration.is_finite() && *duration > 0.0 && *duration <= MAX_MEDIA_MS as f64 / 1000.0
            })
            .map(|duration| (duration * 1000.0).round() as u64)
            .filter(|duration| *duration > 0)
            .ok_or_else(|| {
                Error::Invalid("Thời lượng tệp không hợp lệ hoặc vượt quá 180 phút.".into())
            })?;
        if stream.len() > 32
            || stream.iter().any(|track| {
                ["width", "height"]
                    .iter()
                    .any(|key| track[*key].as_u64().unwrap_or(0) > 8192)
            })
        {
            return Err(Error::Invalid(
                "Tệp media vượt giới hạn số track hoặc kích thước hình ảnh.".into(),
            ));
        }
        let audio_tracks = stream
            .iter()
            .filter(|track| track["codec_type"] == "audio")
            .count();
        if audio_tracks == 0 {
            return Err(Error::Invalid(
                "Tệp cần có ít nhất một track âm thanh.".into(),
            ));
        }
        let media = Media {
            file_name: path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            bytes: path.metadata()?.len(),
            duration_ms,
            video: stream.iter().any(|track| {
                track["codec_type"] == "video" && track["disposition"]["attached_pic"] != 1
            }),
            audio_tracks,
        };
        let mut tracks = Vec::new();
        if let Some(exe) = &ffmpeg {
            for subtitle in stream
                .iter()
                .filter(|track| {
                    track["codec_type"] == "subtitle"
                        && matches!(
                            track["codec_name"].as_str(),
                            Some("subrip" | "mov_text" | "webvtt" | "ass" | "ssa")
                        )
                })
                .take(4)
            {
                let Some(index) = subtitle["index"].as_u64() else {
                    continue;
                };
                let mut cmd = Command::new(exe);
                input_options(&mut cmd)
                    .args(["-nostdin", "-i"])
                    .arg(path)
                    .arg("-map")
                    .arg(format!("0:{index}"))
                    .args(["-f", "srt", "pipe:1"]);
                if let Ok(output) = run(&mut cmd, Duration::from_secs(12)) {
                    let track_id = format!("embedded-{index}");
                    if let Ok(track) = subtitle_track(
                        track_id,
                        format!(
                            "{} · #{index}",
                            subtitle["tags"]["language"].as_str().unwrap_or("—")
                        ),
                        &String::from_utf8_lossy(&output),
                        duration_ms,
                    ) {
                        tracks.push(track);
                    }
                }
            }
        }
        Ok((media, tracks))
    }

    fn extract_audio(&self, source: &Path, output: &Path) -> Result<()> {
        let ffmpeg = self
            .bins
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .0
            .clone();
        let exe = ffmpeg
            .as_ref()
            .ok_or(Error::Unavailable("Cần cài FFmpeg để trích xuất âm thanh."))?;
        let mut command = Command::new(exe);
        input_options(&mut command)
            .args(["-nostdin", "-y", "-threads", "2", "-i"])
            .arg(source)
            .args([
                "-map",
                "0:a:0",
                "-vn",
                "-sn",
                "-dn",
                "-ac",
                "1",
                "-ar",
                "16000",
                "-c:a",
                "flac",
                "-t",
                "10800",
                "-fs",
                "419430400",
                "-f",
                "flac",
            ])
            .arg(output);
        run(&mut command, Duration::from_secs(300)).map(|_| ())
    }
}

pub fn read_subtitles(path: &Path, duration: u64) -> Result<(SubtitleTrack, Vec<SubtitleCue>)> {
    let filename = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !["srt", "vtt"].contains(&extension.as_str()) || !path.is_file() {
        return Err(Error::Invalid("Chọn tệp phụ đề SRT hoặc VTT.".into()));
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(OUTPUT_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > OUTPUT_LIMIT {
        return Err(Error::Invalid("Tệp phụ đề vượt quá 4 MB.".into()));
    }
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| Error::Invalid("Phụ đề cần sử dụng mã hóa UTF-8.".into()))?;
    subtitle_track("external".into(), filename, text, duration)
}

pub fn parse_time(value: &str) -> Option<u64> {
    let (clock, fraction) = value.split_once([',', '.'])?;
    if fraction.len() != 3 || !fraction.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let units: Vec<u64> = clock
        .split(':')
        .map(str::parse)
        .collect::<std::result::Result<_, _>>()
        .ok()?;
    let (hours, minutes, seconds) = match units.as_slice() {
        [minutes, seconds] => (0, *minutes, *seconds),
        [hours, minutes, seconds] => (*hours, *minutes, *seconds),
        _ => return None,
    };
    if hours > 24 || minutes > 59 || seconds > 59 {
        return None;
    }
    Some(((hours * 60 + minutes) * 60 + seconds) * 1000 + fraction.parse::<u64>().ok()?)
}

pub fn subtitle_track(
    id: String,
    label: String,
    input: &str,
    duration: u64,
) -> Result<(SubtitleTrack, Vec<SubtitleCue>)> {
    let normalized = input
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let mut lines = normalized.lines().peekable();
    let mut cues = Vec::<SubtitleCue>::new();
    let mut last_start = 0;
    let mut covered_until = 0;
    let mut covered = 0;
    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        if trimmed.starts_with("NOTE") || matches!(trimmed, "STYLE" | "REGION") {
            while lines.next_if(|line| !line.trim().is_empty()).is_some() {}
            continue;
        }
        let Some((start, end)) = trimmed.split_once("-->") else {
            continue;
        };
        let start = parse_time(start.trim());
        let end = end.split_whitespace().next().and_then(parse_time);
        let (Some(start_ms), Some(end_ms)) = (start, end) else {
            return Err(Error::Invalid(
                "Phụ đề có mốc thời gian sai định dạng.".into(),
            ));
        };
        let mut text = String::new();
        while let Some(line) = lines.next_if(|line| !line.trim().is_empty()) {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(line.trim());
        }
        if start_ms < last_start
            || start_ms >= end_ms
            || end_ms > duration + 100
            || text.is_empty()
            || text.len() > 4000
            || cues.len() >= 5000
        {
            return Err(Error::Invalid(
                "Phụ đề có đoạn sai thứ tự, sai thời lượng hoặc vượt giới hạn.".into(),
            ));
        }
        let end_ms = end_ms.min(duration);
        if start_ms >= end_ms {
            return Err(Error::Invalid("Phụ đề nằm ngoài thời lượng media.".into()));
        }
        covered += end_ms.saturating_sub(covered_until.max(start_ms));
        covered_until = covered_until.max(end_ms);
        last_start = start_ms;
        cues.push(SubtitleCue {
            start_ms,
            end_ms,
            text,
        });
    }
    if cues.is_empty() {
        return Err(Error::Invalid("Không tìm thấy đoạn phụ đề hợp lệ.".into()));
    }
    Ok((
        SubtitleTrack {
            id,
            label,
            cue_count: cues.len(),
            coverage: covered.saturating_mul(100) / duration.max(1),
            sample: cues.iter().take(3).cloned().collect(),
        },
        cues,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn executable_in_prefers_root_bin_and_ffmpeg_reloads_live() {
        let dir = tempfile::tempdir().unwrap();
        let bin_dir = dir.path().join("bin");
        fs::create_dir_all(&bin_dir).unwrap();
        let ff_name = if cfg!(windows) {
            "ffmpeg.exe"
        } else {
            "ffmpeg"
        };
        let fp_name = if cfg!(windows) {
            "ffprobe.exe"
        } else {
            "ffprobe"
        };
        let ff_path = bin_dir.join(ff_name);
        let fp_path = bin_dir.join(fp_name);
        fs::write(&ff_path, b"fake").unwrap();
        fs::write(&fp_path, b"fake").unwrap();

        let processor = Ffmpeg::default();
        assert_eq!(
            executable_in("ffmpeg", Some(dir.path())),
            Some(ff_path.clone())
        );
        assert_eq!(
            executable_in("ffprobe", Some(dir.path())),
            Some(fp_path.clone())
        );

        processor.reload(Some(dir.path()));
        assert_eq!(processor.available(), (true, true));
        assert_eq!(processor.paths(), (Some(ff_path), Some(fp_path)));
    }
}
