import gc
import json
import os
import re
from pathlib import Path

WORK_DIR = Path(os.environ["FW_DIR"])
STAGE = os.environ["FW_STAGE"]

CONFIG_PATH = WORK_DIR / "config.json"
AUDIO_PATH = WORK_DIR / "audio.flac"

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

# Cache LLM across stages inside the persistent Colab Jupyter kernel.
_FW_LLM_CACHE = globals().setdefault("_FW_LLM_CACHE", {})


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
        if prev_w["word"].rstrip('\"\')]}').endswith((",", ";", ":", "—", "–")):
            score -= 0.28
        if next_w["word"].lstrip('\"\'([{').lower() in clause_starters:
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
        ends_sent = word["word"].rstrip('\"\')]}」』）》').endswith((".", "?", "!", "…", "。", "？", "！"))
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
        return

    model_name = config.get("asrModel", "large-v3-turbo")

    # 0. Prefer faster-whisper (CTranslate2 + Silero VAD + exact word timestamps) so every cue
    #    starts at the exact speech onset and displays 1 (or at most 2 short) sentences per screen.
    try:
        from faster_whisper import WhisperModel

        fw_model = model_name
        if fw_model.startswith("openai/whisper-"):
            fw_model = fw_model[len("openai/whisper-") :]
        print(f"[fw:asr] Loading faster-whisper ({fw_model}) on CUDA float16 with Silero VAD...")
        model = WhisperModel(fw_model, device="cuda", compute_type="float16")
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


def get_llm(config):
    profile = str(config.get("profile", "balanced")).lower()
    preferred = config.get("llmModel", "Qwen/Qwen2.5-7B-Instruct")
    if profile == "economy" and preferred == "Qwen/Qwen2.5-7B-Instruct":
        preferred = "Qwen/Qwen2.5-3B-Instruct"

    if _FW_LLM_CACHE.get("requested") == preferred and "model" in _FW_LLM_CACHE:
        return _FW_LLM_CACHE["tokenizer"], _FW_LLM_CACHE["model"], _FW_LLM_CACHE["actual"]

    unload_llm()
    import torch
    from transformers import AutoModelForCausalLM, AutoTokenizer

    vram_gib = (
        torch.cuda.get_device_properties(0).total_memory / (1024**3)
        if torch.cuda.is_available()
        else 0.0
    )
    tokenizer = None
    model = None
    actual = None

    # Small 3B model fits easily in fp16 on any GPU; 7B fits in bf16 on >= 20 GiB GPUs (L4/A100).
    if vram_gib >= 20.0 or "3B" in preferred:
        try:
            dtype = torch.bfloat16 if vram_gib >= 20.0 else torch.float16
            dtype_name = "bf16" if dtype == torch.bfloat16 else "fp16"
            print(f"[fw:llm] Loading {preferred} (native {dtype_name}, VRAM={vram_gib:.1f} GiB)...")
            tokenizer = AutoTokenizer.from_pretrained(preferred)
            model = AutoModelForCausalLM.from_pretrained(
                preferred,
                dtype=dtype,
                device_map="auto",
            )
            actual = f"{preferred} ({dtype_name})"
        except Exception as exc:
            print(f"[fw:llm] Native load failed ({exc!r}); trying 4-bit NF4...")
            clear_cuda()

    if model is None:
        try:
            from transformers import BitsAndBytesConfig

            print(f"[fw:llm] Loading {preferred} (4-bit NF4, VRAM={vram_gib:.1f} GiB)...")
            quant = BitsAndBytesConfig(
                load_in_4bit=True,
                bnb_4bit_compute_dtype=torch.float16,
                bnb_4bit_quant_type="nf4",
                bnb_4bit_use_double_quant=True,
            )
            tokenizer = AutoTokenizer.from_pretrained(preferred)
            model = AutoModelForCausalLM.from_pretrained(
                preferred,
                quantization_config=quant,
                device_map="auto",
            )
            actual = f"{preferred} (4-bit)"
        except Exception as exc:
            fallback = "Qwen/Qwen2.5-3B-Instruct"
            print(
                f"[fw:llm] 4-bit load of {preferred} failed ({exc!r}); "
                f"falling back to {fallback} fp16..."
            )
            clear_cuda()
            tokenizer = AutoTokenizer.from_pretrained(fallback)
            model = AutoModelForCausalLM.from_pretrained(
                fallback,
                dtype=torch.float16,
                device_map="auto",
            )
            actual = f"{fallback} (fp16)"

    _FW_LLM_CACHE.update(
        {"requested": preferred, "actual": actual, "tokenizer": tokenizer, "model": model}
    )
    print(f"[fw:llm] Loaded {actual}.")
    return tokenizer, model, actual


def chat_text(config, system_prompt: str, user_prompt: str, max_new_tokens: int = 1024) -> str:
    import torch

    tokenizer, model, _ = get_llm(config)
    messages = [
        {"role": "system", "content": system_prompt},
        {"role": "user", "content": user_prompt},
    ]
    prompt_text = tokenizer.apply_chat_template(
        messages, tokenize=False, add_generation_prompt=True
    )
    inputs = tokenizer([prompt_text], return_tensors="pt").to(model.device)
    with torch.no_grad():
        generated = model.generate(
            **inputs,
            max_new_tokens=max_new_tokens,
            do_sample=False,
            pad_token_id=tokenizer.eos_token_id,
        )
    new_tokens = generated[0][inputs["input_ids"].shape[1] :]
    return tokenizer.decode(new_tokens, skip_special_tokens=True).strip()


def chat_text_batch(config, prompts, max_new_tokens: int = 320):
    """Run independent (system, user) prompts in one left-padded GPU batch (3-4x faster on T4/L4)."""
    import torch

    if not prompts:
        return []
    if len(prompts) == 1:
        s, u = prompts[0]
        return [chat_text(config, s, u, max_new_tokens=max_new_tokens)]

    tokenizer, model, _ = get_llm(config)
    orig_padding_side = tokenizer.padding_side
    tokenizer.padding_side = "left"
    if tokenizer.pad_token_id is None:
        tokenizer.pad_token_id = tokenizer.eos_token_id
    try:
        texts = [
            tokenizer.apply_chat_template(
                [{"role": "system", "content": s}, {"role": "user", "content": u}],
                tokenize=False,
                add_generation_prompt=True,
            )
            for s, u in prompts
        ]
        inputs = tokenizer(texts, return_tensors="pt", padding=True).to(model.device)
        prompt_len = inputs["input_ids"].shape[1]
        with torch.no_grad():
            generated = model.generate(
                **inputs,
                max_new_tokens=max_new_tokens,
                do_sample=False,
                pad_token_id=tokenizer.pad_token_id,
            )
        return [
            tokenizer.decode(row[prompt_len:], skip_special_tokens=True).strip()
            for row in generated
        ]
    except Exception as exc:
        print(f"[fw:llm] Batched generate failed ({exc!r}); falling back to sequential...")
        clear_cuda()
        return [chat_text(config, s, u, max_new_tokens=max_new_tokens) for s, u in prompts]
    finally:
        tokenizer.padding_side = orig_padding_side


def chat_json(config, system_prompt: str, user_prompt: str, max_new_tokens: int = 1536):
    raw = chat_text(config, system_prompt, user_prompt, max_new_tokens=max_new_tokens)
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


CJK_RE = re.compile(r"[\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff]")


def has_cjk(text: str) -> bool:
    return bool(CJK_RE.search(text or ""))


def clean_single_line(text: str) -> str:
    text = text.strip()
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
        system_prompt = (
            f"You are a professional translator localizing science/tech lecture subtitles from {src_name} into {tgt_name}.\n"
            "Strict rules:\n"
            "1. ONLY translate the exact text inside <CURRENT>...</CURRENT>. NEVER translate or pull words from <PREV> or <NEXT>, even if <CURRENT> ends mid-sentence.\n"
            f"2. Write strictly in {tgt_script}.\n"
            "3. Preserve proper nouns (people, companies, products, courses such as Google, Bing, Baidu, Instagram, Snapchat, "
            "Star Wars, Siri, Rihanna, Coursera, Landing AI, DeepLearning.AI) — do not mistranslate brand names.\n"
            "4. Translate numbers, units, and quantifiers accurately.\n"
            "5. Follow the project glossary whenever a glossary term appears.\n"
            f"6. Output ONLY the {tgt_name} translation with no labels, explanations, or extra quotes."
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
            chat_text_batch(config, prompts[offset : offset + batch_size], max_new_tokens=280)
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
                )
            )
            retry_bad_script = (not allow_cjk) and has_cjk(retry)
            if retry and not retry_bad_script and not has_prompt_leak(retry):
                translated = retry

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


def run_qa(config):
    data = load_json(TRANSLATE_PATH)
    segments = data["segments"]
    domain = config.get("domain", "General Education")
    glossary_raw = config.get("glossary", "").strip()
    glossary_pairs = parse_glossary(glossary_raw)
    src_code, _, _, src_name, _ = source_language(config, data.get("sourceLang"))
    tgt_code, _, _, tgt_name, _ = resolve_lang(data.get("targetLang") or config.get("targetLang"), "vi")
    allow_cjk = is_cjk_lang(tgt_code)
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
        f"Write the finding titles and details in {tgt_name}. "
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
        items = chat_json(config, system_prompt, user_prompt, max_new_tokens=1024)
        if isinstance(items, dict) and "findings" in items:
            items = items["findings"]
        if isinstance(items, list):
            for item in items[:4]:
                if not isinstance(item, dict):
                    continue
                seg_id = str(item.get("segmentId", ""))
                if seg_id not in valid_ids:
                    continue
                title = str(item.get("title", "Review translation")).strip()
                detail = str(item.get("detail", "")).strip()
                level = str(item.get("level", "info")).lower()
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


def run_rewrite(config):
    """Rewrite subtitle translations into smooth target-language lecture narration + key concept additions."""
    data = load_json(TRANSLATE_PATH)
    segments = data["segments"]
    domain = config.get("domain", "General Education")
    audience = config.get("audience", "Beginners")
    _, _, _, tgt_name, tgt_script = resolve_lang(data.get("targetLang") or config.get("targetLang"), "vi")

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
            items = chat_json(config, system_prompt, user_prompt, max_new_tokens=1536)
            if isinstance(items, dict) and "items" in items:
                items = items["items"]
            if isinstance(items, list):
                for entry in items:
                    if isinstance(entry, dict) and entry.get("id") and entry.get("rewrite"):
                        rw = clean_single_line(str(entry["rewrite"]))
                        add = entry.get("addition")
                        if isinstance(add, str):
                            add = clean_single_line(add) or None
                            if add and add.lower() in ("null", "none", "không có", "无", "なし", "없음"):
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


def run_finalize():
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
    unload_llm()
    print(
        f"[fw:finalize] Saved result.json ({len(result['segments'])} segments, "
        f"{len(result['findings'])} findings)."
    )


def main():
    config = load_json(CONFIG_PATH)
    if STAGE == "asr":
        run_asr(config)
    elif STAGE == "translate":
        run_translate(config)
    elif STAGE == "qa":
        run_qa(config)
    elif STAGE == "rewrite":
        run_rewrite(config)
    elif STAGE == "finalize":
        run_finalize()
    else:
        raise ValueError(f"Unknown stage: {STAGE}")
    print(f"[fw:done:{STAGE}]")


if __name__ == "__main__":
    main()
