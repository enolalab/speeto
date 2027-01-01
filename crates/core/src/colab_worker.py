import atexit
import gc
import json
import os
import re
import shutil
import subprocess
import tarfile
import time
import urllib.error
import urllib.request
from concurrent.futures import ThreadPoolExecutor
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


def resolve_model_source(repo_id: str, config, aliases=(), stage_to_ssd: bool = True):
    """Resolve a model snapshot from local SSD cache or mounted Google Drive.

    Large models (> 3 GiB, e.g. Gemma 4 12B) or calls with stage_to_ssd=False
    are read directly from Drive so we avoid copying ~24 GB over FUSE first.
    """
    slug = repo_id.split("/")[-1]
    candidates = [slug, repo_id.replace("/", "--"), *aliases]

    # 1. Reuse any snapshot already staged on local SSD in this Colab session.
    for name in candidates:
        local_dir = Path("/tmp/fw_models") / name
        if (local_dir / ".fw_staged").is_file():
            print(f"[fw:cache] Using SSD-staged model at {local_dir}", flush=True)
            return str(local_dir)

    # 2. Check mounted Google Drive (/content/drive/MyDrive/<folder>/models).
    drive_dir = get_drive_dir(config)
    if drive_dir is not None:
        models_root = drive_dir / "models"
        if models_root.is_dir():
            for name in candidates:
                src_dir = models_root / name
                if src_dir.is_dir() and any(src_dir.iterdir()):
                    total_bytes = sum(
                        f.stat().st_size for f in src_dir.rglob("*") if f.is_file()
                    )
                    if not stage_to_ssd or total_bytes > 3 * 1024**3:
                        print(
                            f"[fw:cache] Loading model directly from Drive: {src_dir}",
                            flush=True,
                        )
                        return str(src_dir)
                    local_dir = Path("/tmp/fw_models") / name
                    marker = local_dir / ".fw_staged"
                    try:
                        local_dir.parent.mkdir(parents=True, exist_ok=True)
                        if local_dir.exists():
                            shutil.rmtree(local_dir, ignore_errors=True)
                        print(
                            f"[fw:cache] Staging {src_dir} -> {local_dir} (local SSD)...",
                            flush=True,
                        )
                        shutil.copytree(src_dir, local_dir)
                        marker.write_text("ok", encoding="utf-8")
                        return str(local_dir)
                    except Exception as exc:
                        print(
                            f"[fw:cache] SSD staging failed ({exc!r}); reading directly from {src_dir}...",
                            flush=True,
                        )
                        return str(src_dir)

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
        except Exception as exc:
            print(f"[fw:cache] Drive checkpoint sync skipped ({exc!r}).")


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
    proc = _FW_LLM_CACHE.pop("proc", None)
    if proc is not None:
        try:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=10)
                except Exception:
                    proc.kill()
                    proc.wait(timeout=5)
        except Exception:
            pass
    _FW_LLM_CACHE.clear()
    clear_cuda()


if not globals().get("_FW_ATEXIT_REGISTERED"):
    atexit.register(unload_llm)
    globals()["_FW_ATEXIT_REGISTERED"] = True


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
    lib_dirs.extend(glob.glob("/usr/local/cuda-12*/targets/*/lib"))
    lib_dirs.append("/usr/local/cuda/lib64")
    existing = [d for d in lib_dirs if os.path.isdir(d)]
    if existing:
        cur = os.environ.get("LD_LIBRARY_PATH", "")
        parts = [p for p in cur.split(":") if p]
        for d in existing:
            if d not in parts:
                parts.insert(0, d)
        os.environ["LD_LIBRARY_PATH"] = ":".join(parts)
    for d in existing:
        for pattern in ("libcublasLt.so.12*", "libcublas.so.12*"):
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
    for asr_attempt in range(2):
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
            break
        except Exception as exc:
            if asr_attempt == 0 and _FW_LLM_CACHE:
                print(
                    f"[fw:asr] Unloading warm LLM and retrying faster-whisper with full VRAM ({exc!r})...",
                    flush=True,
                )
                unload_llm()
                continue
            print(
                f"[fw:asr] faster-whisper unavailable or failed ({exc!r}); falling back to transformers...",
                flush=True,
            )
            clear_cuda()
            break

    unload_llm()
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
    source = resolve_model_source(model_id, config, stage_to_ssd=False)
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
            print(
                f"[fw:llm] Loading {model_id} from {source} (native {dtype_name}, VRAM={vram_gib:.1f} GiB)...",
                flush=True,
            )
            processor, tokenizer = load_tokenizer_or_processor()
            model = ModelCls.from_pretrained(
                source,
                dtype=compute_dtype,
                device_map="auto",
                low_cpu_mem_usage=True,
            )
            model.eval()
            return processor, tokenizer, model, f"{model_id} ({dtype_name})"
        except Exception as exc:
            print(
                f"[fw:llm] Native load of {model_id} failed ({exc!r}); trying 4-bit NF4...",
                flush=True,
            )
            clear_cuda()

    # 2. Load in 4-bit NF4 (fits Gemma 4 12B cleanly in ~7-8 GiB on both T4 16 GiB and L4 24 GiB).
    _ensure_python_packages(["bitsandbytes"], config)
    from transformers import BitsAndBytesConfig

    print(
        f"[fw:llm] Loading {model_id} from {source} (4-bit NF4/{dtype_name}, VRAM={vram_gib:.1f} GiB)...",
        flush=True,
    )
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
        low_cpu_mem_usage=True,
    )
    model.eval()
    return processor, tokenizer, model, f"{model_id} (4-bit)"


GGUF_PRESETS = {
    "google/gemma-4-12b-it": ("unsloth/gemma-4-12b-it-GGUF", "gemma-4-12b-it-Q4_K_M.gguf"),
    "google/gemma-4-e4b-it": ("unsloth/gemma-4-E4B-it-GGUF", "gemma-4-E4B-it-Q4_K_M.gguf"),
    "qwen/qwen2.5-7b-instruct": (
        "bartowski/Qwen2.5-7B-Instruct-GGUF",
        "Qwen2.5-7B-Instruct-Q4_K_M.gguf",
    ),
}
LLAMA_SERVER_PORT = 18080
LLAMA_SERVER_URL = f"http://127.0.0.1:{LLAMA_SERVER_PORT}"
_LOCAL_HTTP_OPENER = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def _cuda_arch_info():
    try:
        import torch

        if torch.cuda.is_available():
            major, minor = torch.cuda.get_device_capability(0)
            vram_gib = torch.cuda.get_device_properties(0).total_memory / (1024**3)
            return major, minor, vram_gib
    except Exception:
        pass
    return 7, 5, 16.0


def resolve_gguf_spec(model_id: str, config):
    req_model = str(config.get("llmModel") or "").strip().lower()
    cfg_repo = str(config.get("llmGgufRepo") or "").strip()
    cfg_file = str(config.get("llmGgufFile") or "").strip()
    if cfg_repo and cfg_file and model_id.strip().lower() == req_model:
        return cfg_repo, cfg_file
    return GGUF_PRESETS.get(model_id.strip().lower())


def resolve_gguf_model(model_id: str, config):
    spec = resolve_gguf_spec(model_id, config)
    if not spec:
        return None
    repo_id, filename = spec
    local_dir = Path("/tmp/fw_gguf")
    local_dir.mkdir(parents=True, exist_ok=True)
    local_path = local_dir / filename
    if local_path.is_file() and local_path.stat().st_size > 100 * 1024 * 1024:
        print(f"[fw:llm] Using local GGUF at {local_path}", flush=True)
        return str(local_path)

    drive_dir = get_drive_dir(config)
    if drive_dir is not None:
        drive_path = drive_dir / "gguf" / filename
        if drive_path.is_file() and drive_path.stat().st_size > 100 * 1024 * 1024:
            print(f"[fw:llm] Using Drive-cached GGUF at {drive_path}", flush=True)
            return str(drive_path)

    from huggingface_hub import hf_hub_download

    print(f"[fw:llm] Downloading GGUF {repo_id}/{filename}...", flush=True)
    downloaded = hf_hub_download(
        repo_id=repo_id,
        filename=filename,
        local_dir=str(local_dir),
        token=os.environ.get("HF_TOKEN") or None,
    )
    if drive_dir is not None:
        try:
            drive_gguf_dir = drive_dir / "gguf"
            drive_gguf_dir.mkdir(parents=True, exist_ok=True)
            dst = drive_gguf_dir / filename
            if not (dst.is_file() and dst.stat().st_size > 100 * 1024 * 1024):
                part = drive_gguf_dir / (filename + ".part")
                print(f"[fw:llm] Caching GGUF to Drive: {dst}...", flush=True)
                shutil.copyfile(downloaded, part)
                os.replace(part, dst)
        except Exception as exc:
            print(f"[fw:llm] Drive GGUF cache skipped ({exc!r}).", flush=True)
    return str(downloaded)


def _detect_cuda_major() -> str:
    # Prefer the CUDA 12.8 build by default because Colab's driver (e.g. CUDA 13.0)
    # is forward-compatible with CUDA 12.8 binaries, whereas llama.cpp CUDA 13.5
    # binaries silently report zero CUDA devices on CUDA 13.0 drivers.
    return "12"


def _llama_has_cuda_device(bin_path: Path, env: dict) -> bool:
    try:
        r = subprocess.run(
            [str(bin_path), "--list-devices"],
            env=env,
            capture_output=True,
            text=True,
            timeout=20,
        )
    except Exception:
        return False
    out = f"{r.stdout or ''}\n{r.stderr or ''}".strip()
    return r.returncode == 0 and "cuda" in out.lower() and "(none)" not in out.lower()


def _find_llama_server_bin(root: Path):
    for p in sorted(root.rglob("llama-server")):
        if p.is_file():
            try:
                p.chmod(p.stat().st_mode | 0o755)
            except Exception:
                pass
            return p
    return None


def _llama_env(bin_path: Path) -> dict:
    import glob
    import site

    env = os.environ.copy()
    dirs = [str(bin_path.parent)]
    for root in [*site.getsitepackages(), site.getusersitepackages()]:
        dirs.extend(glob.glob(os.path.join(root, "nvidia", "*", "lib")))
    dirs.extend(glob.glob("/usr/local/cuda-12*/targets/*/lib"))
    dirs.extend(glob.glob("/usr/local/cuda-13*/targets/*/lib"))
    dirs.append("/usr/local/cuda/lib64")
    existing = [d for d in dirs if os.path.isdir(d)]
    cur = env.get("LD_LIBRARY_PATH", "")
    parts = [p for p in cur.split(":") if p]
    for d in reversed(existing):
        if d not in parts:
            parts.insert(0, d)
    env["LD_LIBRARY_PATH"] = ":".join(parts)
    return env


def _safe_extract_tar(archive: Path, dst: Path):
    dst.mkdir(parents=True, exist_ok=True)
    dst_resolved = dst.resolve()
    with tarfile.open(archive, "r:*") as tf:
        for member in tf.getmembers():
            target = (dst / member.name).resolve()
            if target != dst_resolved and dst_resolved not in target.parents:
                continue
            if member.islnk() or member.issym():
                try:
                    tf.extract(member, path=dst)
                except Exception:
                    pass
                continue
            tf.extract(member, path=dst)


def _download_file(url: str, dst: Path):
    dst.parent.mkdir(parents=True, exist_ok=True)
    part = dst.with_suffix(dst.suffix + ".part")
    req = urllib.request.Request(url, headers={"User-Agent": "speeto/1.0"})
    with urllib.request.urlopen(req, timeout=180) as resp, open(part, "wb") as out:
        shutil.copyfileobj(resp, out)
    os.replace(part, dst)


def _fetch_llama_release_assets(cuda_major: str):
    req = urllib.request.Request(
        "https://api.github.com/repos/ggml-org/llama.cpp/releases?per_page=8",
        headers={"User-Agent": "speeto/1.0"},
    )
    with urllib.request.urlopen(req, timeout=30) as resp:
        releases = json.loads(resp.read().decode("utf-8"))
    majors = [cuda_major] + (["12"] if cuda_major != "12" else [])
    for major in majors:
        for rel in releases:
            assets = rel.get("assets") or []
            bin_asset = None
            cudart_asset = None
            for a in assets:
                name = str(a.get("name") or "")
                low = name.lower()
                if f"bin-ubuntu-cuda-{major}." in low and low.endswith("-x64.tar.gz"):
                    if low.startswith("llama-"):
                        bin_asset = a
                    elif low.startswith("cudart-llama-"):
                        cudart_asset = a
            if bin_asset is not None:
                return major, bin_asset, cudart_asset
    raise RuntimeError(f"No prebuilt llama.cpp CUDA {cuda_major} Linux x64 asset found.")


def ensure_llama_server(config):
    install_root = Path("/tmp/fw_llama")
    dl_dir = Path("/tmp/fw_llama_dl")
    dl_dir.mkdir(parents=True, exist_ok=True)
    cuda_major = _detect_cuda_major()
    drive_dir = get_drive_dir(config)
    drive_bin_dir = (drive_dir / "bin" / "llama-cpp") if drive_dir is not None else None

    bin_path = _find_llama_server_bin(install_root) if install_root.is_dir() else None
    if bin_path is not None:
        env = _llama_env(bin_path)
        chk = subprocess.run([str(bin_path), "--version"], env=env, capture_output=True, text=True)
        if chk.returncode == 0 and _llama_has_cuda_device(bin_path, env):
            return str(bin_path), env

    if install_root.exists():
        shutil.rmtree(install_root, ignore_errors=True)
    install_root.mkdir(parents=True, exist_ok=True)

    cached_bin_tar = None
    cached_cudart_tar = None
    if drive_bin_dir is not None and drive_bin_dir.is_dir():
        cand = drive_bin_dir / f"llama-ubuntu-cuda-{cuda_major}-x64.tar.gz"
        if cand.is_file() and cand.stat().st_size > 20 * 1024 * 1024:
            cached_bin_tar = cand
            cr = drive_bin_dir / f"cudart-llama-ubuntu-cuda-{cuda_major}-x64.tar.gz"
            if cr.is_file() and cr.stat().st_size > 20 * 1024 * 1024:
                cached_cudart_tar = cr

    release_cudart = None
    if cached_bin_tar is not None:
        print(f"[fw:llm] Unpacking cached llama.cpp from Drive: {cached_bin_tar}", flush=True)
        _safe_extract_tar(cached_bin_tar, install_root)
        if cached_cudart_tar is not None:
            _safe_extract_tar(cached_cudart_tar, install_root)
    else:
        matched_major, bin_asset, release_cudart = _fetch_llama_release_assets(cuda_major)
        cuda_major = matched_major
        bin_tar = dl_dir / bin_asset["name"]
        print(f"[fw:llm] Downloading {bin_asset['name']}...", flush=True)
        _download_file(bin_asset["browser_download_url"], bin_tar)
        _safe_extract_tar(bin_tar, install_root)
        if drive_bin_dir is not None:
            try:
                drive_bin_dir.mkdir(parents=True, exist_ok=True)
                dst = drive_bin_dir / f"llama-ubuntu-cuda-{cuda_major}-x64.tar.gz"
                part = dst.with_suffix(".tar.gz.part")
                shutil.copyfile(bin_tar, part)
                os.replace(part, dst)
            except Exception as exc:
                print(f"[fw:llm] Drive llama.cpp cache skipped ({exc!r}).", flush=True)

    bin_path = _find_llama_server_bin(install_root)
    if bin_path is None:
        raise RuntimeError("llama-server binary not found after extracting archive.")
    env = _llama_env(bin_path)
    chk = subprocess.run([str(bin_path), "--version"], env=env, capture_output=True, text=True)
    if chk.returncode != 0:
        err_text = (chk.stderr or chk.stdout or "").strip()
        if any(k in err_text for k in ("libcudart", "libcublas", "cannot open shared object")):
            if release_cudart is None:
                _, _, release_cudart = _fetch_llama_release_assets(cuda_major)
            if release_cudart is not None:
                cr_tar = dl_dir / release_cudart["name"]
                print(f"[fw:llm] Downloading CUDA runtime {release_cudart['name']}...", flush=True)
                _download_file(release_cudart["browser_download_url"], cr_tar)
                cr_extract = dl_dir / "cudart_extract"
                if cr_extract.exists():
                    shutil.rmtree(cr_extract, ignore_errors=True)
                _safe_extract_tar(cr_tar, cr_extract)
                for so in cr_extract.rglob("*.so*"):
                    if so.is_file() or so.is_symlink():
                        dst_so = bin_path.parent / so.name
                        if dst_so.exists() or dst_so.is_symlink():
                            dst_so.unlink()
                        shutil.move(str(so), str(dst_so))
                if drive_bin_dir is not None:
                    try:
                        drive_bin_dir.mkdir(parents=True, exist_ok=True)
                        dst = drive_bin_dir / f"cudart-llama-ubuntu-cuda-{cuda_major}-x64.tar.gz"
                        part = dst.with_suffix(".tar.gz.part")
                        shutil.copyfile(cr_tar, part)
                        os.replace(part, dst)
                    except Exception:
                        pass
                env = _llama_env(bin_path)
                chk = subprocess.run([str(bin_path), "--version"], env=env, capture_output=True, text=True)
        if chk.returncode != 0:
            raise RuntimeError(f"llama-server failed to start: {(chk.stderr or chk.stdout)[:400]}")
    if not _llama_has_cuda_device(bin_path, env):
        # Some CUDA 12.x images lack matching libcudart.so.12; retry once with cudart archive.
        if cached_cudart_tar is None:
            if release_cudart is None:
                _, _, release_cudart = _fetch_llama_release_assets(cuda_major)
            if release_cudart is not None:
                cr_tar = dl_dir / release_cudart["name"]
                print(
                    f"[fw:llm] Downloading CUDA runtime {release_cudart['name']} for GPU detection...",
                    flush=True,
                )
                _download_file(release_cudart["browser_download_url"], cr_tar)
                cr_extract = dl_dir / "cudart_extract"
                if cr_extract.exists():
                    shutil.rmtree(cr_extract, ignore_errors=True)
                _safe_extract_tar(cr_tar, cr_extract)
                for so in cr_extract.rglob("*.so*"):
                    if so.is_file() or so.is_symlink():
                        dst_so = bin_path.parent / so.name
                        if dst_so.exists() or dst_so.is_symlink():
                            dst_so.unlink()
                        shutil.move(str(so), str(dst_so))
                if drive_bin_dir is not None:
                    try:
                        drive_bin_dir.mkdir(parents=True, exist_ok=True)
                        dst = drive_bin_dir / f"cudart-llama-ubuntu-cuda-{cuda_major}-x64.tar.gz"
                        part = dst.with_suffix(".tar.gz.part")
                        shutil.copyfile(cr_tar, part)
                        os.replace(part, dst)
                    except Exception:
                        pass
                env = _llama_env(bin_path)
    if not _llama_has_cuda_device(bin_path, env):
        raise RuntimeError(
            "llama-server detected no CUDA GPU device; refusing CPU fallback."
        )
    return str(bin_path), env


def start_llama_server(model_id: str, config):
    gguf_path = resolve_gguf_model(model_id, config)
    if not gguf_path:
        raise RuntimeError(f"No GGUF preset configured for {model_id}.")
    bin_path, env = ensure_llama_server(config)
    log_path = Path("/tmp/fw_llama_server.log")

    major, minor, vram_gib = _cuda_arch_info()
    is_turing_or_older = major < 8
    if is_turing_or_older:
        env = dict(env)
        env.setdefault("GGML_CUDA_NO_VMM", "1")
        flash_attn_mode = "off"
        ctx_size = "6144"
    else:
        flash_attn_mode = "auto"
        ctx_size = "8192"

    base_args = [
        bin_path,
        "-m",
        gguf_path,
        "--host",
        "127.0.0.1",
        "--port",
        str(LLAMA_SERVER_PORT),
        "-ngl",
        "99",
        "-c",
        ctx_size,
        "--flash-attn",
        flash_attn_mode,
        "--jinja",
        "--parallel",
        "2",
    ]
    attempts = [
        base_args + ["--no-warmup", "--reasoning-budget", "0"],
        base_args + ["--no-warmup"],
        base_args,
    ]
    startup_timeout = 180.0
    last_err = None
    for idx, args in enumerate(attempts):
        print(
            f"[fw:llm] Starting llama-server for {model_id} (Q4_K_M, sm_{major}{minor}, VRAM={vram_gib:.1f}GiB, fa={flash_attn_mode}, c={ctx_size})...",
            flush=True,
        )
        log_fh = open(log_path, "w", encoding="utf-8")
        proc = subprocess.Popen(
            args,
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=log_fh,
            stderr=subprocess.STDOUT,
            close_fds=True,
            start_new_session=True,
        )
        log_fh.close()
        started = time.time()
        deadline = started + startup_timeout
        next_ping = started + 30.0
        while time.time() < deadline:
            if proc.poll() is not None:
                tail = ""
                try:
                    tail = log_path.read_text(encoding="utf-8", errors="ignore")[-1200:]
                except Exception:
                    pass
                last_err = RuntimeError(f"llama-server exited ({proc.returncode}): {tail}")
                if idx + 1 < len(attempts) and (
                    "--reasoning-budget" in tail or "--no-warmup" in tail
                ):
                    break
                raise last_err
            try:
                with _LOCAL_HTTP_OPENER.open(f"{LLAMA_SERVER_URL}/health", timeout=2) as resp:
                    if resp.status == 200:
                        elapsed = int(time.time() - started)
                        print(
                            f"[fw:llm] llama-server READY for {model_id} (GGUF Q4_K_M, {elapsed}s).",
                            flush=True,
                        )
                        return {
                            "backend": "llama-cpp",
                            "requested": model_id,
                            "actual": f"{model_id} (GGUF Q4_K_M)",
                            "is_gemma4": is_gemma4_model(model_id),
                            "proc": proc,
                            "base_url": LLAMA_SERVER_URL,
                        }
            except Exception:
                pass
            now = time.time()
            if now >= next_ping:
                print(
                    f"[fw:llm] Waiting for llama-server... ({int(now - started)}s)",
                    flush=True,
                )
                next_ping = now + 30.0
            time.sleep(0.5)
        else:
            try:
                proc.terminate()
                proc.wait(timeout=5)
            except Exception:
                proc.kill()
            tail = ""
            try:
                tail = log_path.read_text(encoding="utf-8", errors="ignore")[-1200:]
            except Exception:
                pass
            raise RuntimeError(
                f"llama-server health check timed out after {int(startup_timeout)}s. Log tail: {tail}"
            )
    raise last_err or RuntimeError("Failed to start llama-server.")


def _llama_chat_completion(bundle, system_prompt: str, user_prompt: str, max_new_tokens: int) -> str:
    payload = {
        "model": "local",
        "messages": [
            {"role": "system", "content": system_prompt},
            {"role": "user", "content": user_prompt},
        ],
        "temperature": 0.0,
        "max_tokens": max_new_tokens,
        "chat_template_kwargs": {"enable_thinking": False},
    }
    req = urllib.request.Request(
        f"{bundle['base_url']}/v1/chat/completions",
        data=json.dumps(payload).encode("utf-8"),
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    with _LOCAL_HTTP_OPENER.open(req, timeout=300) as resp:
        data = json.loads(resp.read().decode("utf-8"))
    content = data["choices"][0]["message"]["content"]
    return strip_thought_blocks(str(content or ""))


def get_llm(config):
    profile = str(config.get("profile", "balanced")).lower()
    preferred = config.get("llmModel", DEFAULT_LLM_MODEL)
    if profile == "economy" and preferred == DEFAULT_LLM_MODEL:
        preferred = ECONOMY_LLM_MODEL

    if _FW_LLM_CACHE.get("requested") == preferred:
        if "model" in _FW_LLM_CACHE:
            return _FW_LLM_CACHE
        proc = _FW_LLM_CACHE.get("proc")
        if proc is not None and proc.poll() is None:
            return _FW_LLM_CACHE

    unload_llm()

    if os.environ.get("SPEETO_DISABLE_LLAMA_CPP") != "1":
        try:
            bundle = start_llama_server(preferred, config)
            _FW_LLM_CACHE.update(bundle)
            return _FW_LLM_CACHE
        except Exception as exc:
            print(
                f"[fw:llm] llama-server unavailable ({exc!r}); falling back to transformers...",
                flush=True,
            )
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
        print(f"[fw:llm] Failed to load {preferred} ({exc!r}); falling back to {fallback}...", flush=True)
        clear_cuda()
        processor, tokenizer, model, actual = _load_single_llm(fallback, config, vram_gib, torch)

    cjk_ids = build_cjk_token_ids(tokenizer)
    print(f"[fw:llm] Loaded {actual} (CJK suppression index: {len(cjk_ids)} tokens).", flush=True)

    _FW_LLM_CACHE.update(
        {
            "backend": "transformers",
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
    bundle = get_llm(config)
    if bundle.get("backend") == "llama-cpp":
        return _llama_chat_completion(bundle, system_prompt, user_prompt, max_new_tokens)

    import torch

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
    """Run independent (system, user) prompts in parallel (llama-server slots or left-padded GPU batch)."""
    if not prompts:
        return []
    if len(prompts) == 1:
        s, u = prompts[0]
        return [chat_text(config, s, u, max_new_tokens=max_new_tokens, block_cjk=block_cjk)]

    bundle = get_llm(config)
    if bundle.get("backend") == "llama-cpp":
        with ThreadPoolExecutor(max_workers=min(2, len(prompts))) as pool:
            futures = [
                pool.submit(_llama_chat_completion, bundle, s, u, max_new_tokens)
                for s, u in prompts
            ]
            return [f.result() for f in futures]

    import torch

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


INLINE_INDEX_RE = re.compile(r"\[\d+\]")
ANCHOR_NUM_RE = re.compile(r"\b\d+(?:[.,]\d+)?\b")
ANCHOR_ACR_RE = re.compile(r"\b[A-Z]{2,}\b")


def clean_single_line(text: str) -> str:
    text = strip_thought_blocks(text)
    text = re.sub(r"^(?:Bản dịch(?:\s+tiếng Việt)?|VI|Translation)\s*[:：]\s*", "", text, flags=re.I)
    text = re.sub(r"^\s*\[\d+\]\s*", "", text)
    text = re.sub(r"\s*\[\d+\]\s*$", "", text)
    if len(text) >= 2 and text[0] == text[-1] and text[0] in ('"', "'", "“"):
        text = text[1:-1].strip()
    return " ".join(text.split())


def _extract_anchors(text: str) -> set:
    if not text:
        return set()
    return set(ANCHOR_NUM_RE.findall(text)) | set(ANCHOR_ACR_RE.findall(text))


def _analyze_numbered_block(raw: str, count: int):
    """Parse numbered lines and return (cleaned_map, structural_issues)."""
    cleaned = strip_thought_blocks(raw or "")
    raw_items = {}
    issues = []
    current_idx = None
    line_re = re.compile(r"^\s*(?:\[(\d+)\]|(\d+)[\.\)])\s*(.+?)\s*$")
    for line in cleaned.splitlines():
        m = line_re.match(line)
        if m:
            idx = int(m.group(1) or m.group(2))
            if 1 <= idx <= count:
                if idx in raw_items and "duplicate_index" not in issues:
                    issues.append("duplicate_index")
                current_idx = idx
                raw_items[idx] = m.group(3).strip()
            else:
                if "out_of_range_index" not in issues:
                    issues.append("out_of_range_index")
                current_idx = None
        elif current_idx is not None and line.strip():
            raw_items[current_idx] = (raw_items[current_idx] + " " + line.strip()).strip()
    if any(INLINE_INDEX_RE.search(val) for val in raw_items.values()):
        issues.append("inline_marker")
    cleaned_items = {idx: clean_single_line(val) for idx, val in raw_items.items() if val.strip()}
    if len(cleaned_items) != count:
        issues.append(f"incomplete_block({len(cleaned_items)}/{count})")
    return cleaned_items, issues


def _parse_numbered_block(raw: str, count: int) -> dict:
    """Parse numbered lines like `[1] text` or `1. text` into {1..count: cleaned_line}."""
    return _analyze_numbered_block(raw, count)[0]


def _detect_block_shift(block_cues, parsed: dict) -> list:
    """Detect duplicate adjacent translations or anchor tokens shifted to neighboring cues."""
    issues = []
    n = len(block_cues)
    for j in range(n - 1):
        a_src = " ".join(block_cues[j]["text"].lower().split())
        b_src = " ".join(block_cues[j + 1]["text"].lower().split())
        a_dst = " ".join(parsed.get(j + 1, "").lower().split())
        b_dst = " ".join(parsed.get(j + 2, "").lower().split())
        if a_dst and a_dst == b_dst and a_src != b_src:
            if "duplicate_adjacent_line" not in issues:
                issues.append("duplicate_adjacent_line")
    src_anchors = [_extract_anchors(cue["text"]) for cue in block_cues]
    dst_texts = [parsed.get(j + 1, "") for j in range(n)]
    for j in range(n):
        neighbor_src = set()
        if j > 0:
            neighbor_src |= src_anchors[j - 1]
        if j + 1 < n:
            neighbor_src |= src_anchors[j + 1]
        unique_anchors = src_anchors[j] - neighbor_src
        for tok in sorted(unique_anchors):
            if tok in dst_texts[j]:
                continue
            shifted_prev = j > 0 and tok in dst_texts[j - 1]
            shifted_next = j + 1 < n and tok in dst_texts[j + 1]
            if shifted_prev or shifted_next:
                issues.append(f"anchor_shift({tok}@line{j + 1})")
    return issues


def run_translate(config):
    """Translate cues in coherent 8-cue numbered blocks with 1-to-1 self-healing retries."""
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

    vi_rule = (
        "6. For Vietnamese technical lectures, keep phrasing natural and terminology consistent across lines. "
        "Prefer established terms (e.g. 'AI agent', 'agentic AI', 'prompt', 'token', 'API', 'LLM') "
        "instead of awkward literal translations like 'AI đại lý' or 'hệ thống AI mang tính đại lý'.\n"
        if tgt_code == "vi" and not same_language
        else ""
    )
    if same_language:
        system_prompt = (
            f"You are a professional subtitle editor polishing {tgt_name} lecture captions.\n"
            "Strict rules:\n"
            "1. Output the EXACT same numbered lines `[1] ...`, `[2] ...` matching <BLOCK>. Never merge, split, or drop lines.\n"
            "2. Do NOT include <PREV_CONTEXT> or <NEXT_CONTEXT> in your output.\n"
            f"3. Write strictly in {tgt_script}. Keep exact meaning, proper nouns, numbers, and glossary terms.\n"
            "4. Output ONLY the numbered subtitle lines with no commentary or markdown."
        )
    else:
        out_rule_num = "7" if vi_rule else "6"
        system_prompt = (
            f"You are a professional translator localizing science/tech lecture subtitles from {src_name} into {tgt_name}.\n"
            "Strict rules:\n"
            "1. Translate EVERY line inside <BLOCK> 1-to-1 using the exact same `[1]`, `[2]`, ... numbering. Never merge, split, or skip any line.\n"
            "2. Do NOT translate or copy text from <PREV_CONTEXT> or <NEXT_CONTEXT> (they are read-only context).\n"
            f"3. Write strictly in {tgt_script}.\n"
            "4. Preserve proper nouns (people, companies, products, courses such as Google, Bing, Baidu, Instagram, Snapchat, "
            "Star Wars, Siri, Rihanna, Coursera, Landing AI, DeepLearning.AI).\n"
            "5. Translate numbers, units, quantifiers, and glossary terms accurately and consistently.\n"
            f"{vi_rule}"
            f"{out_rule_num}. Output ONLY the numbered `[i] translation` lines with no explanations or extra quotes."
        )

    BLOCK_SIZE = 8
    blocks = []
    for start in range(0, len(cues), BLOCK_SIZE):
        end = min(start + BLOCK_SIZE, len(cues))
        prev_ctx = cues[start - 1]["text"] if start > 0 else "(Start of lecture)"
        next_ctx = cues[end]["text"] if end < len(cues) else "(End of lecture)"
        numbered = "\n".join(f"[{j + 1}] {cues[start + j]['text']}" for j in range(end - start))
        user_prompt = (
            f"Domain: {domain} | Audience: {audience}\n"
            f"Glossary:\n{glossary}\n\n"
            f"<PREV_CONTEXT>{prev_ctx}</PREV_CONTEXT>\n"
            f"<BLOCK>\n{numbered}\n</BLOCK>\n"
            f"<NEXT_CONTEXT>{next_ctx}</NEXT_CONTEXT>\n\n"
            f"Output {end - start} numbered {tgt_name} subtitle lines for <BLOCK> only:"
        )
        blocks.append((start, end, (system_prompt, user_prompt)))

    total_cues = len(cues)
    block_group = 2
    translated_lines = [""] * total_cues
    block_retry_flags = []
    print(
        f"[fw:translate] Translating {total_cues} cues in {len(blocks)} blocks (size={BLOCK_SIZE})...",
        flush=True,
    )
    for g_off in range(0, len(blocks), block_group):
        group = blocks[g_off : g_off + block_group]
        max_len = max(end - start for start, end, _ in group)
        raw_group = chat_text_batch(
            config,
            [p for _, _, p in group],
            max_new_tokens=min(1600, 140 * max_len + 120),
            block_cjk=block_cjk,
        )
        for offset, ((start, end, _), raw_out) in enumerate(zip(group, raw_group)):
            b_idx = g_off + offset + 1
            parsed, block_issues = _analyze_numbered_block(raw_out, end - start)
            shift_issues = _detect_block_shift(cues[start:end], parsed)
            reasons = [*block_issues, *shift_issues]
            block_retry_flags.append((b_idx, start, end, reasons))
            for j in range(end - start):
                translated_lines[start + j] = parsed.get(j + 1, "")
        done = group[-1][1]
        print(f"[fw:translate] {done}/{total_cues} cues done.", flush=True)

    def has_prompt_leak(val: str) -> bool:
        low = (val or "").lower()
        return any(
            marker in low
            for marker in (
                "glossary:",
                "domain:",
                "từ điển:",
                "chủ đề:",
                "<block>",
                "<prev_context>",
                "<next_context>",
                "<current>",
                "<prev>",
                "<next>",
                "for <block> only",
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

    retry_indices_set = set()
    for b_idx, start, end, block_reasons in block_retry_flags:
        bad_in_block = []
        for i in range(start, end):
            cue = cues[i]
            translated = translated_lines[i]
            bad_script = (not allow_cjk) and has_cjk(translated)
            if (
                not translated
                or bad_script
                or has_prompt_leak(translated)
                or bad_length_ratio(cue["text"], translated)
                or bool(INLINE_INDEX_RE.search(translated))
            ):
                bad_in_block.append(i)
        if block_reasons or len(bad_in_block) >= 2:
            reasons = list(block_reasons)
            if not reasons and len(bad_in_block) >= 2:
                reasons.append(f"{len(bad_in_block)}_bad_cues")
            print(
                f"[fw:translate] Block {b_idx} (cues {start + 1}..{end}) flagged ({', '.join(reasons)}); retrying all {end - start} cues 1-to-1.",
                flush=True,
            )
            retry_indices_set.update(range(start, end))
        else:
            retry_indices_set.update(bad_in_block)
    retry_indices = sorted(retry_indices_set)

    if retry_indices:
        print(
            f"[fw:translate] Retrying {len(retry_indices)} cue(s) individually...",
            flush=True,
        )
        glossary_note = f"Glossary: {glossary}\n" if glossary != "(None)" else ""
        retry_sys = (
            f"You are a precise {src_name}-to-{tgt_name} subtitle translator. "
            "Output ONLY the translated subtitle sentence and nothing else."
        )
        retry_prompts = [
            (
                retry_sys,
                f"{glossary_note}"
                f"Translate ONLY the following {src_name} subtitle into natural {tgt_name} "
                f"({tgt_script}; output ONLY the translated line with no labels or explanations):\n\n"
                f"{cues[idx]['text']}",
            )
            for idx in retry_indices
        ]
        for off in range(0, len(retry_prompts), 2):
            sub_raw = chat_text_batch(
                config,
                retry_prompts[off : off + 2],
                max_new_tokens=280,
                block_cjk=block_cjk,
            )
            for idx, r_out in zip(retry_indices[off : off + 2], sub_raw):
                retry = clean_single_line(r_out)
                retry_bad_script = (not allow_cjk) and has_cjk(retry)
                if (
                    retry
                    and not retry_bad_script
                    and not has_prompt_leak(retry)
                    and not INLINE_INDEX_RE.search(retry)
                ):
                    translated_lines[idx] = retry
                elif (not allow_cjk) and has_cjk(translated_lines[idx]):
                    translated_lines[idx] = CJK_RE.sub("", translated_lines[idx]).strip()

    segments = [
        {
            "id": f"seg-{i + 1}",
            "startMs": cue["startMs"],
            "endMs": cue["endMs"],
            "source": cue["text"],
            "translation": translated_lines[i] or cue["text"],
        }
        for i, cue in enumerate(cues)
    ]

    print(
        f"[fw:translate] Translated {len(segments)} segments ({src_name} -> {tgt_name}, block-aligned).",
        flush=True,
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

    # 2. Semantic LLM QA pass (chunked windows so long lectures never overflow context).
    window_size = 20
    all_windows = [
        segments[i : i + window_size] for i in range(0, len(segments), window_size)
    ]
    if len(all_windows) > 3:
        windows = [all_windows[0], all_windows[len(all_windows) // 2], all_windows[-1]]
    else:
        windows = all_windows
    print(
        f"[fw:qa] Running semantic QA across {len(windows)} window(s) (of {len(segments)} segments)...",
        flush=True,
    )
    system_prompt = (
        f"You are a translation QA editor reviewing a {src_name} -> {tgt_name} lecture localization. "
        f"Write the finding titles and details strictly in {tgt_script}. "
        "Review the segments and identify 1 to 3 most important issues for a human reviewer:\n"
        "- Suspected ASR mishearings or wrong proper nouns\n"
        "- Wrong numbers, units, or quantifiers\n"
        "- Nuance or terminology drift.\n"
        "Return ONLY a valid JSON array."
    )
    valid_ids = {s["id"] for s in segments}
    for w_idx, window in enumerate(windows, 1):
        compact = [
            {"id": s["id"], "source": s["source"], "translation": s["translation"]}
            for s in window
        ]
        user_prompt = (
            f"Domain: {domain}\n"
            f"Glossary:\n{glossary_raw or '(None)'}\n\n"
            f"Return a JSON array (1 to 3 items) in {tgt_name}:\n"
            '[{"segmentId": "seg-1", "title": "Short title", '
            '"detail": "Actionable reviewer note", "level": "warning" or "info"}]\n\n'
            f"Segments:\n{json.dumps(compact, ensure_ascii=False, indent=2)}"
        )
        try:
            items = chat_json(
                config,
                system_prompt,
                user_prompt,
                max_new_tokens=768,
                block_cjk=block_cjk,
            )
            if isinstance(items, dict) and "findings" in items:
                items = items["findings"]
            if isinstance(items, list):
                for item in items[:3]:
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
            print(
                f"[fw:qa] Semantic QA window {w_idx} error ({exc}); keeping other findings.",
                flush=True,
            )

    if not findings and segments:
        add_finding(
            segments[0]["id"],
            "Verify opening tone",
            f"Check opening terminology and tone in {tgt_name}.",
            "info",
        )

    findings = findings[:6]
    print(f"[fw:qa] Produced {len(findings)} QA findings.", flush=True)
    save_json(QA_PATH, {"findings": findings})
    sync_checkpoint_to_drive(config, QA_PATH)


def run_rewrite(config):
    """Rewrite subtitle translations into smooth target-language lecture narration + key concept additions."""
    data = load_json(TRANSLATE_PATH)
    segments = data["segments"]
    if not config.get("rewriteEnabled", False):
        enriched = [
            {
                "id": seg["id"],
                "startMs": seg["startMs"],
                "endMs": seg["endMs"],
                "source": seg["source"],
                "translation": seg["translation"],
                "rewrite": seg["translation"],
                "addition": None,
                "editedTranslation": None,
                "reviewed": False,
            }
            for seg in segments
        ]
        print(
            "[fw:rewrite] Skipped (rewriteEnabled=false); reusing translations.",
            flush=True,
        )
        save_json(REWRITE_PATH, {"segments": enriched})
        sync_checkpoint_to_drive(config, REWRITE_PATH)
        return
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
    total_segs = len(segments)
    print(
        f"[fw:rewrite] Rewriting {total_segs} segments in batches of {batch_size}...",
        flush=True,
    )
    for offset in range(0, total_segs, batch_size):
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
    unload_llm()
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

    print(f"[fw:tts] Initializing Vieneu TTS for {len(segments)} cues...", flush=True)
    tts = Vieneu()
    total = duration_ms * DUB_SAMPLE_RATE // 1000
    timeline = np.zeros(total, dtype=np.float32)
    voiced = 0
    clip_path = WORK_DIR / "_tts_clip.wav"
    for idx, seg in enumerate(segments, 1):
        text = (seg.get("translation") or "").strip()
        start_ms = int(seg.get("startMs", 0))
        end_ms = int(seg.get("endMs", start_ms))
        if not text or end_ms <= start_ms:
            continue
        start = start_ms * DUB_SAMPLE_RATE // 1000
        slot = max((end_ms - start_ms) * DUB_SAMPLE_RATE // 1000, 1)
        inferred = tts.infer(text)
        if isinstance(inferred, tuple) and len(inferred) == 2:
            clip, rate = inferred
        elif isinstance(inferred, np.ndarray):
            clip = inferred
            rate = int(getattr(tts, "sample_rate", DUB_SAMPLE_RATE))
        else:
            tts.save(inferred, str(clip_path))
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
        if voiced % 15 == 0 or idx == len(segments):
            print(f"[fw:tts] {voiced}/{len(segments)} cues synthesized...", flush=True)
    peak = float(np.max(np.abs(timeline))) if voiced else 0.0
    if peak > 0.89:
        timeline = (timeline * (0.89 / peak)).astype(np.float32)
    import wave

    with wave.open(str(DUB_PATH), "wb") as wav:
        wav.setnchannels(1)
        wav.setsampwidth(2)
        wav.setframerate(DUB_SAMPLE_RATE)
        wav.writeframes((np.clip(timeline, -1.0, 1.0) * 32767).astype(np.int16).tobytes())
    print(f"[fw:tts] Dubbed {voiced}/{len(segments)} segments to {DUB_PATH.name}.", flush=True)
    sync_checkpoint_to_drive(config, DUB_PATH)


def _ensure_python_packages(pkgs, config):
    import importlib.util
    import sys

    missing = [p for p in pkgs if importlib.util.find_spec(p.split("==")[0].split(">=")[0]) is None]
    if not missing:
        return
    drive_dir = get_drive_dir(config)
    wheels_dir = (drive_dir / "wheels") if drive_dir is not None else None
    cmd_base = (
        ["uv", "pip", "install", "--system"]
        if shutil.which("uv")
        else [sys.executable, "-m", "pip", "install", "-q"]
    )
    if wheels_dir is not None and wheels_dir.is_dir():
        cmd = [*cmd_base, "--find-links", str(wheels_dir), *missing]
    else:
        cmd = [*cmd_base, *missing]
    print(f"[fw:install] Lazy-installing {', '.join(missing)}...", flush=True)
    subprocess.run(cmd, check=True)


def _should_keep_llm_warm(config) -> bool:
    env_keep = os.environ.get("FW_KEEP_LLM_WARM")
    want_keep = (env_keep == "1") if env_keep is not None else bool(config.get("keepLlmWarm"))
    if not want_keep or config.get("dubVoice"):
        return False
    if _FW_LLM_CACHE.get("backend") != "llama-cpp":
        return False
    proc = _FW_LLM_CACHE.get("proc")
    if proc is None or proc.poll() is not None:
        return False
    _, _, vram_gib = _cuda_arch_info()
    low = str(_FW_LLM_CACHE.get("requested") or "").lower()
    is_compact = any(tag in low for tag in ("e2b", "e4b", "3b", "4b", "7b", "8b"))
    return (is_compact and vram_gib >= 13.5) or vram_gib >= 20.0


def run_finalize(config):
    qa_data = load_json(QA_PATH)
    asr_data = load_json(ASR_PATH)
    trans_data = load_json(TRANSLATE_PATH)
    if REWRITE_PATH.is_file():
        segments = load_json(REWRITE_PATH)["segments"]
    else:
        segments = [
            {
                "id": seg["id"],
                "startMs": seg["startMs"],
                "endMs": seg["endMs"],
                "source": seg["source"],
                "translation": seg["translation"],
                "rewrite": seg["translation"],
                "addition": None,
                "editedTranslation": None,
                "reviewed": False,
            }
            for seg in trans_data.get("segments", [])
        ]
    result = {
        "asrBackend": asr_data.get("backend", ""),
        "llmBackend": trans_data.get("llm", ""),
        "segments": segments,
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
    if _should_keep_llm_warm(config):
        print("[fw:finalize] Keeping llama-server warm for next batch item.", flush=True)
    else:
        unload_llm()
    print(
        f"[fw:finalize] Saved result.json ({len(result['segments'])} segments, "
        f"{len(result['findings'])} findings).",
        flush=True,
    )


def main():
    config = load_json(CONFIG_PATH)
    bootstrap_env(config)
    print(f"[fw:stage] Entering {STAGE}...", flush=True)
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
    print(f"[fw:done:{STAGE}]", flush=True)


if __name__ == "__main__":
    main()
