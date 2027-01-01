# Speeto CLI

Speeto provides a headless, AI-agent-friendly CLI in two ways:

1. **Unified binary (`speeto`)** — Running `speeto` with no arguments opens the desktop GUI; passing any argument runs the CLI directly without initializing Iced, Wayland, GTK, or GStreamer.
2. **Pure-core binary (`speeto-cli`)** — Built from `localizer-core` alone (no desktop/GTK/GStreamer dependencies required):
   ```sh
   make release-cli
   ./target/release/speeto-cli --help
   ```

## Global Flags

| Flag | Description |
| --- | --- |
| `--json` | Emit `{"ok":true,"data":...}` or `{"ok":false,"error":{"code":...,"message":...,"hint":...}}` on stdout |
| `--jsonl` | Stream newline-delimited JSON progress events during `run`, `batch run`, `export video`, `export batch-video`, and `localize` |
| `--data-dir <path>` | Override workspace directory (env: `SPEETO_DATA_DIR`; default: OS local app data `app.speeto.localizer`) |
| `--provider <auto\|colab\|mock>` | Choose inference provider (`auto` default, `colab` requires Colab CLI, `mock` runs locally at 0 CU) |
| `--drive-auth <auto\|prompt\|skip>` | Google Drive OAuth mode for Colab runs (`auto` prompts only when stdin is a TTY; `prompt` always prompts via stdin/JSONL; `skip` skips Drive mount and falls back to Hugging Face) |
| `--no-browser` | Do not auto-open the system browser when prompting for Google Drive OAuth |
| `-h`, `--help` | Show help (also supports `speeto help <topic>`) |
| `-V`, `--version` | Show version |

## Google Drive OAuth in CLI / Agent Runs

When running on Google Colab GPU with Drive caching enabled:

- `--drive-auth auto` (default): enables interactive OAuth confirmation when stdin is a TTY; skips Drive mount and falls back to Hugging Face in non-interactive pipelines.
- `--drive-auth prompt`: emits a `drive_auth_required` JSONL event (or prints the URL to stderr) containing `session` and `url`, optionally opens the browser (disable with `--no-browser`), and waits for one line on stdin:
  - Press **Enter** (or send `\n` / `ok\n`) to confirm and continue mounting Google Drive (`drive_auth_resolved` with `decision: "continue"`).
  - Type **`skip`** / **`cancel`** / **`n`** (or send EOF) to skip Drive mount (`drive_auth_resolved` with `decision: "cancel"`).
- `--drive-auth skip`: never prompt for Drive OAuth.

## AI Agent Discovery

- `speeto schema --json` — Complete JSON catalog of commands, flags, accepted enums, exit codes, and examples.
- `speeto skill` — Ready-to-use `SKILL.md` describing workflows, concurrency rules, and JSON formats.

## Exit Codes

- `0` — Success
- `1` — Runtime error
- `2` — CLI usage error (`USAGE`)
- `3` — Resource not found (`NOT_FOUND`)
- `4` — Unavailable or workspace locked (`UNAVAILABLE` / `INSTANCE_LOCKED`)

## Concurrency with the Desktop App

Read-only commands (`status`, `tools`, `prefs get`, `jobs list|get`, `segments list`, `findings`, `export text|video|batch-video`, `glossary list|get`, `youtube probe`) open SQLite in read-only mode without acquiring `instance.lock`, so they work safely even while the Speeto GUI is running.

Write commands acquire `instance.lock` to prevent corrupting active jobs or Colab sessions. If the desktop app is open, they exit with code `4` and `error.code == "INSTANCE_LOCKED"`. Close the GUI or pass `--data-dir <path>` for an isolated workspace.

## Common Workflows

### One-shot end-to-end localization
```sh
speeto localize ./lecture.mp4 --out-dir ./out \
  --source-lang en --target-lang vi \
  --formats srt,vtt,md --burn-mp4 \
  --pad-pct 15 --font-size 20 --max-line 42 \
  --consent --jsonl
```

### Agent QA review & batch segment editing
```sh
speeto jobs list --status review --json
speeto findings <job-id> --open-only --json
speeto segments batch-edit <job-id> --file - --json <<'EOF'
[
  {"segmentId": "seg-1", "text": "Bản dịch đã sửa", "reviewed": true}
]
EOF
speeto action <job-id> approve --json
```

### Batch export MP4 with shared subtitle style
```sh
speeto export batch-video --all-ready --out-dir ./exports --pad-pct 15 --font-size 20 --max-line 42 --jsonl
```
