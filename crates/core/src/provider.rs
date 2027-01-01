use crate::model::{ColabReload, Finding, Language, Scenario, Segment, Settings, SubtitleCue};
use crate::Result;
use std::path::{Path, PathBuf};

pub const STEPS: usize = 6;

pub struct RunId<'a> {
    pub job_id: &'a str,
    pub attempt_id: &'a str,
    pub scenario: Scenario,
}

pub struct BatchRequest<'a> {
    pub run: RunId<'a>,
    pub audio_artifact: &'a Path,
    pub checkpoint: usize,
    pub duration_ms: u64,
    pub settings: &'a Settings,
    pub source: &'a [SubtitleCue],
    pub recovered: bool,
    pub has_more_queued: bool,
}

pub enum Batch {
    Checkpoint,
    Disconnected {
        stopped: bool,
    },
    Review {
        segments: Vec<Segment>,
        findings: Vec<Finding>,
        /// Local path of a dubbed full-length audio track produced alongside
        /// the segments, if the provider created one.
        dub_audio: Option<PathBuf>,
    },
}

pub trait InferenceProvider: Send + Sync {
    fn name(&self) -> &'static str;
    fn is_live(&self) -> bool {
        false
    }
    fn can_toggle_live(&self) -> bool {
        false
    }
    fn set_live(&self, _live: bool) -> bool {
        false
    }
    fn reload_colab(&self, _reload: ColabReload) {}
    fn start(&self, run: RunId<'_>) -> Result<()>;
    fn next_batch(&self, request: BatchRequest<'_>) -> Result<Batch>;
    fn stop(&self, run: RunId<'_>) -> Result<bool>;
    fn reconcile(&self, run: RunId<'_>) -> Result<bool>;
}

#[derive(Default)]
pub struct MockColab;

fn mock_labels(language: Language) -> (&'static str, &'static str, &'static str, &'static str) {
    match language {
        Language::En => (
            "Simulated",
            "Transcript sample",
            "Translation sample",
            "Narration sample",
        ),
        Language::Vi => (
            "Mô phỏng",
            "Bản chép lời mẫu",
            "Bản dịch mẫu",
            "Bản thuyết minh mẫu",
        ),
        Language::Cn => ("模拟", "转录示例", "译文示例", "解说示例"),
        Language::Fr => (
            "Simulation",
            "Exemple de transcription",
            "Exemple de traduction",
            "Exemple de narration",
        ),
        Language::Es => (
            "Simulación",
            "Ejemplo de transcripción",
            "Ejemplo de traducción",
            "Ejemplo de narración",
        ),
        Language::Jp => (
            "シミュレーション",
            "文字起こしサンプル",
            "翻訳サンプル",
            "ナレーションサンプル",
        ),
        Language::Kr => ("시뮬레이션", "전사 예시", "번역 예시", "내레이션 예시"),
        Language::Br => (
            "Simulação",
            "Exemplo de transcrição",
            "Exemplo de tradução",
            "Exemplo de narração",
        ),
        Language::Ru => (
            "Симуляция",
            "Пример расшифровки",
            "Пример перевода",
            "Пример озвучки",
        ),
    }
}

impl InferenceProvider for MockColab {
    fn name(&self) -> &'static str {
        "Colab mô phỏng"
    }

    fn start(&self, _: RunId<'_>) -> Result<()> {
        Ok(())
    }

    fn next_batch(&self, request: BatchRequest<'_>) -> Result<Batch> {
        if request.run.scenario == Scenario::Disconnect
            && request.checkpoint == 2
            && !request.recovered
        {
            return Ok(Batch::Disconnected { stopped: true });
        }
        if request.checkpoint + 1 < STEPS {
            return Ok(Batch::Checkpoint);
        }

        let owned;
        let cues = if request.source.is_empty() {
            let count = request.duration_ms.clamp(1, 5);
            let (simulation, transcript, _, _) = mock_labels(
                request
                    .settings
                    .source_lang
                    .as_language()
                    .unwrap_or(Language::En),
            );
            owned = (0..count)
                .map(|index| SubtitleCue {
                    start_ms: index * request.duration_ms / count,
                    end_ms: (index + 1) * request.duration_ms / count,
                    text: format!("[{simulation}] {transcript} #{}", index + 1),
                })
                .collect::<Vec<_>>();
            owned.as_slice()
        } else {
            request.source
        };

        let (simulation, _, translation, narration) = mock_labels(request.settings.target_lang);
        let segments: Vec<Segment> = cues
            .iter()
            .enumerate()
            .map(|(index, cue)| Segment {
                id: format!("seg-{}", index + 1),
                start_ms: cue.start_ms,
                end_ms: cue.end_ms,
                source: cue.text.clone(),
                translation: format!("[{simulation}] {translation} #{}", index + 1),
                rewrite: format!("[{simulation}] {narration} #{}", index + 1),
                addition: None,
                edited_translation: None,
                reviewed: false,
            })
            .collect();
        let findings = vec![Finding {
            id: "qa-simulation".into(),
            segment_id: segments[0].id.clone(),
            title: "Kết quả mô phỏng".into(),
            detail:
                "Kiểm tra bản dịch trước khi sử dụng. Nội dung này được tạo để thử luồng rà soát."
                    .into(),
            level: "warning".into(),
        }];
        Ok(Batch::Review {
            segments,
            findings,
            dub_audio: None,
        })
    }

    fn stop(&self, run: RunId<'_>) -> Result<bool> {
        Ok(run.scenario != Scenario::Cleanup)
    }
    fn reconcile(&self, _: RunId<'_>) -> Result<bool> {
        Ok(true)
    }
}
