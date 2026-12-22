"""Dán cả file vào một ô code trên Colab. Chạy seed, rồi chạy verify trên runtime mới."""

import hashlib
import json
import re
from pathlib import Path
from time import perf_counter
from uuid import uuid4

from google.colab import drive, userdata


MODE = "seed"  # Runtime mới: đổi thành "verify".
MODEL_ID = "HuggingFaceTB/SmolLM2-135M-Instruct"
USE_HF_TOKEN = False  # Model cần quyền truy cập: thêm HF_TOKEN vào Colab Secrets.

DRIVE_MOUNT = Path("/content/drive")
TEST_ROOT = DRIVE_MOUNT / "MyDrive" / "Framewise-cache-test"
RUNTIME_MARKERS = Path("/content/framewise-cache-test")
MODEL_SUFFIXES = {".json", ".safetensors", ".model", ".txt", ".tiktoken", ".jinja"}


def file_digest(path):
    if not path.is_file() or path.is_symlink():
        raise RuntimeError(f"Thiếu tệp model trên Drive hoặc tệp là symlink: {path}")
    with path.open("rb") as handle:
        return hashlib.file_digest(handle, "sha256").hexdigest()


def seed_cache(model_dir):
    from huggingface_hub import HfApi, snapshot_download

    token = userdata.get("HF_TOKEN") if USE_HF_TOKEN else False
    info = HfApi().model_info(MODEL_ID, token=token)
    files = sorted(
        entry.rfilename
        for entry in info.siblings
        if "/" not in entry.rfilename and Path(entry.rfilename).suffix in MODEL_SUFFIXES
    )
    if "config.json" not in files or not any(name.endswith(".safetensors") for name in files):
        raise RuntimeError(f"{MODEL_ID} cần có config.json và trọng số safetensors ở thư mục gốc.")

    snapshot = model_dir / info.sha
    snapshot_download(
        MODEL_ID, revision=info.sha, local_dir=snapshot, allow_patterns=files, token=token
    )
    digests = {name: file_digest(snapshot / name) for name in files}

    run_id = uuid4().hex
    RUNTIME_MARKERS.mkdir(parents=True, exist_ok=True)
    (RUNTIME_MARKERS / run_id).touch()
    temporary_manifest = model_dir / f".manifest-{run_id}.json"
    temporary_manifest.write_text(
        json.dumps({"revision": info.sha, "run_id": run_id, "sha256": digests}, indent=2),
        encoding="utf-8",
    )
    temporary_manifest.replace(model_dir / "manifest.json")
    return snapshot, files


def verify_cache(model_dir):
    manifest_path = model_dir / "manifest.json"
    if not manifest_path.is_file():
        raise RuntimeError(f"Chưa có manifest cho {MODEL_ID}. Hãy chạy MODE = 'seed' trước.")
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    if (RUNTIME_MARKERS / manifest["run_id"]).exists():
        raise RuntimeError("Hãy chọn Runtime > Disconnect and delete runtime rồi kết nối lại.")

    snapshot = model_dir / manifest["revision"]
    for name, expected_digest in manifest["sha256"].items():
        if file_digest(snapshot / name) != expected_digest:
            raise RuntimeError(f"SHA-256 không khớp: {snapshot / name}")
    return snapshot, manifest["sha256"]


def main():
    if MODE not in {"seed", "verify"}:
        raise ValueError("MODE phải là 'seed' hoặc 'verify'.")
    if not re.fullmatch(r"[A-Za-z0-9][\w.-]*/[A-Za-z0-9][\w.-]*", MODEL_ID):
        raise ValueError("MODEL_ID phải có dạng tổ chức/tên-model.")

    drive.mount(str(DRIVE_MOUNT))
    model_dir = TEST_ROOT / "models" / MODEL_ID
    started = perf_counter()
    if MODE == "seed":
        snapshot, files = seed_cache(model_dir)
    else:
        snapshot, files = verify_cache(model_dir)
    size_mb = sum((snapshot / name).stat().st_size for name in files) / 1_000_000
    elapsed = perf_counter() - started
    if MODE == "seed":
        drive.flush_and_unmount()
        print("SEED OK. Tạo runtime mới, đổi MODE thành 'verify' và chạy lại.")
    else:
        print("PASS. Toàn bộ tệp trong manifest khớp SHA-256 khi đọc từ Google Drive.")
    print(f"{len(files)} tệp | {size_mb:.1f} MB | {elapsed:.1f} giây | {snapshot}")


if __name__ == "__main__":
    main()
