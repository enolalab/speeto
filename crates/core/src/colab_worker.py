import gc
import json
import os
import re
import shutil
import subprocess
from pathlib import Path

WORK_DIR = Path(os.environ["FW_DIR"])
STAGE = os.environ["FW_STAGE"]

CONFIG_PATH = WORK_DIR / "config.json"
AUDIO_PATH = WORK_DIR / "audio.flac"
HF_TOKEN_PATH = WORK_DIR / ".hf_token"
RCLONE_CONF_PATH = WORK_DIR / ".rclone.conf"

DEFAULT_LLM_MODEL = "google/gemma-4-12B-it"
ECONOMY_LLM_MODEL = "google/gemma-4-E4B-it"
DEFAULT_DRIVE_DIR = "/content/drive/MyDrive/Speeto"

LANG_INFO = {
    "en": ("en", "english", "English", "Latin script only; do NOT output Chinese characters"),
    "vi": ("vi", "vietnamese", "Vietnamese", "Vietnamese Latin script with proper diacritics; NEVER output Chinese characters"),
    "cn": ("zh", "chinese", "Simplified Chinese", "Simplified Chinese (简体中文)"),
    "zh": ("zh", "chinese", "Simplified Chinese", "Simplified Chinese (简体中文)"),
    "fr": ("fr", "french", "French", "natural French; NEVER output Chinese characters"),
    "es": ("es", "spanish", "Spanish", "natural Spanish; NEVER output Chinese characters"),
    "jp": ("ja", "japanese", "Japanese", "natural Japanese (日本語)"),
    "ja": ("ja", "japanese", "Japanese", "natural Japanese (日本語)"),
    "kr": ("ko", "korean", "Korean", "natural Korean using Hangul (한국어); NEVER output Chinese characters"),
    "ko": ("ko", "korean", "Korean", "natural Korean using Hangul (한국어); NEVER output Chinese characters"),
    "br": ("pt", "portuguese", "Brazilian Portuguese", "natural Brazilian Portuguese (Português do Brasil); NEVER output Chinese characters"),
    "pt": ("pt", "portuguese", "Brazilian Portuguese", "natural Brazilian Portuguese (Português do Brasil); NEVER output Chinese characters"),
    "ru": ("ru", "russian", "Russian", "natural Russian in Cyrillic script; NEVER output Chinese characters"),
}


def resolve_lang(code, default="vi"):
    key = str(code or default).strip().lower()
    if key in LANG_INFO:
        iso, whisper_name, eng_name, script_rule = LANG_INFO[key]
        return key, iso, whisper_name, eng_name, script_rule
    iso, whisper_name, eng_name, script_rule = LANG_INFO[default]
    return default, iso, whisper_name, eng_name, script_rule


def is_cjk_lang(code: str) -> bool:
    return str(code or "").strip().lower() in ("cn", "zh", "jp", "ja")


def is_gemma4_model(model_id: str) -> bool:
    low = str(model_id or "").lower()
    return "gemma-4" in low or "gemma4" in low


def detect_text_language(cues):
    try:
        from langdetect import DetectorFactory, LangDetectException, detect
    except ImportError:
        return None

    DetectorFactory.seed = 0
    try:
        code = detect(" ".join(cue["text"] for cue in cues[:100]))
        return "zh" if code in ("zh-cn", "zh-tw") else code
    except LangDetectException:
        return None


def source_language(config, detected=None):
    selected = config.get("sourceLang", "auto")
    code = detected if selected == "auto" else selected
    return resolve_lang(code) if code in LANG_INFO else (code or "auto", None, None, "the source language", None)


ASR_PATH = WORK_DIR / "step1_asr.json"
TRANSLATE_PATH = WORK_DIR / "step2_translate.json"
QA_PATH = WORK_DIR / "step3_qa.json"
REWRITE_PATH = WORK_DIR / "step4_rewrite.json"
RESULT_PATH = WORK_DIR / "result.json"
DUB_PATH = WORK_DIR / "dubbed.wav"

DUB_SAMPLE_RATE = 24000
DUB_MAX_SPEEDUP = 1.5

# Cache LLM across stages inside the persistent Colab Jupyter kernel.
_FW_LLM_CACHE = globals().setdefault("_FW_LLM_CACHE", {})


def get_drive_dir(config):
    raw = str(config.get("driveDir") or DEFAULT_DRIVE_DIR).strip()
    if not raw:
        return None
    drive_path = Path(raw)
    # Only activate Drive caching when Google Drive is actually mounted.
    if drive_path.exists():
        return drive_path
    if drive_path.parent.exists() and str(drive_path).startswith("/content/drive/"):
        try:
            drive_path.mkdir(parents=True, exist_ok=True)
            return drive_path
        except Exception:
            return None
    return None


def bootstrap_env(config):
    if HF_TOKEN_PATH.is_file():
        token = HF_TOKEN_PATH.read_text(encoding="utf-8").strip()
        if token:
            os.environ["HF_TOKEN"] = token
            os.environ["HUGGING_FACE_HUB_TOKEN"] = token
    os.environ.setdefault("HF_XET_HIGH_PERFORMANCE", "1")
    drive_dir = get_drive_dir(config)
    if drive_dir is not None:
        hf_cache = drive_dir / "hf_cache"
        try:
            hf_cache.mkdir(parents=True, exist_ok=True)
            os.environ.setdefault("HF_HOME", str(hf_cache))
        except Exception:
            pass


def get_rclone_spec(config):
    """Return (rclone_bin, conf_path, remote_base) when rclone Drive cache is enabled and configured."""
    if not config.get("driveEnabled"):
        return None
    if not RCLONE_CONF_PATH.is_file():
        return None
    rclone_bin = shutil.which("rclone") or (
        "/usr/local/bin/rclone" if Path("/usr/local/bin/rclone").is_file() else None
    )
    if not rclone_bin:
        return None
    remote = str(config.get("rcloneRemote") or "speeto-drive").strip() or "speeto-drive"
    folder = str(config.get("driveFolder") or "Speeto").strip().strip("/") or "Speeto"
    return rclone_bin, RCLONE_CONF_PATH, f"{remote}:{folder}"


def resolve_model_source(repo_id: str, config, aliases=()):
    """If a model snapshot exists on Google Drive (mounted or via rclone), stage it to local SSD (/tmp/fw_models)."""
    slug = repo_id.split("/")[-1]
    candidates = [slug, repo_id.replace("/", "--"), *aliases]

    # 1. Reuse any snapshot already staged on local SSD in this Colab session.
    for name in candidates:
        local_dir = Path("/tmp/fw_models") / name
        if (local_dir / ".fw_staged").is_file():
            print(f"[fw:cache] Using SSD-staged model at {local_dir}")
            return str(local_dir)

    # 2. Check mounted Google Drive (/content/drive/MyDrive/Speeto/models).
    drive_dir = get_drive_dir(config)
    if drive_dir is not None:
        models_root = drive_dir / "models"
        if models_root.is_dir():
            for name in candidates:
                src_dir = models_root / name
                if src_dir.is_dir() and any(src_dir.iterdir()):
                    local_dir = Path("/tmp/fw_models") / name
                    marker = local_dir / ".fw_staged"
                    try:
                        local_dir.parent.mkdir(parents=True, exist_ok=True)
                        if local_dir.exists():
                            shutil.rmtree(local_dir, ignore_errors=True)
                        print(f"[fw:cache] Staging {src_dir} -> {local_dir} (local SSD)...")
                        shutil.copytree(src_dir, local_dir)
                        marker.write_text("ok", encoding="utf-8")
                        return str(local_dir)
                    except Exception as exc:
                        print(f"[fw:cache] SSD staging failed ({exc!r}); reading directly from {src_dir}...")
                        return str(src_dir)

    # 3. Check Google Drive via rclone (automatic CLI workflow without interactive drivemount).
    spec = get_rclone_spec(config)
    if spec is not None:
        rclone_bin, conf_path, remote_base = spec
        try:
            ls_res = subprocess.run(
                [rclone_bin, "--config", str(conf_path), "lsf", "--dirs-only", f"{remote_base}/models"],
                capture_output=True,
                text=True,
                timeout=30,
            )
            if ls_res.returncode == 0:
                available = {line.strip().rstrip("/") for line in ls_res.stdout.splitlines() if line.strip()}
                chosen = next((name for name in candidates if name in available), None)
                if chosen:
                    local_dir = Path("/tmp/fw_models") / chosen
                    marker = local_dir / ".fw_staged"
                    local_dir.parent.mkdir(parents=True, exist_ok=True)
                    if local_dir.exists():
                        shutil.rmtree(local_dir, ignore_errors=True)
                    print(f"[fw:cache] Pulling {remote_base}/models/{chosen} -> {local_dir} via rclone...")
                    cp_res = subprocess.run(
                        [
                            rclone_bin,
                            "--config",
                            str(conf_path),
                            "copy",
                            "--transfers",
                            "8",
                            "--multi-thread-streams",
                            "4",
                            f"{remote_base}/models/{chosen}",
                            str(local_dir),
                        ],
                        capture_output=True,
                        text=True,
                        timeout=600,
                    )
                    if cp_res.returncode == 0 and any(local_dir.iterdir()):
                        marker.write_text("ok", encoding="utf-8")
                        return str(local_dir)
                    print(f"[fw:cache] rclone model pull failed ({cp_res.stderr.strip()[:200]}); falling back to Hugging Face...")
        except Exception as exc:
            print(f"[fw:cache] rclone model staging skipped ({exc!r}); falling back to Hugging Face...")

    return repo_id


def sync_checkpoint_to_drive(config, local_path: Path):
    if not local_path.is_file():
        return
    job_id = re.sub(r"[^A-Za-z0-9_-]", "", str(config.get("jobId") or "job"))[:48] or "job"
    drive_dir = get_drive_dir(config)
    if drive_dir is not None:
        try:
            dst_dir = drive_dir / "jobs" / job_id
            dst_dir.mkdir(parents=True, exist_ok=True)
            shutil.copy2(local_path, dst_dir / local_path.name)
            return
        except Exception as exc:
            print(f"[fw:cache] Drive checkpoint sync skipped ({exc!r}).")
            return
    spec = get_rclone_spec(config)
    if spec is not None:
        rclone_bin, conf_path, remote_base = spec
        try:
            subprocess.run(
                [
                    rclone_bin,
                    "--config",
                    str(conf_path),
                    "copyto",
                    str(local_path),
                    f"{remote_base}/jobs/{job_id}/{local_path.name}",
                ],
                capture_output=True,
                text=True,
                timeout=60,
            )
        except Exception as exc:
            print(f"[fw:cache] rclone checkpoint sync skipped ({exc!r}).")


def load_json(path: Path):
    return json.loads(path.read_text(encoding="utf-8"))


def save_json(path: Path, data):
    path.write_text(json.dumps(data, ensure_ascii=False, indent=2), encoding="utf-8")


def clear_cuda():
    gc.collect()
    try:
        import torch

        if torch.cuda.is_available():
            torch.cuda.empty_cache()
    except Exception:
        pass


def unload_llm():
    _FW_LLM_CACHE.clear()
    clear_cuda()


def normalize_cues(raw_cues, duration_ms: int):
    cues = []
    for item in raw_cues:
        text = " ".join(str(item.get("text", "")).split()).strip()
        if not text:
            continue
        start_ms = max(0, int(round(item["startMs"])))
        end_ms = max(start_ms + 200, int(round(item["endMs"])))
        if duration_ms > 0:
            end_ms = min(end_ms, duration_ms)
            if start_ms >= end_ms:
                continue
        cues.append({"startMs": start_ms, "endMs": end_ms, "text": text})
    return cues


CJK_TEXT = r"\u3000-\u30ff\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff\uff01-\uff65"
CJK_TOKEN_GAP = re.compile(rf"(?<=[{CJK_TEXT}]) (?=[{CJK_TEXT}])")


def join_fragments(parts):
    return CJK_TOKEN_GAP.sub("", " ".join(parts))


def merge_and_split_cues(cues, duration_ms: int, max_chars=125, max_dur_ms=8000):
    """Balance Whisper native timestamp chunks: repair collapsed spans, merge fragments, and split long blocks."""
    # 0. Repair Whisper collapsed-timestamp anomalies (e.g., 0.36s span for 90 chars preceded by a 6s gap).
    repaired = [dict(c) for c in cues]
    for i, cue in enumerate(repaired):
        span = cue["endMs"] - cue["startMs"]
        text_len = len(cue["text"])
        if text_len >= 35 and span < 1200:
            prev_end = repaired[i - 1]["endMs"] if i > 0 else 0
            gap_before = cue["startMs"] - prev_end
            desired = min(max_dur_ms, max(2200, int(text_len * 60)))
            if gap_before >= 1500:
                borrow = min(gap_before - 200, desired - span)
                if borrow > 0:
                    cue["startMs"] = max(prev_end, cue["startMs"] - borrow)

    # 1. Split any overly long chunk proportionally by sentence (or clause fallback) length.
    split_cues = []
    for cue in repaired:
        text = cue["text"]
        if len(text) <= max_chars and (cue["endMs"] - cue["startMs"]) <= max_dur_ms:
            split_cues.append(cue)
            continue
        parts = [p.strip() for p in re.split(r"(?<=[.!?])\s+|(?<=[。！？])", text) if p.strip()]
        if len(parts) <= 1:
            parts = [p.strip() for p in re.split(r"(?<=[,;:])\s+", text) if p.strip()]
        if len(parts) <= 1:
            split_cues.append(cue)
            continue
        grouped = []
        for p in parts:
            if grouped and len(grouped[-1]) + 1 + len(p) <= max_chars:
                grouped[-1] = join_fragments((grouped[-1], p))
            else:
                grouped.append(p)
        total_len = sum(len(g) for g in grouped) or 1
        span = cue["endMs"] - cue["startMs"]
        cursor = cue["startMs"]
        for i, g in enumerate(grouped):
            if i == len(grouped) - 1:
                end = cue["endMs"]
            else:
                end = cursor + max(500, int(round(span * len(g) / total_len)))
                end = min(end, cue["endMs"])
            split_cues.append({"startMs": cursor, "endMs": max(cursor + 200, end), "text": g})
            cursor = end

    # Next merge short/unfinished fragments with the following chunk when still within limits.
    merged = []
    for cue in split_cues:
        if not merged:
            merged.append(dict(cue))
            continue
        prev = merged[-1]
        prev_text = prev["text"]
        combined_len = len(prev_text) + 1 + len(cue["text"])
        combined_dur = cue["endMs"] - prev["startMs"]
        gap_ms = max(0, cue["startMs"] - prev["endMs"])
        prev_unfinished = not prev_text.endswith((".", "?", "!", "。", "？", "！"))
        prev_too_short = len(prev_text) < 42 or (prev["endMs"] - prev["startMs"]) < 2600
        if (
            (prev_unfinished or prev_too_short)
            and gap_ms <= 1200
            and combined_len <= max_chars
            and combined_dur <= max_dur_ms
        ):
            prev["text"] = join_fragments((prev_text, cue["text"]))
            prev["endMs"] = max(prev["endMs"], cue["endMs"])
        else:
            merged.append(dict(cue))

    return normalize_cues(merged, duration_ms)


def chunks_to_raw_cues(chunks, duration_ms: int):
    raw = []
    for chunk in chunks or []:
        ts = chunk.get("timestamp") or (0.0, duration_ms / 1000.0)
        start_s = ts[0] if ts[0] is not None else 0.0
        end_s = ts[1] if ts[1] is not None else (duration_ms / 1000.0 or start_s + 5.0)
        text = str(chunk.get("text", "")).strip()
        if text:
            raw.append(
                {
                    "startMs": int(round(start_s * 1000)),
                    "endMs": int(round(end_s * 1000)),
                    "text": text,
                }
            )
    return normalize_cues(raw, duration_ms)


def _split_long_word_group(words, max_chars=90, max_dur_ms=6000):
    """Split an overly long single-sentence word sequence at natural pauses or clauses using exact word timestamps."""
    text = join_fragments(w["word"] for w in words)
    if len(words) <= 2 or (
        len(text) <= max_chars and (words[-1]["endMs"] - words[0]["startMs"]) <= max_dur_ms
    ):
        return [words]

    total_chars = len(text)
    ideal = total_chars / 2.0
    best_i = len(words) // 2
    best_score = float("inf")
    clause_starters = {
        "and", "but", "or", "so", "because", "which", "that", "when",
        "if", "where", "while", "although", "though", "then",
    }
    left_chars = 0
    for i in range(1, len(words)):
        prev_w = words[i - 1]
        next_w = words[i]
        left_chars += len(prev_w["word"]) + (1 if i > 1 else 0)
        score = abs(left_chars - ideal) / max(1, total_chars)
        if left_chars < ideal * 0.42 or left_chars > ideal * 1.58:
            score += 0.55
        pause_ms = max(0, next_w["startMs"] - prev_w["endMs"])
        if pause_ms >= 220:
            score -= 0.35
        elif pause_ms >= 120:
            score -= 0.18
        if prev_w["word"].rstrip('"\')]}').endswith((",", ";", ":", "—", "–")):
            score -= 0.28
        if next_w["word"].lstrip('"\'([{').lower() in clause_starters:
            score -= 0.10
        if score < best_score:
            best_score = score
            best_i = i

    return _split_long_word_group(words[:best_i], max_chars, max_dur_ms) + _split_long_word_group(
        words[best_i:], max_chars, max_dur_ms
    )


def build_sentence_cues_from_words(words, duration_ms: int):
    """Group exact word-level timestamps into speech-onset-synced cues of 1 (or at most 2 short) sentences."""
    clean_words = []
    for item in words or []:
        token = " ".join(str(item.get("word", "")).split()).strip()
        if not token:
            continue
        start_ms = max(0, int(round(item["startMs"])))
        end_ms = max(start_ms + 40, int(round(item["endMs"])))
        if duration_ms > 0:
            start_ms = min(start_ms, duration_ms)
            end_ms = min(end_ms, duration_ms)
        if end_ms > start_ms:
            clean_words.append({"startMs": start_ms, "endMs": end_ms, "word": token})

    if not clean_words:
        return []

    # 1. Group words by exact sentence boundaries or clear speech pauses (>= 550ms).
    raw_sentences = []
    current = []
    for idx, word in enumerate(clean_words):
        current.append(word)
        ends_sent = word["word"].rstrip('"\')]}」』）》').endswith((".", "?", "!", "…", "。", "？", "！"))
        next_gap = (
            clean_words[idx + 1]["startMs"] - word["endMs"]
            if idx + 1 < len(clean_words)
            else 0
        )
        if ends_sent or next_gap >= 550:
            raw_sentences.append(current)
            current = []
    if current:
        raw_sentences.append(current)

    # 2. Split any overly long sentence at natural pauses/clauses using exact word timestamps.
    atomic = []
    for sent_words in raw_sentences:
        for group in _split_long_word_group(sent_words, max_chars=90, max_dur_ms=6000):
            text = join_fragments(w["word"] for w in group)
            if text:
                atomic.append(
                    {
                        "startMs": group[0]["startMs"],
                        "endMs": group[-1]["endMs"],
                        "text": text,
                        "sentences": 1,
                    }
                )

    # 3. Allow at most 2 very short back-to-back sentences on one screen (only if gap <= 350ms).
    merged = []
    for cue in atomic:
        if not merged:
            merged.append(cue)
            continue
        prev = merged[-1]
        gap_ms = max(0, cue["startMs"] - prev["endMs"])
        combined_len = len(prev["text"]) + 1 + len(cue["text"])
        combined_dur = cue["endMs"] - prev["startMs"]
        if (
            prev["sentences"] + cue["sentences"] <= 2
            and gap_ms <= 350
            and combined_len <= 70
            and combined_dur <= 5000
        ):
            prev["text"] = join_fragments((prev["text"], cue["text"]))
            prev["endMs"] = max(prev["endMs"], cue["endMs"])
            prev["sentences"] += cue["sentences"]
        else:
            merged.append(cue)

    # 4. Keep startMs strictly pinned to speech onset; add tiny reading tail (<= 220ms) into silence only.
    final = []
    for i, cue in enumerate(merged):
        start_ms = cue["startMs"]
        end_ms = cue["endMs"]
        next_start = merged[i + 1]["startMs"] if i + 1 < len(merged) else duration_ms
        if next_start > end_ms + 80:
            end_ms = min(end_ms + 220, next_start - 60)
        elif next_start > start_ms and end_ms > next_start:
            end_ms = next_start
        if duration_ms > 0:
            end_ms = min(end_ms, duration_ms)
        if end_ms > start_ms:
            final.append({"startMs": start_ms, "endMs": end_ms, "text": cue["text"]})

    return normalize_cues(final, duration_ms)


def _preload_nvidia_cuda_libs():
    """Preload pip-installed NVIDIA CUDA 12 shared libraries (e.g. libcublas.so.12) for CTranslate2."""
    import ctypes
    import glob
    import site

    lib_dirs = []
    for root in [*site.getsitepackages(), site.getusersitepackages()]:
        lib_dirs.extend(glob.glob(os.path.join(root, "nvidia", "*", "lib")))
    existing = [d for d in lib_dirs if os.path.isdir(d)]
    if existing:
        cur = os.environ.get("LD_LIBRARY_PATH", "")
        parts = [p for p in cur.split(":") if p]
        for d in existing:
            if d not in parts:
                parts.insert(0, d)
        os.environ["LD_LIBRARY_PATH"] = ":".join(parts)
    for d in existing:
        for pattern in ("libcublasLt.so.12*", "libcublas.so.12*", "libcudnn*.so.*"):
            for path in sorted(glob.glob(os.path.join(d, pattern))):
                try:
                    ctypes.CDLL(path, mode=ctypes.RTLD_GLOBAL)
                except OSError:
                    pass


def run_asr(config):
    duration_ms = int(config.get("durationMs", 0))
    src_iso = config.get("sourceIso") or source_language(config)[1]
    source_cues = config.get("source") or []
    if source_cues:
        cues = normalize_cues(source_cues, duration_ms)
        print(f"[fw:asr] Reusing {len(cues)} provided source subtitle cues.")
        save_json(ASR_PATH, {
            "backend": "source-subtitles",
            "detectedLang": src_iso or detect_text_language(cues),
            "cues": cues,
        })
        sync_checkpoint_to_drive(config, ASR_PATH)
        return

    model_name = config.get("asrModel", "large-v3-turbo")

    # 0. Prefer faster-whisper (CTranslate2 + Silero VAD + exact word timestamps) so every cue
    #    starts at the exact speech onset and displays 1 (or at most 2 short) sentences per screen.
    try:
        _preload_nvidia_cuda_libs()
        from faster_whisper import WhisperModel

        fw_model = model_name
        if fw_model.startswith("openai/whisper-"):
            fw_model = fw_model[len("openai/whisper-") :]
        fw_source = resolve_model_source(
            fw_model,
            config,
            aliases=(f"whisper-{fw_model}", f"faster-whisper-{fw_model}"),
        )
        print(f"[fw:asr] Loading faster-whisper ({fw_source}) on CUDA float16 with Silero VAD...")
        model = WhisperModel(fw_source, device="cuda", compute_type="float16")
        print(f"[fw:asr] Source language: {src_iso or 'auto-detect'}")
        seg_iter, info = model.transcribe(
            str(AUDIO_PATH),
            language=src_iso or None,
            vad_filter=True,
            vad_parameters={"min_silence_duration_ms": 350, "speech_pad_ms": 80},
            word_timestamps=True,
            condition_on_previous_text=True,
        )
        detected_lang = getattr(info, "language", None) or src_iso
        detected_prob = getattr(info, "language_probability", None)
        if detected_prob is not None:
            print(f"[fw:asr] Detected language: {detected_lang} ({detected_prob:.2f})")
        words = []
        raw_seg_count = 0
        for seg in seg_iter:
            raw_seg_count += 1
            if seg.words:
                for w in seg.words:
                    if w.word and w.start is not None and w.end is not None:
                        words.append(
                            {
                                "startMs": int(round(w.start * 1000)),
                                "endMs": int(round(w.end * 1000)),
                                "word": w.word,
                            }
                        )
            elif seg.text and seg.text.strip():
                words.append(
                    {
                        "startMs": int(round(seg.start * 1000)),
                        "endMs": int(round(seg.end * 1000)),
                        "word": seg.text.strip(),
                    }
                )
        del model
        clear_cuda()
        cues = build_sentence_cues_from_words(words, duration_ms)
        if cues:
            print(
                f"[fw:asr] faster-whisper produced {raw_seg_count} VAD segments / {len(words)} words "
                f"-> {len(cues)} speech-synced sentence cues."
            )
            save_json(
                ASR_PATH,
                {
                    "backend": f"faster-whisper:{fw_model}",
                    "detectedLang": detected_lang,
                    "cues": cues,
                },
            )
            sync_checkpoint_to_drive(config, ASR_PATH)
            return
    except Exception as exc:
        print(f"[fw:asr] faster-whisper unavailable or failed ({exc!r}); falling back to transformers...")
        clear_cuda()

    hf_model = model_name if "/" in model_name else f"openai/whisper-{model_name}"

    import torch
    from transformers import pipeline

    print(f"[fw:asr] Loading transformers Whisper ({hf_model}) on CUDA float16...")
    asr = pipeline(
        "automatic-speech-recognition",
        model=hf_model,
        dtype=torch.float16,
        device="cuda",
    )

    cues = []
    backend = f"transformers:{hf_model}"
    generate_kwargs = {"task": "transcribe"}
    if src_iso:
        generate_kwargs["language"] = src_iso

    # Preserve word-level alignment on Colab images that lack CTranslate2's CUDA 12 libraries.
    try:
        out = asr(
            str(AUDIO_PATH),
            return_timestamps="word",
            chunk_length_s=30,
            stride_length_s=5,
            generate_kwargs=generate_kwargs,
        )
        words = []
        for chunk in out.get("chunks") or []:
            start, end = chunk["timestamp"]
            if start is None or end is None:
                raise ValueError("Whisper returned an incomplete word timestamp.")
            words.append({
                "startMs": int(round(start * 1000)),
                "endMs": int(round(end * 1000)),
                "word": chunk["text"],
            })
        cues = build_sentence_cues_from_words(words, duration_ms)
    except Exception as exc:
        print(f"[fw:asr] Word timestamps unavailable ({exc!r}); trying segment timestamps...")
    if cues:
        del asr
        clear_cuda()
        detected = src_iso or detect_text_language(cues)
        print(f"[fw:asr] Transformers produced {len(words)} word timestamps, {len(cues)} cues, language={detected}.")
        save_json(ASR_PATH, {
            "backend": f"{backend}:word-timestamps",
            "detectedLang": detected,
            "cues": cues,
        })
        sync_checkpoint_to_drive(config, ASR_PATH)
        return

    # 1. Prefer Whisper's native sequential long-form timestamp mode (return_timestamps=True,
    #    no chunk_length_s). Fast & low-memory on T4/L4 while preserving full punctuation,
    #    capitalization, and natural sentence boundaries.
    try:
        out = asr(
            str(AUDIO_PATH),
            return_timestamps=True,
            generate_kwargs=generate_kwargs,
        )
        raw = chunks_to_raw_cues(out.get("chunks"), duration_ms)
        cues = merge_and_split_cues(raw, duration_ms)
        print(
            f"[fw:asr] Native long-form ASR produced {len(raw)} raw chunks "
            f"-> {len(cues)} balanced cues."
        )
    except Exception as exc:
        print(f"[fw:asr] Native long-form ASR failed ({exc!r}); trying chunked ASR...")

    # 2. Fallback: chunked timestamps + sentence balancing.
    if not cues:
        out = asr(
            str(AUDIO_PATH),
            return_timestamps=True,
            chunk_length_s=30,
            stride_length_s=5,
            generate_kwargs=generate_kwargs,
        )
        raw = chunks_to_raw_cues(out.get("chunks"), duration_ms)
        cues = merge_and_split_cues(raw, duration_ms)
        print(
            f"[fw:asr] Chunked ASR produced {len(raw)} raw chunks "
            f"-> {len(cues)} balanced cues."
        )

    del asr
    clear_cuda()
    if not cues:
        raise RuntimeError("ASR returned zero segments.")
    save_json(ASR_PATH, {
        "backend": backend,
        "detectedLang": src_iso or detect_text_language(cues),
        "cues": cues,
    })
    sync_checkpoint_to_drive(config, ASR_PATH)


CJK_RE = re.compile(r"[\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff]")
CJK_BLOCK_RE = re.compile(r"[\u3000-\u303f\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff\uff01-\uff65]")
THOUGHT_BLOCK_RE = re.compile(r"<\|channel>thought[\s\S]*?<channel\|>", re.DOTALL)


def has_cjk(text: str) -> bool:
    return bool(CJK_RE.search(text or ""))


def strip_thought_blocks(text: str) -> str:
    return THOUGHT_BLOCK_RE.sub("", text or "").strip()


def build_cjk_token_ids(tokenizer):
    """Collect vocabulary token IDs that emit CJK ideographs/punctuation for hard decoding suppression."""
    special_ids = set(getattr(tokenizer, "all_special_ids", []) or [])
    vocab = tokenizer.get_vocab() if hasattr(tokenizer, "get_vocab") else {}
    blocked = [
        tid
        for tok, tid in vocab.items()
        if tid not in special_ids and isinstance(tok, str) and CJK_BLOCK_RE.search(tok)
    ]
    # Byte-level BPE tokenizers (e.g. Qwen2.5) encode UTF-8 bytes in vocab strings rather than raw CJK.
    if not blocked and vocab:
        for tid in sorted(vocab.values()):
            if tid in special_ids:
                continue
            try:
                decoded = tokenizer.decode([tid], skip_special_tokens=True)
            except Exception:
                continue
            if decoded and CJK_BLOCK_RE.search(decoded):
                blocked.append(tid)
    return sorted(set(blocked))


def make_cjk_logits_processor(cjk_token_ids):
    if not cjk_token_ids:
        return None
    import torch
    from transformers import LogitsProcessor, LogitsProcessorList

    class CjkBlockerLogitsProcessor(LogitsProcessor):
        def __init__(self, token_ids):
            self._cpu_ids = torch.tensor(token_ids, dtype=torch.long)
            self._by_device = {}

        def __call__(self, input_ids, scores):
            dev = scores.device
            idx = self._by_device.get(dev)
            if idx is None:
                valid = self._cpu_ids[self._cpu_ids < scores.shape[-1]]
                idx = valid.to(dev)
                self._by_device[dev] = idx
            if idx.numel() > 0:
                scores.index_fill_(1, idx, float("-inf"))
            return scores

    return LogitsProcessorList([CjkBlockerLogitsProcessor(cjk_token_ids)])


def _preferred_compute_dtype(torch):
    if torch.cuda.is_available():
        major, _ = torch.cuda.get_device_capability(0)
        if major >= 8:
            return torch.bfloat16, "bf16"
    return torch.float16, "fp16"


def _load_single_llm(model_id: str, config, vram_gib: float, torch):
    source = resolve_model_source(model_id, config)
    gemma4 = is_gemma4_model(model_id)
    compute_dtype, dtype_name = _preferred_compute_dtype(torch)
    low = model_id.lower()

    if gemma4:
        from transformers import AutoProcessor

        try:
            from transformers import AutoModelForMultimodalLM as ModelCls
        except ImportError:
            from transformers import AutoModelForImageTextToText as ModelCls
    else:
        from transformers import AutoModelForCausalLM as ModelCls
        from transformers import AutoTokenizer

    # Determine whether full-precision (bf16/fp16) fits comfortably in GPU VRAM.
    is_small = any(tag in low for tag in ("e2b", "e4b", "3b", "4b"))
    is_mid_7b = "7b" in low or "8b" in low or "9b" in low
    can_native = (
        vram_gib >= 32.0
        or (is_small and vram_gib >= 20.0)
        or (is_mid_7b and not gemma4 and vram_gib >= 20.0)
        or ("3b" in low and vram_gib >= 12.0)
    )

    def load_tokenizer_or_processor():
        if gemma4:
            proc = AutoProcessor.from_pretrained(source, padding_side="left")
            tok = getattr(proc, "tokenizer", proc)
            return proc, tok
        tok = AutoTokenizer.from_pretrained(source)
        return None, tok

    # 1. Try native precision when VRAM allows.
    if can_native:
        try:
            print(f"[fw:llm] Loading {model_id} from {source} (native {dtype_name}, VRAM={vram_gib:.1f} GiB)...")
            processor, tokenizer = load_tokenizer_or_processor()
            model = ModelCls.from_pretrained(
                source,
                dtype=compute_dtype,
                device_map="auto",
            )
            model.eval()
            return processor, tokenizer, model, f"{model_id} ({dtype_name})"
        except Exception as exc:
            print(f"[fw:llm] Native load of {model_id} failed ({exc!r}); trying 4-bit NF4...")
            clear_cuda()

    # 2. Load in 4-bit NF4 (fits Gemma 4 12B cleanly in ~7-8 GiB on both T4 16 GiB and L4 24 GiB).
    from transformers import BitsAndBytesConfig

    print(f"[fw:llm] Loading {model_id} from {source} (4-bit NF4/{dtype_name}, VRAM={vram_gib:.1f} GiB)...")
    quant = BitsAndBytesConfig(
        load_in_4bit=True,
        bnb_4bit_compute_dtype=compute_dtype,
        bnb_4bit_quant_type="nf4",
        bnb_4bit_use_double_quant=True,
    )
    processor, tokenizer = load_tokenizer_or_processor()
    model = ModelCls.from_pretrained(
        source,
        quantization_config=quant,
        dtype=compute_dtype,
        device_map="auto",
    )
    model.eval()
    return processor, tokenizer, model, f"{model_id} (4-bit)"


def get_llm(config):
    profile = str(config.get("profile", "balanced")).lower()
    preferred = config.get("llmModel", DEFAULT_LLM_MODEL)
    if profile == "economy" and preferred == DEFAULT_LLM_MODEL:
        preferred = ECONOMY_LLM_MODEL

    if _FW_LLM_CACHE.get("requested") == preferred and "model" in _FW_LLM_CACHE:
        return _FW_LLM_CACHE

    unload_llm()
    import torch

    vram_gib = (
        torch.cuda.get_device_properties(0).total_memory / (1024**3)
        if torch.cuda.is_available()
        else 0.0
    )

    try:
        processor, tokenizer, model, actual = _load_single_llm(preferred, config, vram_gib, torch)
    except Exception as exc:
        fallback = ECONOMY_LLM_MODEL if is_gemma4_model(preferred) else "Qwen/Qwen2.5-3B-Instruct"
        if fallback == preferred:
            raise
        print(f"[fw:llm] Failed to load {preferred} ({exc!r}); falling back to {fallback}...")
        clear_cuda()
        processor, tokenizer, model, actual = _load_single_llm(fallback, config, vram_gib, torch)

    cjk_ids = build_cjk_token_ids(tokenizer)
    print(f"[fw:llm] Loaded {actual} (CJK suppression index: {len(cjk_ids)} tokens).")

    _FW_LLM_CACHE.update(
        {
            "requested": preferred,
            "actual": actual,
            "is_gemma4": is_gemma4_model(actual),
            "processor": processor,
            "tokenizer": tokenizer,
            "model": model,
            "cjk_logits_processor": make_cjk_logits_processor(cjk_ids),
        }
    )
    return _FW_LLM_CACHE


def _render_prompt(bundle, system_prompt: str, user_prompt: str) -> str:
    messages = [
        {"role": "system", "content": system_prompt},
        {"role": "user", "content": user_prompt},
    ]
    renderer = bundle["processor"] if bundle["processor"] is not None else bundle["tokenizer"]
    try:
        return renderer.apply_chat_template(
            messages,
            tokenize=False,
            add_generation_prompt=True,
            enable_thinking=False,
        )
    except TypeError:
        return renderer.apply_chat_template(
            messages,
            tokenize=False,
            add_generation_prompt=True,
        )


def _pad_token_id(tokenizer):
    if tokenizer.pad_token_id is not None:
        return tokenizer.pad_token_id
    eos = tokenizer.eos_token_id
    if isinstance(eos, (list, tuple)):
        return eos[0]
    return eos


def _generate_kwargs(bundle, max_new_tokens: int, block_cjk: bool):
    tokenizer = bundle["tokenizer"]
    kwargs = {
        "max_new_tokens": max_new_tokens,
        "do_sample": False,
        "temperature": None,
        "top_p": None,
        "top_k": None,
        "pad_token_id": _pad_token_id(tokenizer),
    }
    if block_cjk and bundle.get("cjk_logits_processor") is not None:
        kwargs["logits_processor"] = bundle["cjk_logits_processor"]
    return kwargs


def chat_text(
    config,
    system_prompt: str,
    user_prompt: str,
    max_new_tokens: int = 1024,
    block_cjk: bool = False,
) -> str:
    import torch

    bundle = get_llm(config)
    tokenizer = bundle["tokenizer"]
    model = bundle["model"]
    prompt_text = _render_prompt(bundle, system_prompt, user_prompt)
    inputs = tokenizer([prompt_text], return_tensors="pt", add_special_tokens=False).to(model.device)
    with torch.no_grad():
        generated = model.generate(
            **inputs,
            **_generate_kwargs(bundle, max_new_tokens=max_new_tokens, block_cjk=block_cjk),
        )
    new_tokens = generated[0][inputs["input_ids"].shape[1] :]
    decoded = tokenizer.decode(new_tokens, skip_special_tokens=True)
    return strip_thought_blocks(decoded)


def chat_text_batch(config, prompts, max_new_tokens: int = 320, block_cjk: bool = False):
    """Run independent (system, user) prompts in one left-padded GPU batch (3-4x faster on T4/L4)."""
    import torch

    if not prompts:
        return []
    if len(prompts) == 1:
        s, u = prompts[0]
        return [chat_text(config, s, u, max_new_tokens=max_new_tokens, block_cjk=block_cjk)]

    bundle = get_llm(config)
    tokenizer = bundle["tokenizer"]
    model = bundle["model"]
    orig_padding_side = tokenizer.padding_side
    tokenizer.padding_side = "left"
    if tokenizer.pad_token_id is None:
        tokenizer.pad_token_id = _pad_token_id(tokenizer)
    try:
        texts = [_render_prompt(bundle, s, u) for s, u in prompts]
        inputs = tokenizer(
            texts,
            return_tensors="pt",
            padding=True,
            add_special_tokens=False,
        ).to(model.device)
        prompt_len = inputs["input_ids"].shape[1]
        with torch.no_grad():
            generated = model.generate(
                **inputs,
                **_generate_kwargs(bundle, max_new_tokens=max_new_tokens, block_cjk=block_cjk),
            )
        return [
            strip_thought_blocks(tokenizer.decode(row[prompt_len:], skip_special_tokens=True))
            for row in generated
        ]
    except Exception as exc:
        print(f"[fw:llm] Batched generate failed ({exc!r}); falling back to sequential...")
        clear_cuda()
        return [
            chat_text(config, s, u, max_new_tokens=max_new_tokens, block_cjk=block_cjk)
            for s, u in prompts
        ]
    finally:
        tokenizer.padding_side = orig_padding_side


def chat_json(
    config,
    system_prompt: str,
    user_prompt: str,
    max_new_tokens: int = 1536,
    block_cjk: bool = False,
):
    raw = chat_text(
        config,
        system_prompt,
        user_prompt,
        max_new_tokens=max_new_tokens,
        block_cjk=block_cjk,
    )
    return extract_json(raw)


def extract_json(text: str):
    fenced = re.search(r"```(?:json)?\s*([\s\S]*?)```", text)
    candidate = fenced.group(1).strip() if fenced else text.strip()
    try:
        return json.loads(candidate)
    except json.JSONDecodeError:
        pass
    for open_ch, close_ch in [("[", "]"), ("{", "}")]:
        start = candidate.find(open_ch)
        end = candidate.rfind(close_ch)
        if start != -1 and end != -1 and end > start:
            try:
                return json.loads(candidate[start : end + 1])
            except json.JSONDecodeError:
                continue
    raise ValueError(f"Could not parse JSON from model output: {text[:400]!r}")


def parse_glossary(glossary_text: str):
    pairs = []
    for line in glossary_text.splitlines():
        for sep in ("→", " => ", " = "):
            if sep in line:
                term, target = line.split(sep, 1)
                term = term.strip()
                target = target.strip()
                if term and target:
                    pairs.append((term, target))
                break
    return pairs


def clean_single_line(text: str) -> str:
    text = strip_thought_blocks(text)
    text = re.sub(r"^(?:Bản dịch(?:\s+tiếng Việt)?|VI|Translation)\s*[:：]\s*", "", text, flags=re.I)
    if len(text) >= 2 and text[0] == text[-1] and text[0] in ('"', "'", "“"):
        text = text[1:-1].strip()
    return " ".join(text.split())


def run_translate(config):
    """Translate each cue 1-to-1 with read-only surrounding context to eliminate cue drift."""
    asr_data = load_json(ASR_PATH)
    cues = asr_data["cues"]
    domain = config.get("domain", "General Education")
    audience = config.get("audience", "Beginners")
    glossary = config.get("glossary", "").strip() or "(None)"

    src_code, src_iso, _, src_name, _ = source_language(config, asr_data.get("detectedLang"))
    tgt_code, tgt_iso, _, tgt_name, tgt_script = resolve_lang(config.get("targetLang"), "vi")
    allow_cjk = is_cjk_lang(tgt_code)
    block_cjk = not allow_cjk
    same_language = src_iso == tgt_iso

    if same_language:
        system_prompt = (
            f"You are a professional subtitle editor polishing {tgt_name} lecture captions.\n"
            "Strict rules:\n"
            "1. ONLY polish the text inside <CURRENT>...</CURRENT>. NEVER merge words from <PREV> or <NEXT>.\n"
            f"2. Write strictly in {tgt_script}. Keep exact meaning, proper nouns, numbers, and glossary terms.\n"
            "3. Fix minor ASR typos/punctuation while keeping natural spoken conciseness.\n"
            "4. Output ONLY the cleaned subtitle text with no labels, notes, or extra quotes."
        )
    else:
        vi_rule = (
            "6. For Vietnamese technical lectures, keep phrasing natural and terminology consistent across cues. "
            "Prefer established terms (e.g. 'AI agent', 'agentic AI', 'prompt', 'token', 'API', 'LLM') "
            "instead of awkward literal translations like 'AI đại lý' or 'hệ thống AI mang tính đại lý'.\n"
            if tgt_code == "vi"
            else ""
        )
        out_rule_num = "7" if vi_rule else "6"
        system_prompt = (
            f"You are a professional translator localizing science/tech lecture subtitles from {src_name} into {tgt_name}.\n"
            "Strict rules:\n"
            "1. ONLY translate the exact text inside <CURRENT>...</CURRENT>. NEVER translate or pull words from <PREV> or <NEXT>, even if <CURRENT> ends mid-sentence.\n"
            f"2. Write strictly in {tgt_script}.\n"
            "3. Preserve proper nouns (people, companies, products, courses such as Google, Bing, Baidu, Instagram, Snapchat, "
            "Star Wars, Siri, Rihanna, Coursera, Landing AI, DeepLearning.AI) — do not mistranslate brand names.\n"
            "4. Translate numbers, units, and quantifiers accurately.\n"
            "5. Follow the project glossary whenever a glossary term appears.\n"
            f"{vi_rule}"
            f"{out_rule_num}. Output ONLY the {tgt_name} translation with no labels, explanations, or extra quotes."
        )

    prompts = []
    for i, cue in enumerate(cues):
        prev_text = cues[i - 1]["text"] if i > 0 else "(Start of lecture)"
        next_text = cues[i + 1]["text"] if i + 1 < len(cues) else "(End of lecture)"
        user_prompt = (
            f"Domain: {domain} | Audience: {audience}\n"
            f"Glossary:\n{glossary}\n\n"
            f"<PREV>{prev_text}</PREV>\n"
            f"<CURRENT>{cue['text']}</CURRENT>\n"
            f"<NEXT>{next_text}</NEXT>\n\n"
            f"{tgt_name} subtitle for <CURRENT> only:"
        )
        prompts.append((system_prompt, user_prompt))

    raw_outputs = []
    batch_size = 4
    for offset in range(0, len(prompts), batch_size):
        raw_outputs.extend(
            chat_text_batch(
                config,
                prompts[offset : offset + batch_size],
                max_new_tokens=280,
                block_cjk=block_cjk,
            )
        )

    def has_prompt_leak(val: str) -> bool:
        low = (val or "").lower()
        return any(
            marker in low
            for marker in (
                "glossary:",
                "domain:",
                "từ điển:",
                "chủ đề:",
                "<current>",
                "<prev>",
                "<next>",
                "for <current> only",
            )
        )

    def bad_length_ratio(src_text: str, dst_text: str) -> bool:
        src_len = len(src_text)
        if src_len < 30:
            return False
        ratio = len(dst_text) / max(src_len, 1)
        src_cjk = is_cjk_lang(src_code)
        if src_cjk and not allow_cjk:
            return ratio < 0.7 or ratio > 5.0
        if not src_cjk and allow_cjk:
            return ratio < 0.15 or ratio > 1.5
        return ratio < 0.4 or ratio > 2.3

    segments = []
    for i, (cue, raw_out) in enumerate(zip(cues, raw_outputs)):
        seg_id = f"seg-{i + 1}"
        translated = clean_single_line(raw_out)

        bad_script = (not allow_cjk) and has_cjk(translated)
        needs_retry = (
            not translated
            or bad_script
            or has_prompt_leak(translated)
            or bad_length_ratio(cue["text"], translated)
        )
        if needs_retry:
            glossary_note = f"Glossary: {glossary}\n" if glossary != "(None)" else ""
            retry_prompt = (
                f"{glossary_note}"
                f"Translate ONLY the following {src_name} subtitle into natural {tgt_name} "
                f"({tgt_script}; output ONLY the translated line with no labels or explanations):\n\n"
                f"{cue['text']}"
            )
            retry = clean_single_line(
                chat_text(
                    config,
                    f"You are a precise {src_name}-to-{tgt_name} subtitle translator. Output ONLY the translated subtitle sentence and nothing else.",
                    retry_prompt,
                    max_new_tokens=280,
                    block_cjk=block_cjk,
                )
            )
            retry_bad_script = (not allow_cjk) and has_cjk(retry)
            if retry and not retry_bad_script and not has_prompt_leak(retry):
                translated = retry
            elif bad_script:
                translated = CJK_RE.sub("", translated).strip()

        segments.append(
            {
                "id": seg_id,
                "startMs": cue["startMs"],
                "endMs": cue["endMs"],
                "source": cue["text"],
                "translation": translated or cue["text"],
            }
        )

    print(
        f"[fw:translate] Translated {len(segments)} segments ({src_name} -> {tgt_name}, 1-to-1 context-aligned)."
    )
    save_json(
        TRANSLATE_PATH,
        {
            "llm": _FW_LLM_CACHE.get("actual", ""),
            "sourceLang": src_code,
            "targetLang": tgt_code,
            "segments": segments,
        },
    )
    sync_checkpoint_to_drive(config, TRANSLATE_PATH)


def run_qa(config):
    data = load_json(TRANSLATE_PATH)
    segments = data["segments"]
    domain = config.get("domain", "General Education")
    glossary_raw = config.get("glossary", "").strip()
    glossary_pairs = parse_glossary(glossary_raw)
    src_code, _, _, src_name, _ = source_language(config, data.get("sourceLang"))
    tgt_code, _, _, tgt_name, tgt_script = resolve_lang(
        data.get("targetLang") or config.get("targetLang"), "vi"
    )
    allow_cjk = is_cjk_lang(tgt_code)
    block_cjk = not allow_cjk
    src_cjk = is_cjk_lang(src_code)

    findings = []
    seen_keys = set()

    def add_finding(seg_id: str, title: str, detail: str, level: str):
        key = (seg_id, title.lower())
        if key in seen_keys:
            return
        seen_keys.add(key)
        findings.append(
            {
                "id": f"qa-{len(findings) + 1}",
                "segmentId": seg_id,
                "title": title,
                "detail": detail,
                "level": level if level in ("warning", "info") else "info",
            }
        )

    # 1. Deterministic checks: unwanted CJK leak, glossary compliance & length anomaly.
    for seg in segments:
        if not allow_cjk and has_cjk(seg["translation"]):
            add_finding(
                seg["id"],
                "Script leak detected",
                f"Translation contains unexpected CJK characters — review and rewrite strictly in {tgt_name}.",
                "warning",
            )
        src_low = seg["source"].lower()
        dst_low = seg["translation"].lower()
        for term, target in glossary_pairs:
            t_low = term.lower()
            matched = (t_low in src_low) if src_cjk else bool(re.search(rf"\b{re.escape(t_low)}\b", src_low))
            if matched:
                core_target = re.sub(r"\s*\([^)]*\)", "", target).strip().lower()
                if target.lower() not in dst_low and (not core_target or core_target not in dst_low):
                    add_finding(
                        seg["id"],
                        "Glossary term mismatch",
                        f"Source contains “{term}”, expected glossary translation “{target}”.",
                        "warning",
                    )
                    break
        if len(seg["source"]) >= 45:
            ratio = len(seg["translation"]) / max(len(seg["source"]), 1)
            anomaly = (
                (ratio < 0.7 or ratio > 5.0)
                if (src_cjk and not allow_cjk)
                else (ratio < 0.15 or ratio > 1.5)
                if (not src_cjk and allow_cjk)
                else (ratio < 0.45 or ratio > 2.3)
            )
            if anomaly:
                add_finding(
                    seg["id"],
                    "Unusual translation length",
                    f"Length ratio {tgt_code.upper()}/{src_code.upper()} is {ratio:.2f}× — verify nothing was omitted or added.",
                    "warning",
                )

    # 2. Semantic LLM QA pass.
    system_prompt = (
        f"You are a translation QA editor reviewing a {src_name} -> {tgt_name} lecture localization. "
        f"Write the finding titles and details strictly in {tgt_script}. "
        "Review all segments and identify 2 to 4 most important issues for a human reviewer:\n"
        "- Suspected ASR mishearings or wrong proper nouns\n"
        "- Wrong numbers, units, or quantifiers\n"
        "- Nuance or terminology drift.\n"
        "Return ONLY a valid JSON array."
    )
    compact = [
        {"id": s["id"], "source": s["source"], "translation": s["translation"]}
        for s in segments
    ]
    user_prompt = (
        f"Domain: {domain}\n"
        f"Glossary:\n{glossary_raw or '(None)'}\n\n"
        f"Return a JSON array (2 to 4 items) in {tgt_name}:\n"
        '[{"segmentId": "seg-1", "title": "Short title", '
        '"detail": "Actionable reviewer note", "level": "warning" or "info"}]\n\n'
        f"Segments:\n{json.dumps(compact, ensure_ascii=False, indent=2)}"
    )
    valid_ids = {s["id"] for s in segments}
    try:
        items = chat_json(
            config,
            system_prompt,
            user_prompt,
            max_new_tokens=1024,
            block_cjk=block_cjk,
        )
        if isinstance(items, dict) and "findings" in items:
            items = items["findings"]
        if isinstance(items, list):
            for item in items[:4]:
                if not isinstance(item, dict):
                    continue
                seg_id = str(item.get("segmentId", ""))
                if seg_id not in valid_ids:
                    continue
                title = strip_thought_blocks(str(item.get("title", "Review translation")))
                detail = strip_thought_blocks(str(item.get("detail", "")))
                level = str(item.get("level", "info")).lower()
                if not allow_cjk and (has_cjk(title) or has_cjk(detail)):
                    continue
                if title and detail:
                    add_finding(seg_id, title, detail, level)
    except Exception as exc:
        print(f"[fw:qa] Semantic QA parse error ({exc}); keeping deterministic findings.")

    if not findings and segments:
        add_finding(
            segments[0]["id"],
            "Verify opening tone",
            f"Check opening terminology and tone in {tgt_name}.",
            "info",
        )

    findings = findings[:6]
    print(f"[fw:qa] Produced {len(findings)} QA findings.")
    save_json(QA_PATH, {"findings": findings})
    sync_checkpoint_to_drive(config, QA_PATH)


def run_rewrite(config):
    """Rewrite subtitle translations into smooth target-language lecture narration + key concept additions."""
    data = load_json(TRANSLATE_PATH)
    segments = data["segments"]
    domain = config.get("domain", "General Education")
    audience = config.get("audience", "Beginners")
    tgt_code, _, _, tgt_name, tgt_script = resolve_lang(
        data.get("targetLang") or config.get("targetLang"), "vi"
    )
    allow_cjk = is_cjk_lang(tgt_code)
    block_cjk = not allow_cjk

    system_prompt = (
        f"You are an educational script editor writing smooth {tgt_name} lecture narration ({tgt_script}).\n"
        "For each input segment, produce:\n"
        f"1. 'rewrite': Rewrite the translation into natural, clear spoken {tgt_name} lecture narration "
        "(smoother than literal subtitles, keeping full accuracy without inventing facts or meta-commentary).\n"
        f"2. 'addition': A brief 1–2 sentence conceptual explanation in {tgt_name} tailored to the audience ONLY for "
        "the single most important technical concept in the batch; set null for all other segments.\n"
        "Return ONLY a valid JSON array with the exact same number of elements."
    )

    rewrites = {}
    batch_size = 6
    for offset in range(0, len(segments), batch_size):
        batch = segments[offset : offset + batch_size]
        payload = [
            {"id": s["id"], "source": s["source"], "translation": s["translation"]}
            for s in batch
        ]
        user_prompt = (
            f"Domain: {domain} | Audience: {audience} | Output language: {tgt_name}\n"
            f"Return a JSON array with exactly {len(payload)} elements:\n"
            '[{"id": "seg-1", "rewrite": "...", "addition": null or "..."}]\n\n'
            f"{json.dumps(payload, ensure_ascii=False, indent=2)}"
        )
        try:
            items = chat_json(
                config,
                system_prompt,
                user_prompt,
                max_new_tokens=1536,
                block_cjk=block_cjk,
            )
            if isinstance(items, dict) and "items" in items:
                items = items["items"]
            if isinstance(items, list):
                for entry in items:
                    if isinstance(entry, dict) and entry.get("id") and entry.get("rewrite"):
                        rw = clean_single_line(str(entry["rewrite"]))
                        if not allow_cjk and has_cjk(rw):
                            rw = ""
                        add = entry.get("addition")
                        if isinstance(add, str):
                            add = clean_single_line(add) or None
                            if add and add.lower() in ("null", "none", "không có", "无", "なし", "없음"):
                                add = None
                            if add and (not allow_cjk) and has_cjk(add):
                                add = None
                        else:
                            add = None
                        if rw:
                            rewrites[str(entry["id"])] = (rw, add)
        except Exception as exc:
            print(f"[fw:rewrite] Batch {offset} error ({exc}); falling back to translation.")

    enriched = []
    additions_count = 0
    for seg in segments:
        rw, add = rewrites.get(seg["id"], (seg["translation"], None))
        if add:
            additions_count += 1
        enriched.append(
            {
                "id": seg["id"],
                "startMs": seg["startMs"],
                "endMs": seg["endMs"],
                "source": seg["source"],
                "translation": seg["translation"],
                "rewrite": rw,
                "addition": add,
                "editedTranslation": None,
                "reviewed": False,
            }
        )
    print(f"[fw:rewrite] Rewrote {len(enriched)} segments ({additions_count} conceptual additions).")
    save_json(REWRITE_PATH, {"segments": enriched})
    sync_checkpoint_to_drive(config, REWRITE_PATH)


def _resample_mono(clip, src_rate: int, dst_rate: int):
    import numpy as np

    clip = np.asarray(clip, dtype=np.float32).reshape(-1)
    if src_rate == dst_rate or clip.size == 0:
        return clip
    count = max(1, int(round(clip.size * dst_rate / src_rate)))
    old = np.linspace(0.0, 1.0, clip.size)
    new = np.linspace(0.0, 1.0, count)
    return np.interp(new, old, clip).astype(np.float32)


def run_tts(config):
    """Synthesize the translated cues with a preset voice and lay them on a timeline."""
    trans_data = load_json(TRANSLATE_PATH)
    segments = trans_data.get("segments", [])
    if not segments:
        raise ValueError("No translated segments to dub.")
    tgt_code = str(trans_data.get("targetLang", config.get("targetLang", "vi"))).lower()
    if tgt_code not in ("vi", "en"):
        raise ValueError(f"Dubbing supports Vietnamese and English targets, got {tgt_code!r}.")
    duration_ms = max(int(config.get("durationMs", 0)), 1)
    try:
        from vieneu import Vieneu
    except ImportError as error:
        raise RuntimeError(
            "VieNeu-TTS is not installed on the Colab runtime (pip install vieneu)."
        ) from error
    import numpy as np
    import soundfile as sf

    tts = Vieneu()
    total = duration_ms * DUB_SAMPLE_RATE // 1000
    timeline = np.zeros(total, dtype=np.float32)
    voiced = 0
    for seg in segments:
        text = (seg.get("translation") or "").strip()
        start_ms = int(seg.get("startMs", 0))
        end_ms = int(seg.get("endMs", start_ms))
        if not text or end_ms <= start_ms:
            continue
        start = start_ms * DUB_SAMPLE_RATE // 1000
        slot = max((end_ms - start_ms) * DUB_SAMPLE_RATE // 1000, 1)
        clip_path = WORK_DIR / "_tts_clip.wav"
        tts.save(tts.infer(text), str(clip_path))
        clip, rate = sf.read(str(clip_path))
        clip = np.asarray(clip, dtype=np.float32)
        if clip.ndim == 2:
            clip = clip.mean(axis=1)
        clip = clip.reshape(-1)
        if clip.size == 0:
            continue
        clip = _resample_mono(clip, int(rate), DUB_SAMPLE_RATE)
        if clip.size > slot:
            if clip.size / slot > DUB_MAX_SPEEDUP:
                clip = clip[:slot]
            else:
                clip = _resample_mono(clip, clip.size, slot)
        if start >= total:
            continue
        end = min(start + clip.size, total)
        timeline[start:end] = clip[: end - start]
        voiced += 1
    peak = float(np.max(np.abs(timeline))) if voiced else 0.0
    if peak > 0.89:
        timeline = (timeline * (0.89 / peak)).astype(np.float32)
    import wave

    with wave.open(str(DUB_PATH), "wb") as wav:
        wav.setnchannels(1)
        wav.setsampwidth(2)
        wav.setframerate(DUB_SAMPLE_RATE)
        wav.writeframes((np.clip(timeline, -1.0, 1.0) * 32767).astype(np.int16).tobytes())
    print(f"[fw:tts] Dubbed {voiced}/{len(segments)} segments to {DUB_PATH.name}.")
    sync_checkpoint_to_drive(config, DUB_PATH)


def run_finalize(config):
    rewrite_data = load_json(REWRITE_PATH)
    qa_data = load_json(QA_PATH)
    asr_data = load_json(ASR_PATH)
    trans_data = load_json(TRANSLATE_PATH)
    result = {
        "asrBackend": asr_data.get("backend", ""),
        "llmBackend": trans_data.get("llm", ""),
        "segments": rewrite_data["segments"],
        "findings": qa_data["findings"],
    }
    save_json(RESULT_PATH, result)
    sync_checkpoint_to_drive(config, RESULT_PATH)
    if HF_TOKEN_PATH.is_file():
        try:
            HF_TOKEN_PATH.unlink()
        except Exception:
            pass
    if RCLONE_CONF_PATH.is_file():
        try:
            RCLONE_CONF_PATH.unlink()
        except Exception:
            pass
    unload_llm()
    print(
        f"[fw:finalize] Saved result.json ({len(result['segments'])} segments, "
        f"{len(result['findings'])} findings)."
    )


def main():
    config = load_json(CONFIG_PATH)
    bootstrap_env(config)
    if STAGE == "asr":
        run_asr(config)
    elif STAGE == "translate":
        run_translate(config)
    elif STAGE == "qa":
        run_qa(config)
    elif STAGE == "rewrite":
        run_rewrite(config)
    elif STAGE == "tts":
        run_tts(config)
    elif STAGE == "finalize":
        run_finalize(config)
    else:
        raise ValueError(f"Unknown stage: {STAGE}")
    print(f"[fw:done:{STAGE}]")


if __name__ == "__main__":
    main()
