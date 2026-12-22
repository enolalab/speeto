# Speeto

Speeto is a desktop app for localizing recorded lectures. Turn video or audio into synchronized subtitles, review translations alongside the original recording, and export a rewritten narration script. The app runs on Rust and Iced, plays media with GStreamer, and can run transcription and translation on a Google Colab GPU.

![Speeto review workspace with the sample lecture, Vietnamese subtitles, and quality findings](docs/screenshots/review.png)

## What you can do

- **Import recordings.** Open local video and audio files or import YouTube videos and playlists with `yt-dlp`. Use embedded subtitles, attach an SRT or WebVTT file, or transcribe the audio.
- **Localize a lecture.** Choose the source and target languages, set the topic and audience, and add a project glossary. Process one recording or queue several with shared settings.
- **Review in context.** Jump from a quality finding to the corresponding point in the video. Compare the transcript, translation, and rewritten narration, then edit the translated text and mark issues as reviewed.
- **Export the results.** Preview and save SubRip (SRT), WebVTT, Markdown, JSON, or a plain-text narration script. Tick **Lồng giọng đọc** in Lecture setup to dub the translation with a preset voice on the Colab GPU (Vietnamese/English targets); the exported MP4 then replaces the original audio with the dubbed track.

## Quick start

### Linux (Debian or Ubuntu)

Install stable Rust and use an X11 or Wayland desktop with a graphics driver that supports WGPU. From the repository root, run:

```sh
make deps       # Install GTK 3, GStreamer, and FFmpeg once
make run-mock   # Open Speeto in simulation mode (0 compute units)
```

A fresh workspace opens **The Gravity of Orbits**, a sample project with a playable video and preloaded translations. It lets you try playback, review, and export before setting up a GPU. To start in the default processing mode, use `make run` or `cargo run --locked -p speeto`.

### Windows

1. Install stable Rust with the MSVC toolchain, Microsoft C++ Build Tools, and `pkg-config`.
2. Install the GStreamer MSVC x86-64 runtime, codec plugins, and development SDK. Add GStreamer's `bin` folder to `PATH` and set `PKG_CONFIG_PATH` to its `lib\pkgconfig` directory. [GStreamer downloads](https://gstreamer.freedesktop.org/download/)
3. Install FFmpeg and FFprobe in `%ProgramFiles%\FFmpeg\bin` or set their absolute paths through the environment variables below.
4. Run `cargo run --locked -p speeto`.

Use `cargo build --locked --release -p speeto` to build a release executable. The executable requires the platform's media libraries.

### Linux Packaging (no-CLI end-user install)

Build a `.deb` package or an AppImage directory on Linux:

```sh
make package-deb        # Outputs dist/speeto_<version>_<arch>.deb
make package-appimage   # Outputs dist/Speeto.AppDir (and .AppImage if appimagetool is installed)
```

Install the Debian package with `sudo apt install ./dist/speeto_*.deb`. The runtime package pulls in GTK 3, GStreamer, `curl`, and `python3`; optional tools can be installed directly inside Speeto.

## In-app Setup Wizard & Tool Management

On first launch, if required tools (`ffmpeg`/`ffprobe`, `yt-dlp`, or `google-colab-cli` on Linux/macOS) are missing, Speeto opens a **Quick Setup** checklist (reopenable anytime from **Settings → Quick setup** or **Help**). You can manage everything inside **Settings** without leaving the app:

- **Media tools:** One-click static **FFmpeg / FFprobe** download (BtbN official builds, stored under `<data_dir>/bin/` with live reload and no `sudo`) and **yt-dlp** install/update.
- **Google Colab CLI & GPU:** Install or update `google-colab-cli` (`uv` or local `venv`), sign in/out via in-app OAuth modal, inspect balance/active sessions, stop orphaned sessions, and pick default GPU order / LLM preset.
- **Hugging Face Token:** Save, verify, and clear your token (`~/.config/speeto/hf_token`, mode `0600`) for gated models such as Gemma 4.
- **Google Drive Cache (`rclone`):** Auto-download `rclone`, connect/disconnect Google Drive via OAuth (`~/.config/speeto/rclone.conf`, mode `0600`), inspect quota/cached models, and warm the model & wheelhouse cache using a temporary Colab CPU session.

## Languages

The interface, input, and output each support English (EN), Vietnamese (VI), Simplified Chinese (CN), French (FR), Spanish (ES), Japanese (JP), Korean (KR), Brazilian Portuguese (BR), and Russian (RU).

Set the interface language and default language pair in **Settings**. A fresh install starts in Vietnamese. To switch to English, open **Cài đặt**, then choose **EN · English** under **Ngôn ngữ giao diện**.

Override the default pair for an individual project in **Lecture setup** or apply a pair to several projects in **Batch processing**. Choose **Auto-detect** for the input to identify the language from speech or the selected source subtitles. The output language is always explicit.

![Speeto Settings with independent interface, input, and output language controls](docs/screenshots/settings.png)

## Process, review, and export

1. Select **Import video**, drag a media file into the window, or press **Ctrl+O**. In **Lecture setup**, choose a source and target language, add a glossary, and set the processing quality and limits.
2. Prepare the recording and confirm the run. Follow the progress in **Queue**. Speeto saves completed steps locally and provides controls to pause, resume from a checkpoint, cancel, or verify that a remote session has stopped.
3. Open a project that needs review. Press **Alt+1**, **Alt+2**, or **Alt+3** to switch between the transcript, translation, and rewritten narration. Press **F11** for fullscreen playback.
4. Select **Export results** to choose a format and inspect the preview before saving.

![Export dialog showing a Vietnamese SubRip preview and the available formats](docs/screenshots/export.png)

## Processing modes

**Simulation** runs the workflow locally with sample output and uses 0 Colab compute units. Use it to try setup, queueing, review, and export.

**Google Colab CLI** runs inference on a remote GPU and can consume Colab compute units. Install the CLI with `uv tool install google-colab-cli` or `pip install google-colab-cli`, then run `colab usage` to verify that it can access your account. Speeto selects live mode at startup when it finds the executable. You can also switch modes in **Settings** while the queue is idle.

The live pipeline prepares audio, recognizes speech with Whisper large-v3-turbo, translates each cue with surrounding context, checks the translation, rewrites the narration, and saves the results. The Economy profile uses `google/gemma-4-E4B-it` for language tasks. Balanced and Expert request `google/gemma-4-12B-it` (4-bit NF4 on 16–24 GiB GPUs, native BF16 on ≥32 GiB GPUs) with hard CJK token suppression enabled for non-CJK target languages.

Speeto stores the original recording path, preferences, job state, checkpoints, edits, and extracted audio in the local workspace. Live runs send extracted audio, selected subtitle cues, and relevant project settings to the Colab runtime. Speeto requests shutdown after a run finishes or is canceled and exposes a verification action when shutdown is pending.

### Environment variables

| Variable | Purpose |
| --- | --- |
| `SPEETO_PROVIDER` | Select `mock` for simulation or `colab` for live processing when the CLI is available. |
| `SPEETO_COLAB` | Absolute path to the `colab` executable. |
| `SPEETO_COLAB_GPU` | Comma-separated GPU preference order. Defaults to `L4,T4`. |
| `SPEETO_COLAB_TIMEOUT` | Per-stage execution timeout in seconds (minimum `60`). Defaults to `420`. |
| `SPEETO_COLAB_VERBOSE` | Set to `1` to print Colab stage logs to stderr. |
| `SPEETO_LLM_MODEL` | Override the Hugging Face LLM model ID. Defaults to `google/gemma-4-12B-it`. |
| `SPEETO_ASR_MODEL` | Override the Whisper ASR model name. Defaults to `large-v3-turbo`. |
| `SPEETO_HF_TOKEN` or `HF_TOKEN` | Hugging Face access token (also auto-read from `~/.config/speeto/hf_token`). |
| `SPEETO_DRIVE_DIR` | Google Drive cache directory inside Colab when mounted. Defaults to `/content/drive/MyDrive/Speeto`. |
| `SPEETO_FFMPEG` and `SPEETO_FFPROBE` | Absolute paths to the media executables. |
| `SPEETO_YT_DLP` | Absolute path to `yt-dlp` for YouTube imports. |

### Run the live pipeline without the desktop app

```sh
make e2e MEDIA=assets/orbit-demo.webm OUT="$(mktemp -d)"
```

This command uses the real Colab GPU backend and saves all five export formats under `exports/` in the output directory. The [CLI example](crates/core/examples/colab_e2e.rs) can also use Python with PyAV when local FFmpeg and FFprobe are unavailable.

## Development

- [Desktop](crates/desktop) contains the Iced interface, GStreamer player, and native file dialogs.
- [Core](crates/core) handles media import, SQLite persistence, the job queue, processing providers, and exports.
- [Colab worker](crates/core/src/colab_worker.py) runs the GPU pipeline.

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo test --locked --workspace -- --ignored
```

The ignored tests exercise FFmpeg and GStreamer with local media. To test the core without the desktop dependencies, run `cargo test --locked -p localizer-core`. The [CI workflow](.github/workflows/verify.yml) builds and tests the desktop on Linux and Windows.

A live test on a Colab NVIDIA T4 auto-detected English speech, translated it to French, exported all five formats, and confirmed that the GPU session had stopped.
