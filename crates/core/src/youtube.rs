use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct YoutubeItem {
    pub id: String,
    pub title: String,
    pub url: String,
    pub duration_ms: Option<u64>,
    pub index: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct YoutubePlaylist {
    pub title: String,
    pub entries: Vec<YoutubeItem>,
}

pub fn find_yt_dlp_in(root: Option<&Path>) -> Option<PathBuf> {
    if let Some(custom) = std::env::var_os("SPEETO_YT_DLP") {
        let path = PathBuf::from(custom);
        if path.is_file() {
            return Some(path);
        }
    }
    let name = if cfg!(windows) {
        "yt-dlp.exe"
    } else {
        "yt-dlp"
    };
    if let Some(root) = root {
        for candidate in [
            root.join("bin").join(name),
            root.join("tools")
                .join("yt-dlp-venv")
                .join("bin")
                .join(name),
        ] {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let candidate = PathBuf::from(home).join(".local/bin").join(name);
        if candidate.is_file() {
            return Some(candidate);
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

pub fn find_yt_dlp() -> Option<PathBuf> {
    find_yt_dlp_in(None)
}

pub fn validate_youtube_url(raw: &str) -> Result<String> {
    let url = raw.trim();
    if url.is_empty() {
        return Err(Error::Invalid(
            "Hãy nhập đường dẫn video hoặc danh sách phát YouTube.".into(),
        ));
    }
    if url.starts_with('-') || url.chars().any(char::is_whitespace) {
        return Err(Error::Invalid("Đường dẫn YouTube không hợp lệ.".into()));
    }
    let lower = url.to_ascii_lowercase();
    let valid_scheme = lower.starts_with("https://") || lower.starts_with("http://");
    let valid_host = lower.contains("youtube.com/")
        || lower.contains("youtu.be/")
        || lower.ends_with("youtube.com");
    if !valid_scheme || !valid_host {
        return Err(Error::Invalid(
            "Chỉ hỗ trợ đường dẫn YouTube (youtube.com hoặc youtu.be).".into(),
        ));
    }
    Ok(url.to_string())
}

#[derive(Deserialize)]
struct RawYoutubeDump {
    id: Option<String>,
    title: Option<String>,
    webpage_url: Option<String>,
    url: Option<String>,
    duration: Option<f64>,
    entries: Option<Vec<Option<RawYoutubeEntry>>>,
}

#[derive(Deserialize)]
struct RawYoutubeEntry {
    id: Option<String>,
    title: Option<String>,
    webpage_url: Option<String>,
    url: Option<String>,
    duration: Option<f64>,
    availability: Option<String>,
}

fn clean_title(raw: Option<String>, fallback: &str) -> String {
    let text = raw.unwrap_or_default();
    let cleaned = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() {
        fallback.to_string()
    } else {
        cleaned
    }
}

fn is_unavailable_entry(title: &str, availability: Option<&str>) -> bool {
    let low = title.to_ascii_lowercase();
    low == "[deleted video]"
        || low == "[private video]"
        || matches!(
            availability,
            Some("private" | "needs_auth" | "subscriber_only")
        )
}

fn canonical_watch_url(id: &str, url: Option<String>, webpage: Option<String>) -> String {
    if let Some(link) = webpage.or(url) {
        let trimmed = link.trim();
        if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            return trimmed.to_string();
        }
    }
    format!("https://www.youtube.com/watch?v={id}")
}

fn parse_dump_json(raw_json: &str, fallback_url: &str) -> Result<YoutubePlaylist> {
    let dump: RawYoutubeDump = serde_json::from_str(raw_json).map_err(|err| {
        Error::Invalid(format!("Không đọc được danh sách video từ yt-dlp: {err}"))
    })?;

    if let Some(raw_entries) = dump.entries {
        let playlist_title = clean_title(dump.title, "Danh sách phát YouTube");
        let mut entries = Vec::new();
        for entry in raw_entries.into_iter().flatten() {
            let Some(id) = entry.id.filter(|v| !v.trim().is_empty()) else {
                continue;
            };
            let title = clean_title(entry.title, &id);
            if is_unavailable_entry(&title, entry.availability.as_deref()) {
                continue;
            }
            let url = canonical_watch_url(&id, entry.url, entry.webpage_url);
            let duration_ms = entry
                .duration
                .filter(|d| d.is_finite() && *d > 0.0)
                .map(|d| (d * 1000.0).round() as u64);
            entries.push(YoutubeItem {
                id,
                title,
                url,
                duration_ms,
                index: entries.len() + 1,
            });
        }
        if entries.is_empty() {
            return Err(Error::Invalid(
                "Danh sách phát không có video công khai nào có thể tải.".into(),
            ));
        }
        return Ok(YoutubePlaylist {
            title: playlist_title,
            entries,
        });
    }

    let id = dump
        .id
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "video".into());
    let title = clean_title(dump.title, &id);
    let url = canonical_watch_url(
        &id,
        dump.url,
        dump.webpage_url.or(Some(fallback_url.into())),
    );
    let duration_ms = dump
        .duration
        .filter(|d| d.is_finite() && *d > 0.0)
        .map(|d| (d * 1000.0).round() as u64);
    Ok(YoutubePlaylist {
        title: title.clone(),
        entries: vec![YoutubeItem {
            id,
            title,
            url,
            duration_ms,
            index: 1,
        }],
    })
}

pub fn probe_playlist(raw_url: &str) -> Result<YoutubePlaylist> {
    probe_playlist_in(raw_url, None)
}

pub fn probe_playlist_in(raw_url: &str, root: Option<&Path>) -> Result<YoutubePlaylist> {
    let url = validate_youtube_url(raw_url)?;
    let bin = find_yt_dlp_in(root).ok_or(Error::Unavailable(
        "Chưa tìm thấy yt-dlp trên máy. Hãy cài yt-dlp (hoặc đặt SPEETO_YT_DLP) để nhập từ YouTube.",
    ))?;
    let output = Command::new(bin)
        .args([
            "--flat-playlist",
            "--dump-single-json",
            "--no-warnings",
            "--ignore-errors",
            "--",
            &url,
        ])
        .output()?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() && stdout.trim().is_empty() {
        let line = stderr
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("Không thể truy cập đường dẫn YouTube.");
        return Err(Error::Invalid(format!("yt-dlp lỗi: {line}")));
    }
    parse_dump_json(stdout.trim(), &url)
}

fn sanitize_slug(text: &str, max_chars: usize) -> String {
    let slug: String = text
        .chars()
        .take(max_chars)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "video".into()
    } else {
        trimmed.into()
    }
}

pub fn download_video(item: &YoutubeItem, dest_dir: &Path) -> Result<PathBuf> {
    download_video_in(item, dest_dir, None)
}

pub fn download_video_in(
    item: &YoutubeItem,
    dest_dir: &Path,
    root: Option<&Path>,
) -> Result<PathBuf> {
    let url = validate_youtube_url(&item.url)?;
    let bin = find_yt_dlp_in(root).ok_or(Error::Unavailable(
        "Chưa tìm thấy yt-dlp trên máy. Hãy cài yt-dlp để tải video YouTube.",
    ))?;
    fs::create_dir_all(dest_dir)?;

    let safe_id = sanitize_slug(&item.id, 24);
    let existing_suffix = format!("-{safe_id}.mp4");
    if let Ok(entries) = fs::read_dir(dest_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file()
                && path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|name| name.ends_with(&existing_suffix))
                && path.metadata().is_ok_and(|meta| meta.len() > 0)
            {
                return Ok(path.canonicalize()?);
            }
        }
    }

    let stem = format!(
        "{:02}-{}-{}",
        item.index,
        sanitize_slug(&item.title, 48),
        safe_id
    );
    let template = dest_dir.join(format!("{stem}.%(ext)s"));
    let template_str = template.to_str().ok_or(Error::Unavailable(
        "Thư mục tải xuống cần là Unicode hợp lệ.",
    ))?;

    let output = Command::new(bin)
        .args([
            "--no-playlist",
            "--no-warnings",
            "--no-part",
            "-f",
            "bestvideo[ext=mp4][height<=720]+bestaudio[ext=m4a]/best[ext=mp4][height<=720]/best[height<=720]/best",
            "--merge-output-format",
            "mp4",
            "-o",
            template_str,
            "--print",
            "after_move:filepath",
            "--",
            &url,
        ])
        .output()?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        let line = stderr
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("Không thể tải video từ YouTube.");
        return Err(Error::Invalid(format!(
            "Tải video “{}” thất bại: {line}",
            item.title
        )));
    }

    if let Some(printed) = stdout.lines().rev().find(|l| !l.trim().is_empty()) {
        let candidate = PathBuf::from(printed.trim());
        if candidate.is_file() {
            return Ok(candidate.canonicalize()?);
        }
    }
    let fallback = dest_dir.join(format!("{stem}.mp4"));
    if fallback.is_file() {
        return Ok(fallback.canonicalize()?);
    }
    Err(Error::Invalid(format!(
        "Không tìm thấy tệp sau khi tải “{}”.",
        item.title
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_youtube_urls_and_rejects_flags() {
        assert!(validate_youtube_url("https://www.youtube.com/playlist?list=PL123").is_ok());
        assert!(validate_youtube_url("https://youtu.be/vStJoetOxJg").is_ok());
        assert!(validate_youtube_url("--exec whoami").is_err());
        assert!(validate_youtube_url("https://example.com/video.mp4").is_err());
        assert!(validate_youtube_url("   ").is_err());
    }

    #[test]
    fn parses_playlist_dump_and_skips_private_entries() {
        let sample = r#"{
            "title": "Machine Learning Course",
            "entries": [
                {"id": "abc123", "title": "Lesson 1: Intro", "duration": 165.0},
                {"id": "del999", "title": "[Deleted video]", "duration": null},
                {"id": "priv1", "title": "Secret", "availability": "private"},
                {"id": "def456", "title": "Lesson 2: Regression", "url": "https://www.youtube.com/watch?v=def456", "duration": 310.5}
            ]
        }"#;
        let playlist =
            parse_dump_json(sample, "https://www.youtube.com/playlist?list=PL1").unwrap();
        assert_eq!(playlist.title, "Machine Learning Course");
        assert_eq!(playlist.entries.len(), 2);
        assert_eq!(playlist.entries[0].index, 1);
        assert_eq!(
            playlist.entries[0].url,
            "https://www.youtube.com/watch?v=abc123"
        );
        assert_eq!(playlist.entries[0].duration_ms, Some(165_000));
        assert_eq!(playlist.entries[1].index, 2);
        assert_eq!(playlist.entries[1].title, "Lesson 2: Regression");
        assert_eq!(playlist.entries[1].duration_ms, Some(310_500));
    }

    #[test]
    fn parses_single_video_dump() {
        let sample = r#"{
            "id": "vStJoetOxJg",
            "title": "Welcome to Machine Learning",
            "webpage_url": "https://www.youtube.com/watch?v=vStJoetOxJg",
            "duration": 164.8
        }"#;
        let playlist =
            parse_dump_json(sample, "https://www.youtube.com/watch?v=vStJoetOxJg").unwrap();
        assert_eq!(playlist.entries.len(), 1);
        assert_eq!(playlist.entries[0].id, "vStJoetOxJg");
        assert_eq!(playlist.entries[0].duration_ms, Some(164_800));
    }
}
