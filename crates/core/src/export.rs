use crate::model::{ExportFormat, ExportPreview, Job, Language, Status};
use crate::{Error, Result};
use serde_json::json;
use std::fmt::Write as _;
use std::io::{self, BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

pub const MAX_LINE_CHARS: usize = 42;
pub const MAX_CUE_CHARS: usize = MAX_LINE_CHARS * 2;
pub const MAX_CUE_DURATION_MS: u64 = 6500;
pub const MAX_SENTENCES_PER_CUE: usize = 2;
const MIN_SPLIT_CHARS: usize = 48;
const MIN_SUB_CUE_MS: u64 = 1100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleCue {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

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

fn escape_subtitle(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn words_char_len(words: &[&str]) -> usize {
    if words.is_empty() {
        return 0;
    }
    words.iter().map(|word| word.chars().count()).sum::<usize>() + words.len() - 1
}

fn ends_sentence(word: &str) -> bool {
    let trimmed = word.trim_end_matches(['"', '\'', ')', ']', '”', '’', '」', '』', '》', '）']);
    trimmed.ends_with(['.', '?', '!', '…', '。', '？', '！'])
}

fn ends_clause(word: &str) -> bool {
    let trimmed = word.trim_end_matches(['"', '\'', ')', ']', '”', '’', '」', '』', '》', '）']);
    trimmed.ends_with([',', ';', ':', '—', '–', '，', '、', '；', '：'])
}

fn is_clause_starter(word: &str) -> bool {
    matches!(
        word.trim_start_matches(['"', '\'', '(', '[', '“', '‘'])
            .to_lowercase()
            .as_str(),
        "nhưng"
            | "vì"
            | "nên"
            | "mà"
            | "và"
            | "hoặc"
            | "khi"
            | "nếu"
            | "để"
            | "rằng"
            | "thì"
            | "tuy"
            | "bởi"
            | "còn"
            | "hay"
            | "như"
            | "rồi"
            | "and"
            | "but"
            | "or"
            | "because"
            | "when"
            | "if"
            | "which"
            | "that"
            | "mais"
            | "parce"
            | "quand"
            | "pero"
            | "porque"
            | "cuando"
            | "mas"
            | "quando"
            | "но"
            | "потому"
            | "когда"
            | "если"
            | "или"
    )
}

fn is_trailing_connector(word: &str) -> bool {
    matches!(
        word.to_lowercase().as_str(),
        "của"
            | "và"
            | "là"
            | "trong"
            | "với"
            | "cho"
            | "về"
            | "từ"
            | "các"
            | "những"
            | "một"
            | "để"
            | "khi"
            | "nếu"
            | "ở"
            | "tại"
            | "như"
            | "rất"
            | "đang"
            | "đã"
            | "sẽ"
            | "không"
            | "được"
            | "bị"
            | "bằng"
            | "theo"
            | "the"
            | "a"
            | "an"
            | "of"
            | "to"
            | "in"
            | "for"
            | "with"
            | "on"
            | "de"
            | "du"
            | "la"
            | "le"
            | "les"
            | "el"
            | "los"
            | "las"
            | "do"
            | "da"
            | "em"
            | "в"
            | "на"
            | "и"
            | "с"
            | "к"
            | "по"
    )
}

fn choose_split_index(
    words: &[&str],
    target_ratio: f64,
    prefer_line_fit: bool,
    max_line: usize,
) -> usize {
    let total = words_char_len(words).max(1);
    let ideal = total as f64 * target_ratio;
    let mut best_index = 1usize;
    let mut best_score = f64::INFINITY;

    let mut left_len = 0usize;
    for i in 1..words.len() {
        let prev = words[i - 1];
        let next = words[i];
        left_len += prev.chars().count() + usize::from(i > 1);
        let right_len = total.saturating_sub(left_len + 1);

        let mut score = (left_len as f64 - ideal).abs() / total as f64;
        if prefer_line_fit {
            if left_len > max_line {
                score += 0.6 + (left_len - max_line) as f64 / max_line.max(1) as f64;
            }
            if right_len > max_line {
                score += 0.6 + (right_len - max_line) as f64 / max_line.max(1) as f64;
            }
        } else {
            let min_side = (ideal * 0.42).max(8.0);
            let max_side = (ideal * 1.58).min((total as f64 - 8.0).max(min_side));
            if (left_len as f64) < min_side || (left_len as f64) > max_side {
                score += 0.55;
            }
        }

        if ends_sentence(prev) {
            score -= 0.36;
        } else if ends_clause(prev) {
            score -= 0.22;
        } else if is_clause_starter(next) {
            score -= 0.11;
        }

        if is_trailing_connector(prev) {
            score += 0.14;
        }

        if score < best_score {
            best_score = score;
            best_index = i;
        }
    }
    best_index
}

fn split_words_recursive<'a>(
    words: &[&'a str],
    parts: usize,
    max_line: usize,
    out: &mut Vec<Vec<&'a str>>,
) {
    if parts <= 1 || words.len() <= 1 {
        if !words.is_empty() {
            out.push(words.to_vec());
        }
        return;
    }
    let left_parts = parts / 2;
    let right_parts = parts - left_parts;
    let split_at = choose_split_index(words, left_parts as f64 / parts as f64, false, max_line);
    split_words_recursive(&words[..split_at], left_parts, max_line, out);
    split_words_recursive(&words[split_at..], right_parts, max_line, out);
}

fn wrap_cue_lines(words: &[&str], max_line: usize) -> String {
    if words_char_len(words) <= max_line || words.len() <= 1 {
        return words.join(" ");
    }
    let split_at = choose_split_index(words, 0.5, true, max_line);
    format!(
        "{}\n{}",
        words[..split_at].join(" "),
        words[split_at..].join(" ")
    )
}

fn choose_cjk_split(
    chars: &[char],
    target_ratio: f64,
    max_line: usize,
    prefer_line: bool,
) -> usize {
    let total = chars.len().max(1);
    let ideal = total as f64 * target_ratio;
    let mut best_i = 1usize;
    let mut best_score = f64::INFINITY;
    for i in 1..chars.len() {
        let prev = chars[i - 1];
        let next = chars[i];
        let left = i;
        let right = total - i;
        let mut score = (left as f64 - ideal).abs() / total as f64;
        if prefer_line {
            if left > max_line {
                score += 0.6 + (left - max_line) as f64 / max_line.max(1) as f64;
            }
            if right > max_line {
                score += 0.6 + (right - max_line) as f64 / max_line.max(1) as f64;
            }
        }
        if matches!(prev, '。' | '？' | '！' | '.' | '?' | '!') {
            score -= 0.42;
        } else if matches!(prev, '，' | '、' | '；' | '：' | ',' | ';' | ':' | ' ') {
            score -= 0.25;
        }
        if matches!(
            next,
            '。' | '？'
                | '！'
                | '，'
                | '、'
                | '；'
                | '：'
                | '」'
                | '』'
                | '）'
                | '.'
                | ','
                | '?'
                | '!'
        ) {
            score += 0.8;
        }
        if score < best_score {
            best_score = score;
            best_i = i;
        }
    }
    best_i
}

fn split_cjk_recursive(chars: &[char], parts: usize, max_line: usize, out: &mut Vec<String>) {
    if parts <= 1 || chars.len() <= 2 {
        let s: String = chars.iter().collect();
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            out.push(trimmed.to_string());
        }
        return;
    }
    let left_parts = parts / 2;
    let right_parts = parts - left_parts;
    let split_at = choose_cjk_split(chars, left_parts as f64 / parts as f64, max_line, false);
    split_cjk_recursive(&chars[..split_at], left_parts, max_line, out);
    split_cjk_recursive(&chars[split_at..], right_parts, max_line, out);
}

fn wrap_cjk_lines(text: &str, max_line: usize) -> String {
    let chars: Vec<char> = text.trim().chars().collect();
    if chars.len() <= max_line {
        return text.trim().to_string();
    }
    let split_at = choose_cjk_split(&chars, 0.5, max_line, true);
    let left: String = chars[..split_at].iter().collect();
    let right: String = chars[split_at..].iter().collect();
    format!("{}\n{}", left.trim(), right.trim())
}

fn distribute_cues(start_ms: u64, end_ms: u64, texts: Vec<String>) -> Vec<SubtitleCue> {
    if texts.is_empty() {
        return Vec::new();
    }
    if texts.len() == 1 {
        return vec![SubtitleCue {
            start_ms,
            end_ms,
            text: texts.into_iter().next().unwrap(),
        }];
    }
    let duration_ms = end_ms.saturating_sub(start_ms);
    let weights: Vec<usize> = texts
        .iter()
        .map(|text| text.chars().count().max(1))
        .collect();
    let total_weight: usize = weights.iter().sum::<usize>().max(1);
    let count = texts.len();

    let mut cues = Vec::with_capacity(count);
    let mut cursor = start_ms;
    let mut elapsed_weight = 0usize;

    for (index, (text, weight)) in texts.into_iter().zip(weights).enumerate() {
        elapsed_weight += weight;
        let cue_end = if index + 1 == count {
            end_ms
        } else {
            let remaining_cues = (count - index - 1) as u64;
            let ideal_end = start_ms
                + ((duration_ms as u128 * elapsed_weight as u128) / total_weight as u128) as u64;
            let min_end = (cursor + 1).min(end_ms);
            let max_end = end_ms.saturating_sub(remaining_cues).max(min_end);
            ideal_end.clamp(min_end, max_end)
        };
        cues.push(SubtitleCue {
            start_ms: cursor,
            end_ms: cue_end.max(cursor),
            text,
        });
        cursor = cue_end;
    }
    cues
}

fn split_cjk_segment_cues(
    start_ms: u64,
    end_ms: u64,
    text: &str,
    max_line: usize,
) -> Vec<SubtitleCue> {
    let normalized = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = normalized.chars().collect();
    if chars.is_empty() {
        return Vec::new();
    }
    let max_cue = max_line * 2;
    let duration_ms = end_ms.saturating_sub(start_ms);
    let sentence_count = chars
        .iter()
        .filter(|ch| matches!(ch, '。' | '？' | '！' | '.' | '?' | '!'))
        .count()
        .max(1);
    let by_chars = chars.len().div_ceil(max_cue).max(1);
    let by_sentences = sentence_count.div_ceil(MAX_SENTENCES_PER_CUE).max(1);
    let by_duration = if duration_ms > MAX_CUE_DURATION_MS && chars.len() >= max_line {
        (duration_ms as usize).div_ceil(MAX_CUE_DURATION_MS as usize)
    } else {
        1
    };
    let max_by_time = (duration_ms / MIN_SUB_CUE_MS).max(1) as usize;
    let target_parts = by_chars
        .max(by_sentences.min(max_by_time))
        .max(by_duration.min(max_by_time))
        .min((chars.len() / 2).max(1))
        .max(1);

    let mut raw_chunks = Vec::with_capacity(target_parts);
    split_cjk_recursive(&chars, target_parts, max_line, &mut raw_chunks);
    let mut wrapped = Vec::with_capacity(raw_chunks.len());
    for chunk in raw_chunks {
        let len = chunk.chars().count();
        if len > max_cue {
            let c: Vec<char> = chunk.chars().collect();
            let extra = len.div_ceil(max_cue).max(2);
            let mut sub = Vec::new();
            split_cjk_recursive(&c, extra, max_line, &mut sub);
            for part in sub {
                wrapped.push(wrap_cjk_lines(&part, max_line));
            }
        } else {
            wrapped.push(wrap_cjk_lines(&chunk, max_line));
        }
    }
    distribute_cues(start_ms, end_ms, wrapped)
}

fn split_segment_cues_with_max(
    start_ms: u64,
    end_ms: u64,
    text: &str,
    lang: Language,
    max_line: usize,
) -> Vec<SubtitleCue> {
    let max_line = max_line.clamp(8, 100);
    if lang.uses_no_space_wrapping() {
        return split_cjk_segment_cues(start_ms, end_ms, text, max_line);
    }
    let max_cue = max_line * 2;
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }
    let total_chars = words_char_len(&words);
    let duration_ms = end_ms.saturating_sub(start_ms);

    let sentence_count = words
        .iter()
        .filter(|word| ends_sentence(word))
        .count()
        .max(1);
    let by_chars = total_chars.div_ceil(max_cue).max(1);
    let by_sentences = sentence_count.div_ceil(MAX_SENTENCES_PER_CUE).max(1);
    let min_split = MIN_SPLIT_CHARS.min(max_line + 6);
    let by_duration = if duration_ms > MAX_CUE_DURATION_MS && total_chars >= min_split {
        (duration_ms as usize).div_ceil(MAX_CUE_DURATION_MS as usize)
    } else {
        1
    };
    let max_by_time = (duration_ms / MIN_SUB_CUE_MS).max(1) as usize;
    let target_parts = by_chars
        .max(by_sentences.min(max_by_time))
        .max(by_duration.min(max_by_time))
        .min(words.len())
        .max(1);

    let mut initial_chunks = Vec::with_capacity(target_parts);
    split_words_recursive(&words, target_parts, max_line, &mut initial_chunks);

    let mut chunks = Vec::with_capacity(initial_chunks.len());
    for chunk in initial_chunks {
        if words_char_len(&chunk) > max_cue && chunk.len() > 1 {
            let extra = words_char_len(&chunk).div_ceil(max_cue).max(2);
            split_words_recursive(&chunk, extra.min(chunk.len()), max_line, &mut chunks);
        } else {
            chunks.push(chunk);
        }
    }

    let wrapped = chunks
        .iter()
        .map(|chunk| wrap_cue_lines(chunk, max_line))
        .collect();
    distribute_cues(start_ms, end_ms, wrapped)
}

pub fn subtitle_cues(job: &Job) -> Vec<SubtitleCue> {
    subtitle_cues_with_max(job, job.settings.target_lang.max_line_chars())
}

pub fn subtitle_cues_with_max(job: &Job, max_line: usize) -> Vec<SubtitleCue> {
    let mut cues = Vec::with_capacity(job.segments.len());
    let lang = job.settings.target_lang;
    for segment in &job.segments {
        let raw = segment
            .edited_translation
            .as_deref()
            .unwrap_or(&segment.translation);
        cues.extend(split_segment_cues_with_max(
            segment.start_ms,
            segment.end_ms,
            raw,
            lang,
            max_line,
        ));
    }
    cues
}

pub fn active_subtitle_cue(job: &Job, position_ms: u64, max_line: usize) -> Option<SubtitleCue> {
    let lang = job.settings.target_lang;
    for segment in &job.segments {
        if !(segment.start_ms..segment.end_ms).contains(&position_ms) {
            continue;
        }
        let raw = segment
            .edited_translation
            .as_deref()
            .unwrap_or(&segment.translation);
        if let Some(cue) =
            split_segment_cues_with_max(segment.start_ms, segment.end_ms, raw, lang, max_line)
                .into_iter()
                .find(|cue| (cue.start_ms..cue.end_ms).contains(&position_ms))
        {
            return Some(cue);
        }
    }
    None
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

fn export_labels(language: Language) -> [&'static str; 7] {
    // Simulation result, localization result, simulated script, script,
    // open warnings, section, additional explanation.
    match language {
        Language::En => [
            "Simulated result",
            "Localization result",
            "Simulated script",
            "Narration script",
            "Open warnings",
            "Section",
            "Additional explanation",
        ],
        Language::Vi => [
            "Kết quả mô phỏng",
            "Kết quả bản địa hóa",
            "Kịch bản mô phỏng",
            "Kịch bản thuyết minh",
            "Cảnh báo còn mở",
            "Phần",
            "Giải thích bổ sung",
        ],
        Language::Cn => [
            "模拟结果",
            "本地化结果",
            "模拟讲稿",
            "解说稿",
            "未处理警告",
            "部分",
            "补充说明",
        ],
        Language::Fr => [
            "Résultat simulé",
            "Résultat de la localisation",
            "Script simulé",
            "Script de narration",
            "Avertissements en cours",
            "Partie",
            "Explication complémentaire",
        ],
        Language::Es => [
            "Resultado simulado",
            "Resultado de la localización",
            "Guion simulado",
            "Guion de narración",
            "Avisos pendientes",
            "Sección",
            "Explicación adicional",
        ],
        Language::Jp => [
            "シミュレーション結果",
            "ローカライズ結果",
            "シミュレーション台本",
            "ナレーション台本",
            "未対応の警告",
            "セクション",
            "補足説明",
        ],
        Language::Kr => [
            "시뮬레이션 결과",
            "현지화 결과",
            "시뮬레이션 대본",
            "내레이션 대본",
            "미처리 경고",
            "섹션",
            "추가 설명",
        ],
        Language::Br => [
            "Resultado simulado",
            "Resultado da localização",
            "Roteiro simulado",
            "Roteiro de narração",
            "Avisos pendentes",
            "Seção",
            "Explicação complementar",
        ],
        Language::Ru => [
            "Результат симуляции",
            "Результат локализации",
            "Сценарий симуляции",
            "Текст озвучки",
            "Открытые предупреждения",
            "Раздел",
            "Дополнительное пояснение",
        ],
    }
}

pub fn preview(job: &Job, format: ExportFormat, max_line: usize) -> Result<ExportPreview> {
    if !matches!(job.status, Status::Review | Status::Completed) || job.segments.is_empty() {
        return Err(Error::Invalid("Cần xử lý video trước khi xuất.".into()));
    }
    let warnings = count_warnings(job);
    let simulated = job
        .findings
        .iter()
        .any(|finding| finding.id == "qa-simulation");
    let mut content = String::new();
    let lang_suffix = job.settings.target_lang.file_suffix();
    let [sim_result, result, sim_script, script, warning_label, section, explanation] =
        export_labels(job.settings.target_lang);
    let suffix = match format {
        ExportFormat::Srt | ExportFormat::Vtt => {
            let vtt = matches!(format, ExportFormat::Vtt);
            let separator = if vtt { '.' } else { ',' };
            if vtt {
                content.push_str("WEBVTT\n\n");
            }
            for (index, cue) in subtitle_cues_with_max(job, max_line).iter().enumerate() {
                if !vtt {
                    writeln!(content, "{}", index + 1).unwrap();
                }
                writeln!(
                    content,
                    "{} --> {}\n{}\n",
                    clock(cue.start_ms, separator),
                    clock(cue.end_ms, separator),
                    escape_subtitle(&cue.text)
                )
                .unwrap();
            }
            if vtt {
                format!("{lang_suffix}.vtt")
            } else {
                format!("{lang_suffix}.srt")
            }
        }
        ExportFormat::Markdown => {
            let label = if simulated { sim_result } else { result };
            writeln!(
                content,
                "# {}\n\n> {label} ({} → {}) · {warning_label}: {warnings}\n",
                markdown(&job.settings.title),
                job.settings.source_lang.code(),
                job.settings.target_lang.code(),
            )
            .unwrap();
            for (index, segment) in job.segments.iter().enumerate() {
                writeln!(
                    content,
                    "## {section} {} · {}\n\n{}\n",
                    index + 1,
                    clock(segment.start_ms, '.'),
                    markdown(&segment.rewrite)
                )
                .unwrap();
                if let Some(addition) = &segment.addition {
                    writeln!(content, "**{explanation}**\n\n{}\n", markdown(addition)).unwrap();
                }
            }
            "md".into()
        }
        ExportFormat::Json => {
            content = serde_json::to_string_pretty(&json!({
                "schemaVersion": 1,
                "simulated": simulated,
                "title": job.settings.title,
                "sourceLang": job.settings.source_lang,
                "targetLang": job.settings.target_lang,
                "segments": job.segments,
                "findings": job.findings,
                "glossary": job.settings.glossary,
                "warnings": warnings
            }))?;
            "json".into()
        }
        ExportFormat::Narration => {
            let label = if simulated { sim_script } else { script };
            writeln!(
                content,
                "{}\n{label} ({} → {}) · {warning_label}: {warnings}\n",
                job.settings.title,
                job.settings.source_lang.code(),
                job.settings.target_lang.code(),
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
                    writeln!(content, "{explanation}: {addition}\n").unwrap();
                }
            }
            "narration.txt".into()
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
        filename: format!("speeto-{stem}.{suffix}"),
        content,
        warnings,
    })
}

/// Default fraction of the source height added as a black bar below the picture.
pub const PAD_FRACTION: f64 = 0.15;
/// Default subtitle font size (Iced px at 720p reference height) used when burning subtitles in.
pub const BURN_FONT_SIZE: u32 = 20;

const ASS_PLAY_RES_Y_BASE: f64 = 720.0;
/// PlusJakartaSans.ttf metric: (ascender 1038 - descender -222) / UPEM 1000 = 1.260.
/// libass scales Fontsize by (ascender - descender), whereas Iced scales by em-size.
const ASS_FONT_HEIGHT_RATIO: f64 = 1.26;
const SUBTITLE_FONT_NAME: &str = "Plus Jakarta Sans";
const SUBTITLE_FONT_BYTES: &[u8] = include_bytes!("../../../assets/PlusJakartaSans.ttf");

/// Escape a filesystem path for the ffmpeg `subtitles` filter argument.
pub fn escape_filter_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "\\\\")
        .replace('\'', "\\'")
        .replace(':', "\\:")
        .replace('[', "\\[")
        .replace(']', "\\]")
        .replace(',', "\\,")
        .replace(';', "\\;")
}

/// SubRip text for the current (possibly edited) translations.
pub fn srt_content(job: &Job, max_line: usize) -> String {
    let mut content = String::new();
    for (index, cue) in subtitle_cues_with_max(job, max_line).iter().enumerate() {
        writeln!(
            content,
            "{}\n{} --> {}\n{}\n",
            index + 1,
            clock(cue.start_ms, ','),
            clock(cue.end_ms, ','),
            escape_subtitle(&cue.text)
        )
        .unwrap();
    }
    content
}

fn parse_srt_timestamp_ms(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    let (hms, ms_raw) = trimmed
        .split_once(',')
        .or_else(|| trimmed.split_once('.'))?;
    let mut parts = hms.split(':');
    let hours = parts.next()?.parse::<u64>().ok()?;
    let minutes = parts.next()?.parse::<u64>().ok()?;
    let seconds = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    let ms_digits: String = ms_raw.chars().take(3).collect();
    let mut ms = ms_digits.parse::<u64>().ok()?;
    if ms_digits.len() == 1 {
        ms *= 100;
    } else if ms_digits.len() == 2 {
        ms *= 10;
    }
    Some(((hours * 60 + minutes) * 60 + seconds) * 1000 + ms)
}

fn ass_clock(ms: u64) -> String {
    let total_cs = (ms + 5) / 10;
    let hours = total_cs / 360_000;
    let minutes = (total_cs / 6_000) % 60;
    let seconds = (total_cs / 100) % 60;
    let centis = total_cs % 100;
    format!("{hours}:{minutes:02}:{seconds:02}.{centis:02}")
}

fn escape_ass_text(line: &str) -> String {
    line.replace('\\', "\\\\")
        .replace('{', "\\{")
        .replace('}', "\\}")
}

/// Convert SRT subtitles into ASS matching the desktop CC preview's 720p
/// reference coordinate system, embedded font metrics, black-bar centering,
/// and bottom-aligned overlay mode at 0% padding.
pub fn ass_content_from_srt(
    srt: &str,
    pad_fraction: f64,
    font_size: u32,
    video_size: (u32, u32),
) -> String {
    let (src_w, src_h) = if video_size.0 > 0 && video_size.1 > 0 {
        video_size
    } else {
        (1280, 720)
    };
    let play_res_x = (ASS_PLAY_RES_Y_BASE * f64::from(src_w) / f64::from(src_h))
        .round()
        .clamp(320.0, 2560.0) as u32;
    let pad_fraction = pad_fraction.max(0.0);
    let bar_res_y = (ASS_PLAY_RES_Y_BASE * pad_fraction).round() as u32;
    let play_res_y = (ASS_PLAY_RES_Y_BASE as u32) + bar_res_y;
    let ass_font_size = (f64::from(font_size.clamp(8, 72)) * ASS_FONT_HEIGHT_RATIO).round() as u32;
    let outline = if bar_res_y > 0 { "0" } else { "2" };
    let alignment = if bar_res_y > 0 { 5 } else { 2 };
    let center_x = play_res_x / 2;
    let center_y = (ASS_PLAY_RES_Y_BASE as u32) + bar_res_y / 2;

    let mut out = String::new();
    writeln!(out, "[Script Info]").unwrap();
    writeln!(out, "ScriptType: v4.00+").unwrap();
    writeln!(out, "PlayResX: {play_res_x}").unwrap();
    writeln!(out, "PlayResY: {play_res_y}").unwrap();
    writeln!(out, "ScaledBorderAndShadow: yes").unwrap();
    writeln!(out, "WrapStyle: 2").unwrap();
    writeln!(out).unwrap();
    writeln!(out, "[V4+ Styles]").unwrap();
    writeln!(
        out,
        "Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding"
    )
    .unwrap();
    writeln!(
        out,
        "Style: Default,{SUBTITLE_FONT_NAME},{ass_font_size},&H00F4F0F2,&H000000FF,&H00000000,&H80000000,0,0,0,0,100,100,0,0,1,{outline},0,{alignment},32,32,24,1"
    )
    .unwrap();
    writeln!(out).unwrap();
    writeln!(out, "[Events]").unwrap();
    writeln!(
        out,
        "Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text"
    )
    .unwrap();

    let normalized = srt.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    for block in normalized.split("\n\n") {
        let lines: Vec<&str> = block.lines().collect();
        let Some(timing_idx) = lines.iter().position(|line| line.contains("-->")) else {
            continue;
        };
        let Some((start_raw, end_raw)) = lines[timing_idx].split_once("-->") else {
            continue;
        };
        let end_token = end_raw.split_whitespace().next().unwrap_or(end_raw);
        let (Some(start_ms), Some(end_ms)) = (
            parse_srt_timestamp_ms(start_raw),
            parse_srt_timestamp_ms(end_token),
        ) else {
            continue;
        };
        let text_lines: Vec<String> = lines[timing_idx + 1..]
            .iter()
            .filter(|line| !line.trim().is_empty())
            .map(|line| escape_ass_text(line))
            .collect();
        if text_lines.is_empty() {
            continue;
        }
        let body = text_lines.join("\\N");
        let start = ass_clock(start_ms);
        let end = ass_clock(end_ms.max(start_ms));
        if bar_res_y > 0 {
            writeln!(
                out,
                "Dialogue: 0,{start},{end},Default,,0,0,0,,{{\\an5\\pos({center_x},{center_y})}}{body}"
            )
            .unwrap();
        } else {
            writeln!(out, "Dialogue: 0,{start},{end},Default,,0,0,0,,{body}").unwrap();
        }
    }
    out
}

/// ffmpeg video filter that pads (optional black bar) and renders an ASS file
/// using an explicit fonts directory so output matches desktop preview.
pub fn burn_ass_filter(ass: &Path, fonts_dir: Option<&Path>, pad_fraction: f64) -> String {
    let mut filter = String::from("scale=ceil(iw/2)*2:ceil(ih/2)*2");
    if pad_fraction > 0.0 {
        filter.push_str(&format!(
            ",pad=ceil(iw/2)*2:ceil(ih*{:.3}/2)*2:0:0:black",
            1.0 + pad_fraction
        ));
    }
    filter.push_str(&format!(",subtitles='{}'", escape_filter_path(ass)));
    if let Some(dir) = fonts_dir {
        filter.push_str(&format!(":fontsdir='{}'", escape_filter_path(dir)));
    }
    filter
}

fn probe_video_dimensions(root: Option<&Path>, source: &Path) -> (u32, u32) {
    let Some(ffprobe) = crate::media::executable_in("ffprobe", root) else {
        return (1280, 720);
    };
    let mut command = Command::new(ffprobe);
    command
        .args([
            "-hide_banner",
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height",
            "-of",
            "csv=s=x:p=0",
        ])
        .arg(source);
    let Ok(bytes) = crate::media::run(&mut command, Duration::from_secs(10)) else {
        return (1280, 720);
    };
    let text = String::from_utf8_lossy(&bytes);
    let first = text.lines().next().unwrap_or("").trim();
    let Some((w, h)) = first.split_once('x') else {
        return (1280, 720);
    };
    match (w.trim().parse::<u32>(), h.trim().parse::<u32>()) {
        (Ok(width), Ok(height)) if width > 0 && height > 0 => (width, height),
        _ => (1280, 720),
    }
}

/// ffmpeg video filter that burns subtitles in, optionally onto a black bar
/// below the picture so captions never cover the content.
/// `pad_fraction` is the extra height below the picture as a fraction of the
/// picture height (0.0 disables the bar).
pub fn burn_filter(srt: &Path, pad_fraction: f64, font_size: u32) -> String {
    // libx264 + yuv420p need even dimensions; pad first, then draw bottom-center
    // subtitles (Alignment=2) so they land inside the black bar.
    let mut filter = String::from("scale=ceil(iw/2)*2:ceil(ih/2)*2");
    if pad_fraction > 0.0 {
        filter.push_str(&format!(
            ",pad=ceil(iw/2)*2:ceil(ih*{:.3}/2)*2:0:0:black",
            1.0 + pad_fraction
        ));
    }
    filter.push_str(&format!(
        ",subtitles='{}':force_style='Alignment=2,MarginV=14,FontSize={},BorderStyle=1,Outline=1'",
        escape_filter_path(srt),
        font_size.clamp(8, 72),
    ));
    filter
}

/// Burn `srt` subtitles into `source` and write an MP4 (H.264 + AAC).
/// A nonzero `pad_fraction` adds a black bar of that relative height below
/// the picture and the subtitles are drawn inside it.
/// When `dub` is set, the dubbed track replaces the source audio.
pub fn render_burned_video(
    source: &Path,
    srt: &str,
    output: &Path,
    pad_fraction: f64,
    font_size: u32,
    dub: Option<&Path>,
) -> Result<()> {
    render_burned_video_in(None, source, srt, output, pad_fraction, font_size, dub)
}

fn parse_ffmpeg_progress_permille(line: &str, duration_ms: u64) -> Option<u32> {
    let trimmed = line.trim();
    if trimmed == "progress=end" {
        return Some(1000);
    }
    if duration_ms == 0 {
        return None;
    }
    let us = trimmed
        .strip_prefix("out_time_us=")?
        .trim()
        .parse::<u64>()
        .ok()?;
    let duration_us = u128::from(duration_ms).saturating_mul(1000);
    if duration_us == 0 {
        return None;
    }
    Some((u128::from(us).saturating_mul(1000) / duration_us).min(990) as u32)
}

fn run_ffmpeg_with_progress(
    command: &mut Command,
    timeout: Duration,
    duration_ms: u64,
    progress: Option<Arc<AtomicU32>>,
) -> Result<()> {
    let Some(progress) = progress else {
        return crate::media::run(command, timeout).map(|_| ());
    };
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
    let out = thread::spawn(move || -> io::Result<()> {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        loop {
            line.clear();
            if reader.read_line(&mut line)? == 0 {
                break;
            }
            if let Some(permille) = parse_ffmpeg_progress_permille(&line, duration_ms) {
                progress.fetch_max(permille, Ordering::Relaxed);
            }
        }
        Ok(())
    });
    let err = thread::spawn(move || -> io::Result<()> {
        let mut reader = stderr;
        let mut buffer = [0u8; 8192];
        while reader.read(&mut buffer)? != 0 {}
        Ok(())
    });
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
                    _ => Err(Error::Invalid("FFmpeg vượt thời gian xử lý.".into())),
                };
            }
        }
    };
    out.join()
        .map_err(|_| Error::Invalid("Không thể đọc tiến trình xuất video.".into()))??;
    err.join()
        .map_err(|_| Error::Invalid("Không thể đọc phản hồi FFmpeg.".into()))??;
    if !status?.success() {
        return Err(Error::Invalid(
            "Không thể xuất video ghép phụ đề. Hãy kiểm tra lại tệp nguồn.".into(),
        ));
    }
    Ok(())
}

/// Same as [`render_burned_video`], checking `<root>/bin/ffmpeg` before system paths.
pub fn render_burned_video_in(
    root: Option<&Path>,
    source: &Path,
    srt: &str,
    output: &Path,
    pad_fraction: f64,
    font_size: u32,
    dub: Option<&Path>,
) -> Result<()> {
    render_burned_video_with_progress(
        root,
        source,
        srt,
        output,
        pad_fraction,
        font_size,
        dub,
        0,
        None,
    )
}

/// Same as [`render_burned_video_in`], optionally streaming FFmpeg progress (0..=1000)
/// into `progress` using `-progress pipe:1 -nostats`.
#[allow(clippy::too_many_arguments)]
pub fn render_burned_video_with_progress(
    root: Option<&Path>,
    source: &Path,
    srt: &str,
    output: &Path,
    pad_fraction: f64,
    font_size: u32,
    dub: Option<&Path>,
    duration_ms: u64,
    progress: Option<Arc<AtomicU32>>,
) -> Result<()> {
    let ffmpeg = crate::media::executable_in("ffmpeg", root).ok_or(Error::Unavailable(
        "Cần cài FFmpeg để xuất video ghép phụ đề.",
    ))?;
    let temp = tempfile::tempdir()?;
    let fonts_dir = temp.path().join("fonts");
    std::fs::create_dir_all(&fonts_dir)?;
    std::fs::write(fonts_dir.join("PlusJakartaSans.ttf"), SUBTITLE_FONT_BYTES)?;
    let video_size = probe_video_dimensions(root, source);
    let ass = ass_content_from_srt(srt, pad_fraction, font_size, video_size);
    let ass_path = temp.path().join("subtitles.ass");
    std::fs::write(&ass_path, ass.as_bytes())?;
    let filter = burn_ass_filter(&ass_path, Some(&fonts_dir), pad_fraction);
    let mut command = Command::new(ffmpeg);
    command.args(["-hide_banner", "-v", "error", "-nostdin", "-y", "-i"]);
    command.arg(source);
    if let Some(dub) = dub {
        command.arg("-i").arg(dub);
    }
    command.args(["-map", "0:v:0"]);
    if dub.is_some() {
        command.args(["-map", "1:a:0"]);
    } else {
        command.args(["-map", "0:a?"]);
    }
    command.args([
        "-vf",
        &filter,
        "-c:v",
        "libx264",
        "-preset",
        "veryfast",
        "-crf",
        "20",
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "aac",
        "-b:a",
        "128k",
        "-movflags",
        "+faststart",
    ]);
    if progress.is_some() {
        command.args(["-progress", "pipe:1", "-nostats"]);
    }
    command.arg(output);
    run_ffmpeg_with_progress(
        &mut command,
        Duration::from_secs(900),
        duration_ms,
        progress,
    )
    .map_err(|error| match error {
        Error::Invalid(_) => {
            Error::Invalid("Không thể xuất video ghép phụ đề. Hãy kiểm tra lại tệp nguồn.".into())
        }
        other => other,
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_cue_stays_single_line() {
        let cues = split_segment_cues_with_max(
            100,
            1400,
            "Bản dịch đã sửa",
            Language::Vi,
            Language::Vi.max_line_chars(),
        );
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].start_ms, 100);
        assert_eq!(cues[0].end_ms, 1400);
        assert_eq!(cues[0].text, "Bản dịch đã sửa");
    }

    #[test]
    fn medium_cue_wraps_into_two_balanced_lines() {
        let text = "Chào mừng bạn đến với khóa học máy học căn bản trong chuyên đề này.";
        let cues =
            split_segment_cues_with_max(0, 4200, text, Language::Vi, Language::Vi.max_line_chars());
        assert_eq!(cues.len(), 1);
        let lines: Vec<&str> = cues[0].text.lines().collect();
        assert_eq!(lines.len(), 2);
        for line in lines {
            assert!(
                line.chars().count() <= MAX_LINE_CHARS,
                "line too long: {line}"
            );
        }
    }

    #[test]
    fn long_vietnamese_cue_splits_cleanly_with_contiguous_timestamps() {
        let text = "Bạn có thể thực hiện một tìm kiếm trên Google, Bing, hoặc Baidu để biết cách làm điều đó. Và điều này hoạt động rất tốt vì phần mềm học máy của chúng đã tính toán được cách xếp hạng các trang web.";
        let cues = split_segment_cues_with_max(
            16_200,
            22_900,
            text,
            Language::Vi,
            Language::Vi.max_line_chars(),
        );
        assert!(
            cues.len() >= 3,
            "expected >= 3 sub-cues, got {}",
            cues.len()
        );
        assert_eq!(cues.first().unwrap().start_ms, 16_200);
        assert_eq!(cues.last().unwrap().end_ms, 22_900);
        for pair in cues.windows(2) {
            assert_eq!(pair[0].end_ms, pair[1].start_ms);
        }
        for cue in &cues {
            assert!(cue.end_ms > cue.start_ms);
            let lines: Vec<&str> = cue.text.lines().collect();
            assert!(lines.len() <= 2, "more than 2 lines: {}", cue.text);
            for line in lines {
                assert!(
                    line.chars().count() <= MAX_LINE_CHARS + 6,
                    "line excessively long ({}): {line}",
                    line.chars().count()
                );
            }
        }
        let rejoined = cues
            .iter()
            .map(|cue| cue.text.replace('\n', " "))
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(rejoined, text);
    }

    #[test]
    fn long_duration_cue_splits_for_comfortable_reading() {
        let text =
            "Xin chào với học máy. Học máy là gì? Có thể bạn đã sử dụng nó nhiều lần trong ngày.";
        let cues = split_segment_cues_with_max(
            0,
            10_040,
            text,
            Language::Vi,
            Language::Vi.max_line_chars(),
        );
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].start_ms, 0);
        assert_eq!(cues[1].end_ms, 10_040);
        assert_eq!(cues[0].end_ms, cues[1].start_ms);
    }

    #[test]
    fn three_short_sentences_split_to_at_most_two_per_screen() {
        let text = "Chào bạn. Học máy là gì? Hãy cùng bắt đầu ngay.";
        let cues = split_segment_cues_with_max(
            1000,
            5500,
            text,
            Language::Vi,
            Language::Vi.max_line_chars(),
        );
        assert_eq!(cues.len(), 2);
        for cue in &cues {
            let sents = cue
                .text
                .split_whitespace()
                .filter(|w| ends_sentence(w))
                .count();
            assert!(
                sents <= MAX_SENTENCES_PER_CUE,
                "too many sentences: {}",
                cue.text
            );
        }
    }

    #[test]
    fn cjk_subtitle_splits_without_spaces_and_uses_language_suffix() {
        let text = "欢迎来到机器学习课程。什么是机器学习？你每天可能已经使用了几十次，只是没有意识到而已。";
        let cues =
            split_segment_cues_with_max(0, 8000, text, Language::Cn, Language::Cn.max_line_chars());
        assert!(cues.len() >= 2);
        for cue in &cues {
            assert!(cue.text.lines().count() <= 2);
            for line in cue.text.lines() {
                assert!(line.chars().count() <= Language::Cn.max_line_chars() + 4);
            }
        }
        let mut job = crate::demo::project();
        job.settings.target_lang = Language::Jp;
        let out = preview(&job, ExportFormat::Srt, Language::Jp.max_line_chars()).unwrap();
        assert!(out.filename.ends_with(".ja.srt"));
    }

    #[test]
    fn max_line_override_changes_wrapping() {
        let text = "Chào mừng bạn đến với khóa học máy học căn bản trong chuyên đề này và nhiều điều thú vị khác nữa.";
        let narrow = split_segment_cues_with_max(0, 6000, text, Language::Vi, 16);
        let wide = split_segment_cues_with_max(0, 6000, text, Language::Vi, 60);
        assert!(narrow.len() > wide.len());
        assert_eq!(wide.len(), 1);
        let longest = |cues: &[SubtitleCue]| {
            cues.iter()
                .flat_map(|cue| cue.text.lines())
                .map(|line| line.chars().count())
                .max()
                .unwrap_or(0)
        };
        assert!(longest(&narrow) < longest(&wide));
    }

    #[test]
    fn filter_path_escapes_special_characters() {
        let escaped = escape_filter_path(Path::new("/tmp/bài giảng [1], 'demo': final.srt"));
        // Spaces survive: the path is single-quoted inside the filter.
        assert!(escaped.contains("/tmp/bài giảng"));
        assert!(escaped.contains("\\:"));
        assert!(escaped.contains("\\["));
        assert!(escaped.contains("\\]"));
        assert!(escaped.contains("\\,"));
        assert!(escaped.contains("\\'"));
        assert!(!escaped.contains(".srt\\"), "extension must stay intact");
    }

    #[test]
    fn burn_filter_draws_subs_at_bottom_with_optional_black_bar() {
        let srt = Path::new("/tmp/demo.srt");
        let plain = burn_filter(srt, 0.0, BURN_FONT_SIZE);
        assert!(plain.starts_with("scale=ceil(iw/2)*2:ceil(ih/2)*2"));
        assert!(!plain.contains(",pad="));
        assert!(plain.contains("subtitles='/tmp/demo.srt'"));
        assert!(plain.contains("Alignment=2"));
        assert!(plain.contains("FontSize=20"));

        let padded = burn_filter(srt, 0.2, 26);
        assert!(padded.contains(",pad=ceil(iw/2)*2:ceil(ih*1.200/2)*2:0:0:black"));
        assert!(padded.contains("FontSize=26"));
        assert!(padded.contains("Alignment=2"));
        // Subtitles render after padding so they land inside the black bar.
        assert!(padded.find("pad=").unwrap() < padded.find("subtitles=").unwrap());
    }

    #[test]
    fn ass_content_centers_in_black_bar_and_scales_to_720p_reference() {
        let srt = "1\n00:00:01,250 --> 00:00:04,500\nDòng thứ nhất\nDòng {hai}\n\n";
        let ass = ass_content_from_srt(srt, 0.15, 20, (1920, 1080));
        assert!(ass.contains("PlayResX: 1280\n"));
        assert!(ass.contains("PlayResY: 828\n"));
        assert!(ass.contains("WrapStyle: 2\n"));
        assert!(ass.contains("Style: Default,Plus Jakarta Sans,25,"));
        assert!(ass.contains(",0,0,5,32,32,24,1\n"));
        assert!(ass.contains(
            "Dialogue: 0,0:00:01.25,0:00:04.50,Default,,0,0,0,,{\\an5\\pos(640,774)}Dòng thứ nhất\\NDòng \\{hai\\}"
        ));

        let four_by_three = ass_content_from_srt(srt, 0.15, 20, (640, 480));
        assert!(four_by_three.contains("PlayResX: 960\n"));
        assert!(four_by_three.contains("{\\an5\\pos(480,774)}"));
    }

    #[test]
    fn ass_content_overlay_mode_uses_bottom_alignment_at_zero_pad() {
        let srt = "1\n00:00:00,000 --> 00:00:02,000\nXin chào\n\n";
        let ass = ass_content_from_srt(srt, 0.0, 24, (1280, 720));
        assert!(ass.contains("PlayResX: 1280\n"));
        assert!(ass.contains("PlayResY: 720\n"));
        assert!(ass.contains("Style: Default,Plus Jakarta Sans,30,"));
        assert!(ass.contains(",2,0,2,32,32,24,1\n"));
        assert!(!ass.contains("\\pos("));
        assert!(ass.contains("Dialogue: 0,0:00:00.00,0:00:02.00,Default,,0,0,0,,Xin chào\n"));
    }

    #[test]
    fn burn_ass_filter_includes_pad_and_fontsdir() {
        let ass = Path::new("/tmp/speeto/subtitles.ass");
        let fonts = Path::new("/tmp/speeto/fonts");
        let filter = burn_ass_filter(ass, Some(fonts), 0.15);
        assert!(filter.starts_with("scale=ceil(iw/2)*2:ceil(ih/2)*2"));
        assert!(filter.contains(",pad=ceil(iw/2)*2:ceil(ih*1.150/2)*2:0:0:black"));
        assert!(
            filter.contains(",subtitles='/tmp/speeto/subtitles.ass':fontsdir='/tmp/speeto/fonts'")
        );
        assert!(filter.find("pad=").unwrap() < filter.find("subtitles=").unwrap());
    }

    #[test]
    fn active_subtitle_cue_matches_full_list_lookup() {
        let mut job = crate::demo::project();
        job.segments = vec![
            crate::model::Segment {
                id: "seg-1".into(),
                start_ms: 1000,
                end_ms: 9000,
                source: "Source one".into(),
                translation: "Chào mừng bạn đến với khóa học máy học căn bản trong chuyên đề này và nhiều điều thú vị khác nữa.".into(),
                rewrite: String::new(),
                addition: None,
                edited_translation: None,
                reviewed: false,
            },
            crate::model::Segment {
                id: "seg-2".into(),
                start_ms: 12_000,
                end_ms: 15_000,
                source: "Source two".into(),
                translation: "Old translation".into(),
                rewrite: String::new(),
                addition: None,
                edited_translation: Some("Bản dịch đã chỉnh sửa ngắn gọn.".into()),
                reviewed: true,
            },
        ];
        let max_line = 20;
        let all = subtitle_cues_with_max(&job, max_line);
        assert!(all.len() >= 3);
        let mut probes = vec![
            0, 999, 1000, 1500, 8999, 9000, 10_500, 11_999, 12_000, 14_999, 15_000,
        ];
        for cue in &all {
            probes.push(cue.start_ms);
            probes.push((cue.start_ms + cue.end_ms) / 2);
            if cue.end_ms > 0 {
                probes.push(cue.end_ms - 1);
            }
            probes.push(cue.end_ms);
        }
        for pos in probes {
            let expected = all
                .iter()
                .find(|cue| (cue.start_ms..cue.end_ms).contains(&pos))
                .cloned();
            let actual = active_subtitle_cue(&job, pos, max_line);
            assert_eq!(actual, expected, "mismatch at position {pos}ms");
        }
    }

    #[test]
    fn parse_ffmpeg_progress_permille_tracks_out_time_and_end() {
        assert_eq!(parse_ffmpeg_progress_permille("frame=42", 10_000), None);
        assert_eq!(
            parse_ffmpeg_progress_permille("out_time_us=N/A", 10_000),
            None
        );
        assert_eq!(
            parse_ffmpeg_progress_permille("out_time_us=0", 10_000),
            Some(0)
        );
        assert_eq!(
            parse_ffmpeg_progress_permille("out_time_us=5000000", 10_000),
            Some(500)
        );
        assert_eq!(
            parse_ffmpeg_progress_permille("out_time_us=12000000", 10_000),
            Some(990)
        );
        assert_eq!(
            parse_ffmpeg_progress_permille("out_time_us=5000000", 0),
            None
        );
        assert_eq!(
            parse_ffmpeg_progress_permille("progress=end\n", 10_000),
            Some(1000)
        );
        assert_eq!(
            parse_ffmpeg_progress_permille("progress=end", 0),
            Some(1000)
        );
    }

    #[test]
    fn srt_content_numbers_cues_with_comma_clocks() {
        let job = crate::demo::project();
        let content = srt_content(&job, job.settings.target_lang.max_line_chars());
        assert!(content.starts_with("1\n00:"));
        assert!(content.contains(" --> "));
        assert!(content.contains(','));
        assert!(!content.contains("WEBVTT"));
    }

    #[test]
    #[ignore = "requires FFmpeg with libass installed"]
    fn real_ffmpeg_burns_subs_with_and_without_black_bar() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("src.mp4");
        let make = |output: &str| {
            let status = std::process::Command::new("ffmpeg")
                .args([
                    "-hide_banner",
                    "-v",
                    "error",
                    "-nostdin",
                    "-y",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc=size=320x240:rate=30:duration=2",
                    "-f",
                    "lavfi",
                    "-i",
                    "anullsrc=r=16000:cl=mono:d=2",
                    "-c:v",
                    "libx264",
                    "-pix_fmt",
                    "yuv420p",
                    "-c:a",
                    "aac",
                    "-shortest",
                ])
                .arg(dir.path().join(output))
                .status()
                .unwrap();
            assert!(status.success());
        };
        make("src.mp4");
        let srt = "1\n00:00:00,000 --> 00:00:01,000\nXin chào\n\n2\n00:00:01,000 --> 00:00:02,000\nTạm biệt\n\n";
        let plain = dir.path().join("plain.mp4");
        render_burned_video(&source, srt, &plain, 0.0, BURN_FONT_SIZE, None).unwrap();
        let padded = dir.path().join("padded.mp4");
        render_burned_video(&source, srt, &padded, PAD_FRACTION, 24, None).unwrap();
        assert!(plain.is_file() && padded.is_file());
        assert!(plain.metadata().unwrap().len() > 1000);
        assert!(padded.metadata().unwrap().len() > 1000);
        let height = |file: &std::path::Path| {
            let out = std::process::Command::new("ffprobe")
                .args([
                    "-hide_banner",
                    "-v",
                    "error",
                    "-select_streams",
                    "v:0",
                    "-show_entries",
                    "stream=height",
                    "-of",
                    "csv=p=0",
                ])
                .arg(file)
                .output()
                .unwrap();
            assert!(out.status.success());
            String::from_utf8(out.stdout)
                .unwrap()
                .trim()
                .parse::<u32>()
                .unwrap()
        };
        assert_eq!(height(&plain), 240);
        assert_eq!(height(&padded), 276);
    }
}
