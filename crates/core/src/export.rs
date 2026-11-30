use crate::model::{ExportFormat, ExportPreview, Job, Language, Status};
use crate::{Error, Result};
use serde_json::json;
use std::fmt::Write as _;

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

fn split_segment_cues_for_lang(
    start_ms: u64,
    end_ms: u64,
    text: &str,
    lang: Language,
) -> Vec<SubtitleCue> {
    let max_line = lang.max_line_chars();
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
    let mut cues = Vec::with_capacity(job.segments.len());
    let lang = job.settings.target_lang;
    for segment in &job.segments {
        let raw = segment
            .edited_translation
            .as_deref()
            .unwrap_or(&segment.translation);
        cues.extend(split_segment_cues_for_lang(
            segment.start_ms,
            segment.end_ms,
            raw,
            lang,
        ));
    }
    cues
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

pub fn preview(job: &Job, format: ExportFormat) -> Result<ExportPreview> {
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
            for (index, cue) in subtitle_cues(job).iter().enumerate() {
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
        filename: format!("framewise-{stem}.{suffix}"),
        content,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_cue_stays_single_line() {
        let cues = split_segment_cues_for_lang(100, 1400, "Bản dịch đã sửa", Language::Vi);
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].start_ms, 100);
        assert_eq!(cues[0].end_ms, 1400);
        assert_eq!(cues[0].text, "Bản dịch đã sửa");
    }

    #[test]
    fn medium_cue_wraps_into_two_balanced_lines() {
        let text = "Chào mừng bạn đến với khóa học máy học căn bản trong chuyên đề này.";
        let cues = split_segment_cues_for_lang(0, 4200, text, Language::Vi);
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
        let cues = split_segment_cues_for_lang(16_200, 22_900, text, Language::Vi);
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
        let cues = split_segment_cues_for_lang(0, 10_040, text, Language::Vi);
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].start_ms, 0);
        assert_eq!(cues[1].end_ms, 10_040);
        assert_eq!(cues[0].end_ms, cues[1].start_ms);
    }

    #[test]
    fn three_short_sentences_split_to_at_most_two_per_screen() {
        let text = "Chào bạn. Học máy là gì? Hãy cùng bắt đầu ngay.";
        let cues = split_segment_cues_for_lang(1000, 5500, text, Language::Vi);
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
        let cues = split_segment_cues_for_lang(0, 8000, text, Language::Cn);
        assert!(cues.len() >= 2);
        for cue in &cues {
            assert!(cue.text.lines().count() <= 2);
            for line in cue.text.lines() {
                assert!(line.chars().count() <= Language::Cn.max_line_chars() + 4);
            }
        }
        let mut job = crate::demo::project();
        job.settings.target_lang = Language::Jp;
        let out = preview(&job, ExportFormat::Srt).unwrap();
        assert!(out.filename.ends_with(".ja.srt"));
    }
}
