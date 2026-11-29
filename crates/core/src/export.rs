use crate::model::{ExportFormat, ExportPreview, Job, Status};
use crate::{Error, Result};
use serde_json::json;
use std::fmt::Write as _;

pub fn count_warnings(job: &Job) -> usize {
    job.findings
        .iter()
        .filter(|finding| {
            job.segments
                .iter()
                .any(|segment| segment.id == finding.segment_id && !segment.reviewed)
        })
        .count()
}

pub fn clock(ms: u64, separator: char) -> String {
    format!(
        "{:02}:{:02}:{:02}{separator}{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

fn subtitle_text(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn markdown(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('!', "\\!")
        .replace('[', "\\[")
        .replace(']', "\\]")
        .replace('`', "\\`")
        .replace('*', "\\*")
        .replace('_', "\\_")
}

pub fn preview(job: &Job, format: ExportFormat) -> Result<ExportPreview> {
    if !matches!(job.status, Status::Review | Status::Completed) || job.segments.is_empty() {
        return Err(Error::Invalid("Cần xử lý video trước khi xuất.".into()));
    }
    let warnings = count_warnings(job);
    let mut content = String::new();
    let suffix = match format {
        ExportFormat::Srt | ExportFormat::Vtt => {
            let vtt = matches!(format, ExportFormat::Vtt);
            let separator = if vtt { '.' } else { ',' };
            if vtt {
                content.push_str("WEBVTT\n\n");
            }
            for (index, segment) in job.segments.iter().enumerate() {
                if !vtt {
                    writeln!(content, "{}", index + 1).unwrap();
                }
                writeln!(
                    content,
                    "{} --> {}\n{}\n",
                    clock(segment.start_ms, separator),
                    clock(segment.end_ms, separator),
                    subtitle_text(
                        segment
                            .edited_translation
                            .as_deref()
                            .unwrap_or(&segment.translation)
                    )
                )
                .unwrap();
            }
            if vtt {
                "vi.vtt"
            } else {
                "vi.srt"
            }
        }
        ExportFormat::Markdown => {
            writeln!(
                content,
                "# {}\n\n> Kết quả mô phỏng · {warnings} cảnh báo còn mở\n",
                markdown(&job.settings.title)
            )
            .unwrap();
            for (index, segment) in job.segments.iter().enumerate() {
                writeln!(
                    content,
                    "## Phần {} · {}\n\n{}\n",
                    index + 1,
                    clock(segment.start_ms, '.'),
                    markdown(&segment.rewrite)
                )
                .unwrap();
                if let Some(addition) = &segment.addition {
                    writeln!(
                        content,
                        "**Giải thích bổ sung**\n\n{}\n",
                        markdown(addition)
                    )
                    .unwrap();
                }
            }
            "md"
        }
        ExportFormat::Json => {
            content = serde_json::to_string_pretty(&json!({
                "schemaVersion": 1, "simulated": true, "title": job.settings.title,
                "segments": job.segments, "findings": job.findings, "glossary": job.settings.glossary, "warnings": warnings
            }))?;
            "json"
        }
        ExportFormat::Narration => {
            writeln!(
                content,
                "{}\nKịch bản mô phỏng · {warnings} cảnh báo còn mở\n",
                job.settings.title
            )
            .unwrap();
            for segment in &job.segments {
                writeln!(
                    content,
                    "[{}] {}\n",
                    clock(segment.start_ms, '.'),
                    segment.rewrite
                )
                .unwrap();
                if let Some(addition) = &segment.addition {
                    writeln!(content, "Giải thích bổ sung: {addition}\n").unwrap();
                }
            }
            "narration.txt"
        }
    };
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
    Ok(ExportPreview {
        filename: format!("framewise-{stem}.{suffix}"),
        content,
        warnings,
    })
}
