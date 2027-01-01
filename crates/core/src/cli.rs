use crate::colab::{find_colab_binary, SwitchableProvider};
use crate::export::count_warnings;
use crate::media::Ffmpeg;
use crate::model::*;
use crate::provider::{InferenceProvider, STEPS};
use crate::{Error, Localizer};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

const APP_DATA_DIR_NAME: &str = "app.speeto.localizer";
const CLI_VERSION: &str = env!("CARGO_PKG_VERSION");

const EXIT_OK: i32 = 0;
const EXIT_ERROR: i32 = 1;
const EXIT_USAGE: i32 = 2;
const EXIT_NOT_FOUND: i32 = 3;
const EXIT_UNAVAILABLE: i32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProviderMode {
    Auto,
    Colab,
    Mock,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DriveAuthMode {
    Auto,
    Prompt,
    Skip,
}

#[derive(Clone, Debug)]
struct GlobalOpts {
    json: bool,
    jsonl: bool,
    data_dir: Option<PathBuf>,
    provider: ProviderMode,
    drive_auth: DriveAuthMode,
    no_browser: bool,
    help: bool,
    version: bool,
}

impl Default for GlobalOpts {
    fn default() -> Self {
        Self {
            json: false,
            jsonl: false,
            data_dir: None,
            provider: ProviderMode::Auto,
            drive_auth: DriveAuthMode::Auto,
            no_browser: false,
            help: false,
            version: false,
        }
    }
}

#[derive(Debug)]
struct CliError {
    exit_code: i32,
    code: &'static str,
    message: String,
    hint: Option<String>,
}

impl CliError {
    fn usage(message: impl Into<String>) -> Self {
        Self {
            exit_code: EXIT_USAGE,
            code: "USAGE",
            message: message.into(),
            hint: Some(
                "Run `speeto --help` or `speeto schema` for valid commands and flags.".into(),
            ),
        }
    }

    fn not_found(message: impl Into<String>) -> Self {
        Self {
            exit_code: EXIT_NOT_FOUND,
            code: "NOT_FOUND",
            message: message.into(),
            hint: None,
        }
    }

    fn unavailable(message: impl Into<String>, hint: Option<String>) -> Self {
        Self {
            exit_code: EXIT_UNAVAILABLE,
            code: "UNAVAILABLE",
            message: message.into(),
            hint,
        }
    }

    fn runtime(message: impl Into<String>) -> Self {
        Self {
            exit_code: EXIT_ERROR,
            code: "ERROR",
            message: message.into(),
            hint: None,
        }
    }
}

impl From<Error> for CliError {
    fn from(error: Error) -> Self {
        match error {
            Error::Unavailable(msg) if msg == "Speeto đang mở trong một phiên khác." => Self {
                exit_code: EXIT_UNAVAILABLE,
                code: "INSTANCE_LOCKED",
                message: msg.to_string(),
                hint: Some(
                    "Close the Speeto desktop app or pass --data-dir <path> for an isolated workspace."
                        .into(),
                ),
            },
            Error::Unavailable(msg) => Self::unavailable(msg, None),
            Error::Invalid(msg)
                if msg.contains("Không tìm thấy tác vụ")
                    || msg.contains("Không tìm thấy bộ từ điển")
                    || msg.contains("Không tìm thấy đoạn") =>
            {
                Self::not_found(msg)
            }
            Error::Invalid(msg) => Self::runtime(msg),
            other => Self::runtime(other.to_string()),
        }
    }
}

type CliResult<T> = std::result::Result<T, CliError>;

struct Io<'a> {
    out: &'a mut dyn Write,
    err: &'a mut dyn Write,
    opts: GlobalOpts,
}

impl Io<'_> {
    fn emit_ok(&mut self, data: Value, human: impl FnOnce() -> String) {
        if self.opts.json {
            let _ = writeln!(self.out, "{}", json!({ "ok": true, "data": data }));
        } else {
            let _ = writeln!(self.out, "{}", human());
        }
    }

    fn emit_event(&mut self, event: Value, human: impl FnOnce() -> String) {
        if self.opts.jsonl {
            let _ = writeln!(self.out, "{event}");
            let _ = self.out.flush();
        } else if !self.opts.json {
            let _ = writeln!(self.err, "{}", human());
            let _ = self.err.flush();
        }
    }

    fn emit_err(&mut self, error: &CliError) {
        if self.opts.json || self.opts.jsonl {
            let mut payload = json!({
                "ok": false,
                "error": {
                    "code": error.code,
                    "message": error.message,
                }
            });
            if let Some(hint) = &error.hint {
                payload["error"]["hint"] = json!(hint);
            }
            let _ = writeln!(self.out, "{payload}");
        } else {
            let _ = writeln!(self.err, "error [{}]: {}", error.code, error.message);
            if let Some(hint) = &error.hint {
                let _ = writeln!(self.err, "hint: {hint}");
            }
        }
    }
}

pub fn run_env() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    run_with_args(args)
}

pub fn run_with_args<I, S>(args: I) -> i32
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut out = io::stdout();
    let mut err = io::stderr();
    run_args_io(args, &mut out, &mut err)
}

pub fn run_args_io<I, S>(args: I, out: &mut dyn Write, err: &mut dyn Write) -> i32
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let raw: Vec<String> = args.into_iter().map(Into::into).collect();
    let (opts, rest) = match parse_global_opts(&raw) {
        Ok(parsed) => parsed,
        Err(error) => {
            let fallback = GlobalOpts {
                json: raw.iter().any(|a| a == "--json"),
                jsonl: raw.iter().any(|a| a == "--jsonl"),
                ..GlobalOpts::default()
            };
            let mut io = Io {
                out,
                err,
                opts: fallback,
            };
            io.emit_err(&error);
            return error.exit_code;
        }
    };
    let mut io = Io { out, err, opts };
    if io.opts.version {
        io.emit_ok(json!({ "name": "speeto", "version": CLI_VERSION }), || {
            format!("speeto {CLI_VERSION}")
        });
        return EXIT_OK;
    }
    if io.opts.help || rest.is_empty() {
        if rest.first().is_some_and(|s| s == "help") {
            let topic = rest.get(1).map(String::as_str);
            return print_help(&mut io, topic);
        }
        let topic = rest.first().map(String::as_str);
        return print_help(&mut io, topic);
    }
    match dispatch(&mut io, &rest) {
        Ok(()) => EXIT_OK,
        Err(error) => {
            io.emit_err(&error);
            error.exit_code
        }
    }
}

fn parse_global_opts(raw: &[String]) -> CliResult<(GlobalOpts, Vec<String>)> {
    let mut opts = GlobalOpts::default();
    let mut rest = Vec::new();
    let mut i = 0;
    while i < raw.len() {
        let arg = &raw[i];
        if arg == "--" {
            rest.extend_from_slice(&raw[i..]);
            break;
        }
        if arg == "--json" {
            opts.json = true;
            i += 1;
        } else if arg == "--jsonl" {
            opts.jsonl = true;
            i += 1;
        } else if arg == "-h" || arg == "--help" {
            opts.help = true;
            i += 1;
        } else if arg == "-V" || arg == "--version" {
            opts.version = true;
            i += 1;
        } else if arg == "--data-dir" {
            let val = raw
                .get(i + 1)
                .ok_or_else(|| CliError::usage("Missing value for --data-dir"))?;
            opts.data_dir = Some(PathBuf::from(val));
            i += 2;
        } else if let Some(val) = arg.strip_prefix("--data-dir=") {
            opts.data_dir = Some(PathBuf::from(val));
            i += 1;
        } else if arg == "--provider" {
            let val = raw
                .get(i + 1)
                .ok_or_else(|| CliError::usage("Missing value for --provider"))?;
            opts.provider = parse_provider_mode(val)?;
            i += 2;
        } else if let Some(val) = arg.strip_prefix("--provider=") {
            opts.provider = parse_provider_mode(val)?;
            i += 1;
        } else if arg == "--drive-auth" {
            let val = raw
                .get(i + 1)
                .ok_or_else(|| CliError::usage("Missing value for --drive-auth"))?;
            opts.drive_auth = parse_drive_auth_mode(val)?;
            i += 2;
        } else if let Some(val) = arg.strip_prefix("--drive-auth=") {
            opts.drive_auth = parse_drive_auth_mode(val)?;
            i += 1;
        } else if arg == "--no-browser" {
            opts.no_browser = true;
            i += 1;
        } else {
            rest.push(arg.clone());
            i += 1;
        }
    }
    Ok((opts, rest))
}

fn parse_provider_mode(raw: &str) -> CliResult<ProviderMode> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "auto" => Ok(ProviderMode::Auto),
        "colab" => Ok(ProviderMode::Colab),
        "mock" | "sim" | "simulation" => Ok(ProviderMode::Mock),
        other => Err(CliError::usage(format!(
            "Invalid --provider '{other}'. Expected: auto, colab, mock."
        ))),
    }
}

fn parse_drive_auth_mode(raw: &str) -> CliResult<DriveAuthMode> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "auto" => Ok(DriveAuthMode::Auto),
        "prompt" => Ok(DriveAuthMode::Prompt),
        "skip" => Ok(DriveAuthMode::Skip),
        other => Err(CliError::usage(format!(
            "Invalid --drive-auth '{other}'. Expected: auto, prompt, skip."
        ))),
    }
}

fn drive_auth_interactive(opts: &GlobalOpts) -> bool {
    match opts.drive_auth {
        DriveAuthMode::Prompt => true,
        DriveAuthMode::Skip => false,
        DriveAuthMode::Auto => io::stdin().is_terminal(),
    }
}

struct CliDriveAuthGuard;

impl Drop for CliDriveAuthGuard {
    fn drop(&mut self) {
        crate::tools::configure_interactive_drive_auth(false, true);
    }
}

fn read_drive_auth_continue(reader: &mut impl BufRead) -> (bool, &'static str) {
    let mut line = String::new();
    match reader.read_line(&mut line) {
        Ok(0) | Err(_) => (false, "eof"),
        Ok(_) => {
            let trimmed = line.trim().to_ascii_lowercase();
            if matches!(trimmed.as_str(), "skip" | "cancel" | "c" | "n" | "no" | "q") {
                (false, "skip")
            } else {
                (true, "enter")
            }
        }
    }
}

fn advance_with_drive_auth(io: &mut Io<'_>, service: &Localizer) -> CliResult<()> {
    if !drive_auth_interactive(&io.opts) || !service.health().live_provider {
        service.advance()?;
        return Ok(());
    }
    crate::tools::configure_interactive_drive_auth(true, !io.opts.no_browser);
    let _guard = CliDriveAuthGuard;
    let res = thread::scope(|s| {
        let handle = s.spawn(|| service.advance());
        let mut last_prompt: Option<(String, String)> = None;
        let mut pending_input: Option<(String, mpsc::Receiver<(bool, &'static str)>)> = None;
        while !handle.is_finished() {
            if let Some(prompt) = crate::tools::pending_drive_auth() {
                let key = (prompt.session.clone(), prompt.url.clone());
                if last_prompt.as_ref() != Some(&key) {
                    last_prompt = Some(key);
                    let human_msg = format!(
                        "Google Drive authorization required ({}):\n  {}\nOpen the link above, grant access, then press Enter to continue (or type 'skip' + Enter to skip): ",
                        prompt.session, prompt.url
                    );
                    io.emit_event(
                        json!({
                            "event": "drive_auth_required",
                            "session": prompt.session,
                            "url": prompt.url,
                            "openBrowser": !io.opts.no_browser,
                            "instructions": "Open URL to authorize Google Drive, then press Enter on stdin (or type 'skip' + Enter to skip).",
                        }),
                        || human_msg.clone(),
                    );
                    if io.opts.json && !io.opts.jsonl {
                        let _ = writeln!(io.err, "{human_msg}");
                        let _ = io.err.flush();
                    }
                    let (tx, rx) = mpsc::channel();
                    thread::spawn(move || {
                        let stdin = io::stdin();
                        let mut reader = stdin.lock();
                        let _ = tx.send(read_drive_auth_continue(&mut reader));
                    });
                    pending_input = Some((prompt.session.clone(), rx));
                }
            }
            if let Some((session, rx)) = pending_input.take() {
                match rx.try_recv() {
                    Ok((should_continue, reason)) => {
                        if crate::tools::pending_drive_auth().is_some() {
                            if should_continue {
                                let _ = crate::tools::confirm_drive_auth();
                                io.emit_event(
                                    json!({
                                        "event": "drive_auth_resolved",
                                        "session": session,
                                        "decision": "continue",
                                        "reason": reason,
                                    }),
                                    || format!("Continuing Google Drive mount ({session})..."),
                                );
                            } else {
                                let _ = crate::tools::cancel_drive_auth();
                                io.emit_event(
                                    json!({
                                        "event": "drive_auth_resolved",
                                        "session": session,
                                        "decision": "cancel",
                                        "reason": reason,
                                    }),
                                    || format!("Skipped Google Drive mount ({reason})."),
                                );
                            }
                        }
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        if crate::tools::pending_drive_auth().is_some() {
                            let _ = crate::tools::cancel_drive_auth();
                        }
                        io.emit_event(
                            json!({
                                "event": "drive_auth_resolved",
                                "session": session,
                                "decision": "cancel",
                                "reason": "eof",
                            }),
                            || "Skipped Google Drive mount (eof).".to_string(),
                        );
                    }
                    Err(mpsc::TryRecvError::Empty) => {
                        if crate::tools::pending_drive_auth().is_none() {
                            io.emit_event(
                                json!({
                                    "event": "drive_auth_resolved",
                                    "session": session,
                                    "decision": "timeout",
                                    "reason": "expired",
                                }),
                                || format!("Google Drive authorization timed out ({session})."),
                            );
                        } else {
                            pending_input = Some((session, rx));
                        }
                    }
                }
            }
            thread::sleep(Duration::from_millis(100));
        }
        handle
            .join()
            .map_err(|_| CliError::runtime("Worker thread panicked during advance."))?
            .map_err(CliError::from)
    });
    res
}

fn resolve_data_dir(opts: &GlobalOpts) -> CliResult<PathBuf> {
    if let Some(path) = &opts.data_dir {
        return Ok(path.clone());
    }
    if let Some(env_dir) = std::env::var_os("SPEETO_DATA_DIR").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(env_dir));
    }
    default_data_dir().ok_or_else(|| {
        CliError::unavailable(
            "Could not determine default Speeto data directory.",
            Some("Pass --data-dir <path> or set SPEETO_DATA_DIR.".into()),
        )
    })
}

fn default_data_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(|dir| PathBuf::from(dir).join(APP_DATA_DIR_NAME))
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(|home| {
                PathBuf::from(home)
                    .join("Library/Application Support")
                    .join(APP_DATA_DIR_NAME)
            })
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
            let path = PathBuf::from(xdg);
            if path.is_absolute() {
                return Some(path.join(APP_DATA_DIR_NAME));
            }
        }
        std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(|home| {
                PathBuf::from(home)
                    .join(".local/share")
                    .join(APP_DATA_DIR_NAME)
            })
    }
}

fn build_provider(mode: ProviderMode) -> CliResult<Box<dyn InferenceProvider>> {
    match mode {
        ProviderMode::Auto => Ok(Box::new(SwitchableProvider::detect_without_token())),
        ProviderMode::Mock => Ok(Box::new(SwitchableProvider::with_colab(None, false))),
        ProviderMode::Colab => {
            if find_colab_binary().is_none() {
                return Err(CliError::unavailable(
                    "Google Colab CLI (`colab`) is not installed.",
                    Some("Install Colab CLI in Speeto Settings or pass --provider mock.".into()),
                ));
            }
            Ok(Box::new(SwitchableProvider::detect()))
        }
    }
}

fn open_service(opts: &GlobalOpts, readonly: bool) -> CliResult<(PathBuf, Localizer)> {
    let dir = resolve_data_dir(opts)?;
    let provider = build_provider(opts.provider)?;
    let media = Box::<Ffmpeg>::default();
    let service = if readonly {
        Localizer::open_readonly(dir.clone(), media, provider)?
    } else {
        Localizer::open(dir.clone(), media, provider)?
    };
    Ok((dir, service))
}

fn print_help(io: &mut Io<'_>, topic: Option<&str>) -> i32 {
    let text = match topic {
        Some("localize") => "Usage: speeto localize <path_or_youtube_url> --out-dir <dir> [options]\n\nOne-shot import -> configure -> prepare -> run -> export pipeline.\n\nOptions:\n  --out-dir <dir>          Output directory (required)\n  --formats <list>         Comma-separated: srt,vtt,md,json,narration (default: srt)\n  --burn-mp4               Also export burned-in MP4 video\n  --title <text>           Override job title\n  --source-lang <code>     auto|en|vi|cn|fr|es|jp|kr|br|ru\n  --target-lang <code>     en|vi|cn|fr|es|jp|kr|br|ru\n  --domain <text>          Lecture domain\n  --audience <text>        Target audience\n  --profile <p>            economy|balanced|expert\n  --privacy <p>            public|internal|confidential|restricted\n  --dub on|off             Enable/disable AI voice dubbing (vi/en)\n  --rewrite on|off         Enable/disable lecture rewrite stage\n  --max-minutes <n>        Runtime limit (1..=180)\n  --max-cu <f>             CU budget limit (0..=100)\n  --glossary-id <id>       Apply saved glossary by ID\n  --glossary-file <path>   Apply glossary lines from file\n  --glossary <text>        Inline glossary entries (src => dst)\n  --subtitle <path>        Attach external SRT/VTT (local imports only)\n  --pad-pct <n>            Black bar height % for MP4 export (0..=30)\n  --font-size <n>          Subtitle font size for MP4 export (12..=36)\n  --max-line <n>           Max chars per subtitle line (16..=60)\n  --poll-ms <n>            Poll interval ms while running\n  --consent                Confirm processing consent",
        Some("export") => "Usage:\n  speeto export text <id> --format <srt|vtt|md|json|narration> [--out <path>] [--max-line <n>] [--stdout]\n  speeto export video <id> --out-dir <dir> [--pad-pct <n>] [--font-size <n>] [--max-line <n>] [--jsonl]\n  speeto export batch-video [<id>...] [--all-ready] --out-dir <dir> [--pad-pct <n>] [--font-size <n>] [--max-line <n>] [--jsonl]",
        Some("segments") => "Usage:\n  speeto segments list <id> [--warnings-only] [--unreviewed] [--limit <n>] [--offset <n>]\n  speeto segments edit <id> <segment_id> --text <text> [--reviewed true|false]\n  speeto segments batch-edit <id> --file <path_or_dash>",
        _ => "Speeto CLI — headless & AI-agent interface for Speeto Lecture Studio\n\nLaunch without arguments to open the desktop GUI.\n\nGlobal flags:\n  --json                   Structured JSON envelope on stdout\n  --jsonl                  Newline-delimited JSON progress events on stdout\n  --data-dir <path>        Override workspace dir (or SPEETO_DATA_DIR)\n  --provider <mode>        auto | colab | mock (default: auto)\n  --drive-auth <mode>      auto | prompt | skip (default: auto; prompt when stdin is TTY)\n  --no-browser             Do not auto-open browser for Drive OAuth URL\n  -h, --help               Show help\n  -V, --version            Show version\n\nCommands:\n  schema                   Machine-readable JSON catalog of commands & enums\n  skill                    Print ready-to-use SKILL.md for AI agents\n  status                   Workspace health, prefs, and job counts (read-only)\n  tools                    Inspect ffmpeg, colab, yt-dlp, rclone, HF token (read-only)\n  prefs get | set          Read or update workspace preferences\n  jobs list | get | delete Manage lecture jobs\n  import <path>...         Import local media files\n  youtube probe | import   Probe or import YouTube video/playlist\n  configure <id>           Update job language, domain, glossary, dub/rewrite flags\n  prepare <id>             Extract/prepare media audio in CAS\n  action <id> <act>        start|pause|resume|cancel|approve|reconcile\n  run <id>                 Prepare (if needed), start/resume, and poll to Review\n  batch enqueue|run|clear  Manage sequential batch queue\n  segments list|edit|batch-edit  Inspect and edit translated subtitle segments\n  findings <id>            List QA findings enriched with source/translation\n  export text|video|batch-video  Export subtitles, scripts, or burned-in MP4\n  glossary list|get|create|update|delete  Manage reusable glossaries\n  localize <src> --out-dir <dir>  One-shot end-to-end pipeline",
    };
    io.emit_ok(json!({ "help": text }), || text.to_string());
    EXIT_OK
}

fn dispatch(io: &mut Io<'_>, args: &[String]) -> CliResult<()> {
    let cmd = args[0].as_str();
    let tail = &args[1..];
    match cmd {
        "help" => {
            print_help(io, tail.first().map(String::as_str));
            Ok(())
        }
        "version" => {
            io.emit_ok(json!({ "name": "speeto", "version": CLI_VERSION }), || {
                format!("speeto {CLI_VERSION}")
            });
            Ok(())
        }
        "schema" => cmd_schema(io),
        "skill" => cmd_skill(io),
        "status" => cmd_status(io),
        "tools" => cmd_tools(io),
        "prefs" => cmd_prefs(io, tail),
        "jobs" => cmd_jobs(io, tail),
        "import" => cmd_import(io, tail),
        "youtube" => cmd_youtube(io, tail),
        "configure" => cmd_configure(io, tail),
        "prepare" => cmd_prepare(io, tail),
        "action" => cmd_action(io, tail),
        "run" => cmd_run(io, tail),
        "batch" => cmd_batch(io, tail),
        "segments" => cmd_segments(io, tail),
        "findings" => cmd_findings(io, tail),
        "export" => cmd_export(io, tail),
        "glossary" => cmd_glossary(io, tail),
        "localize" => cmd_localize(io, tail),
        other => Err(CliError::usage(format!("Unknown command: {other}"))),
    }
}

fn cmd_schema(io: &mut Io<'_>) -> CliResult<()> {
    let schema = json!({
        "name": "speeto",
        "version": CLI_VERSION,
        "binaries": ["speeto", "speeto-cli"],
        "globalFlags": {
            "--json": "Emit {\"ok\":true,\"data\":...} or {\"ok\":false,\"error\":...} on stdout",
            "--jsonl": "Stream newline-delimited JSON progress events during long operations",
            "--data-dir <path>": "Override data directory (env: SPEETO_DATA_DIR)",
            "--provider <mode>": ["auto", "colab", "mock"],
            "--drive-auth <mode>": ["auto", "prompt", "skip"],
            "--no-browser": "Do not auto-open browser when prompting for Google Drive OAuth"
        },
        "events": ["prepare_start", "started", "progress", "batch_tick", "drive_auth_required", "drive_auth_resolved", "export_progress"],
        "enums": {
            "languages": ["en", "vi", "cn", "fr", "es", "jp", "kr", "br", "ru"],
            "sourceLanguages": ["auto", "en", "vi", "cn", "fr", "es", "jp", "kr", "br", "ru"],
            "formats": ["srt", "vtt", "md", "json", "narration"],
            "profiles": ["economy", "balanced", "expert"],
            "privacy": ["public", "internal", "confidential", "restricted"],
            "gpuOrders": ["l4-then-t4", "t4-then-l4", "t4-only", "l4-only", "a100-then-l4-then-t4"],
            "llmModels": ["gemma4-12b", "gemma4-e4b", "qwen25-7b"],
            "actions": ["start", "pause", "resume", "cancel", "approve", "reconcile"]
        },
        "exitCodes": {
            "0": "ok",
            "1": "runtime error",
            "2": "usage error",
            "3": "not found",
            "4": "unavailable or instance locked"
        },
        "commands": [
            { "name": "status", "access": "read-only" },
            { "name": "tools", "access": "read-only" },
            { "name": "schema", "access": "none" },
            { "name": "skill", "access": "none" },
            { "name": "prefs get", "access": "read-only" },
            { "name": "prefs set", "access": "write", "flags": ["--ui-lang", "--source-lang", "--target-lang", "--gpu", "--llm", "--drive", "--drive-folder", "--pad-pct", "--font-size", "--max-line", "--provider"] },
            { "name": "jobs list", "access": "read-only", "flags": ["--status", "--search", "--full"] },
            { "name": "jobs get <id>", "access": "read-only", "flags": ["--segments", "--findings"] },
            { "name": "jobs delete <id>", "access": "write" },
            { "name": "import <path>...", "access": "write" },
            { "name": "youtube probe <url>", "access": "read-only" },
            { "name": "youtube import <url>", "access": "write", "flags": ["--indices", "--all"] },
            { "name": "configure <id>", "access": "write", "flags": ["--title", "--source-lang", "--target-lang", "--domain", "--audience", "--profile", "--privacy", "--dub", "--rewrite", "--max-minutes", "--max-cu", "--glossary-id", "--glossary-file", "--glossary", "--subtitle", "--consent"] },
            { "name": "prepare <id>", "access": "write" },
            { "name": "action <id> <action>", "access": "write" },
            { "name": "run <id>", "access": "write", "flags": ["--wait", "--no-wait", "--poll-ms", "--resume", "--consent"] },
            { "name": "batch enqueue <id>...", "access": "write", "flags": ["--source-lang", "--target-lang", "--domain", "--audience", "--profile", "--privacy", "--dub", "--rewrite", "--max-minutes", "--max-cu", "--glossary-id", "--glossary-file", "--glossary", "--consent"] },
            { "name": "batch run", "access": "write", "flags": ["--poll-ms"] },
            { "name": "batch clear", "access": "write" },
            { "name": "segments list <id>", "access": "read-only", "flags": ["--warnings-only", "--unreviewed", "--limit", "--offset"] },
            { "name": "segments edit <id> <segment_id>", "access": "write", "flags": ["--text", "--reviewed"] },
            { "name": "segments batch-edit <id>", "access": "write", "flags": ["--file"] },
            { "name": "findings <id>", "access": "read-only", "flags": ["--open-only"] },
            { "name": "export text <id>", "access": "read-only", "flags": ["--format", "--out", "--max-line", "--stdout"] },
            { "name": "export video <id>", "access": "read-only", "flags": ["--out-dir", "--pad-pct", "--font-size", "--max-line"] },
            { "name": "export batch-video [<id>...]", "access": "read-only", "flags": ["--all-ready", "--out-dir", "--pad-pct", "--font-size", "--max-line"] },
            { "name": "glossary list|get|create|update|delete", "access": "read-only/write" },
            { "name": "localize <path_or_url>", "access": "write", "flags": ["--out-dir", "--formats", "--burn-mp4", "--pad-pct", "--font-size", "--max-line", "--consent"] }
        ],
        "examples": [
            "speeto status --json",
            "speeto --provider mock localize ./lecture.mp4 --out-dir ./out --formats srt,md --consent --jsonl",
            "speeto findings <job-id> --open-only --json",
            "speeto segments batch-edit <job-id> --file edits.json --json"
        ]
    });
    io.emit_ok(schema.clone(), || {
        serde_json::to_string_pretty(&schema).unwrap_or_default()
    });
    Ok(())
}

fn cmd_skill(io: &mut Io<'_>) -> CliResult<()> {
    let md = r#"---
name: speeto
description: Localize lecture videos, review bilingual subtitles, fix QA findings, and export SRT/VTT/Markdown/JSON/MP4 via the Speeto CLI.
---

# Speeto CLI Agent Skill

Always pass `--json` (or `--jsonl` for streaming progress on long commands). Check `speeto schema --json` for exact enums and flags.

## Locking & Concurrency
- Read-only commands (`status`, `tools`, `jobs list|get`, `segments list`, `findings`, `export text|video|batch-video`, `glossary list|get`, `youtube probe`) open SQLite read-only and work safely while the Speeto desktop app is open.
- Write commands require `instance.lock`. If you get exit code `4` with `error.code == "INSTANCE_LOCKED"`, ask the user to close the desktop app or pass `--data-dir <path>` for an isolated workspace.

## Common Workflows

### 1. One-shot localization
```sh
speeto localize ./lecture.mp4 --out-dir ./out --source-lang en --target-lang vi --formats srt,vtt,md --burn-mp4 --consent --jsonl
```
Add `--provider mock` for zero-cost dry runs (0 CU).

### 2. Review & fix QA findings
```sh
speeto jobs list --status review --json
speeto findings <job-id> --open-only --json
speeto segments batch-edit <job-id> --file - --json <<'EOF'
[
  {"segmentId": "seg-1", "text": "Bản dịch đã rà soát", "reviewed": true}
]
EOF
speeto action <job-id> approve --json
```

### 3. Export burned-in MP4 with custom black bar
```sh
speeto export video <job-id> --out-dir ./out --pad-pct 15 --font-size 20 --max-line 42 --jsonl
```

### 4. Google Drive OAuth on Colab GPU
- By default (`--drive-auth auto`), Drive OAuth prompts on stdin only when stdin is an interactive TTY; non-interactive runs skip Drive mount and fall back to Hugging Face.
- Pass `--drive-auth prompt` (and optionally `--no-browser`) so agents can watch for the `drive_auth_required` JSONL event, show the OAuth URL to the user, and send `\n` (continue) or `skip\n` (cancel) on stdin.
- Pass `--drive-auth skip` to always skip Drive mount.
"#;
    io.emit_ok(json!({ "skill": md }), || md.to_string());
    Ok(())
}

fn cmd_status(io: &mut Io<'_>) -> CliResult<()> {
    let (dir, service) = open_service(&io.opts, true)?;
    let health = service.health();
    let prefs = service.prefs();
    let jobs = service.list()?;
    let mut draft = 0usize;
    let mut queued = 0usize;
    let mut running = 0usize;
    let mut review = 0usize;
    let mut completed = 0usize;
    let mut failed = 0usize;
    let mut other = 0usize;
    for job in &jobs {
        match job.status {
            Status::Draft => draft += 1,
            Status::Queued => queued += 1,
            Status::Running => running += 1,
            Status::Review => review += 1,
            Status::Completed => completed += 1,
            Status::Failed => failed += 1,
            _ => other += 1,
        }
    }
    let data = json!({
        "dataDir": dir,
        "health": health,
        "prefs": prefs,
        "jobCounts": {
            "total": jobs.len(),
            "draft": draft,
            "queued": queued,
            "running": running,
            "review": review,
            "completed": completed,
            "failed": failed,
            "other": other,
        }
    });
    io.emit_ok(data, || {
        format!(
            "Speeto workspace: {}\nProvider: {} ({}) | ffmpeg: {} | colab: {} | yt-dlp: {}\nJobs: {} total (draft={}, queued={}, running={}, review={}, completed={}, failed={})",
            dir.display(),
            health.provider,
            health.mode,
            health.ffmpeg && health.ffprobe,
            health.colab_cli,
            health.yt_dlp,
            jobs.len(),
            draft,
            queued,
            running,
            review,
            completed,
            failed
        )
    });
    Ok(())
}

fn cmd_tools(io: &mut Io<'_>) -> CliResult<()> {
    let (_, service) = open_service(&io.opts, true)?;
    let status = service.tools_status();
    let data = serde_json::to_value(&status).map_err(|e| CliError::runtime(e.to_string()))?;
    io.emit_ok(data, || {
        format!(
            "ffmpeg: {} | colab: {} (authed={}) | yt-dlp: {} | drive: {} | hf: {}",
            status.ffmpeg_installed && status.ffprobe_installed,
            status.colab.installed,
            status.colab.authenticated,
            status.yt_dlp_installed,
            status.drive.connected,
            status.hf.configured
        )
    });
    Ok(())
}

fn cmd_prefs(io: &mut Io<'_>, args: &[String]) -> CliResult<()> {
    let sub = args.first().map(String::as_str).unwrap_or("get");
    match sub {
        "get" => {
            let (_, service) = open_service(&io.opts, true)?;
            let prefs = service.prefs();
            let val = serde_json::to_value(&prefs).map_err(|e| CliError::runtime(e.to_string()))?;
            io.emit_ok(val.clone(), || {
                serde_json::to_string_pretty(&val).unwrap_or_default()
            });
            Ok(())
        }
        "set" => {
            let (_, service) = open_service(&io.opts, false)?;
            let mut prefs = service.prefs();
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--ui-lang" => {
                        prefs.ui_lang = parse_language(next_val(args, &mut i, "--ui-lang")?)?;
                    }
                    "--source-lang" => {
                        prefs.default_source_lang =
                            parse_source_language(next_val(args, &mut i, "--source-lang")?)?;
                    }
                    "--target-lang" => {
                        prefs.default_target_lang =
                            parse_language(next_val(args, &mut i, "--target-lang")?)?;
                    }
                    "--gpu" => {
                        prefs.colab_gpu = parse_gpu_order(next_val(args, &mut i, "--gpu")?)?;
                    }
                    "--llm" => {
                        prefs.llm_model = parse_llm_model(next_val(args, &mut i, "--llm")?)?;
                    }
                    "--drive" => {
                        prefs.drive_enabled = parse_bool(next_val(args, &mut i, "--drive")?)?;
                    }
                    "--drive-folder" => {
                        prefs.drive_folder = next_val(args, &mut i, "--drive-folder")?.to_string();
                    }
                    "--pad-pct" => {
                        prefs.pad_pct =
                            parse_u32(next_val(args, &mut i, "--pad-pct")?, "--pad-pct")?.min(30);
                    }
                    "--font-size" => {
                        prefs.font_size =
                            parse_u32(next_val(args, &mut i, "--font-size")?, "--font-size")?
                                .clamp(12, 36);
                    }
                    "--max-line" => {
                        prefs.max_line =
                            parse_u32(next_val(args, &mut i, "--max-line")?, "--max-line")?
                                .clamp(16, 60);
                    }
                    "--provider" => {
                        let mode = next_val(args, &mut i, "--provider")?;
                        match mode.to_ascii_lowercase().as_str() {
                            "colab" => {
                                service.set_live_provider(true)?;
                            }
                            "mock" => {
                                service.set_live_provider(false)?;
                            }
                            _ => {
                                return Err(CliError::usage(
                                    "Expected colab or mock for prefs set --provider",
                                ));
                            }
                        }
                    }
                    other => return Err(CliError::usage(format!("Unknown flag: {other}"))),
                }
                i += 1;
            }
            let saved = service.save_prefs(prefs)?;
            let val = serde_json::to_value(&saved).map_err(|e| CliError::runtime(e.to_string()))?;
            io.emit_ok(val.clone(), || {
                serde_json::to_string_pretty(&val).unwrap_or_default()
            });
            Ok(())
        }
        other => Err(CliError::usage(format!(
            "Unknown prefs subcommand: {other}. Expected: get, set."
        ))),
    }
}

fn job_summary(job: &Job) -> Value {
    json!({
        "id": job.id,
        "title": job.settings.title,
        "status": job.status,
        "cleanup": job.cleanup,
        "prepared": job.prepared,
        "completedSteps": job.completed_steps,
        "totalSteps": STEPS,
        "sourceLang": job.settings.source_lang,
        "targetLang": job.settings.target_lang,
        "domain": job.settings.domain,
        "fileName": job.media.file_name,
        "durationMs": job.media.duration_ms,
        "video": job.media.video,
        "dubbed": job.dubbed,
        "dubVoice": job.settings.dub_voice,
        "rewriteEnabled": job.settings.rewrite_enabled,
        "segmentCount": job.segments.len(),
        "findingCount": job.findings.len(),
        "openWarnings": count_warnings(job),
        "message": job.message,
        "updatedAt": job.updated_at,
    })
}

fn cmd_jobs(io: &mut Io<'_>, args: &[String]) -> CliResult<()> {
    let sub = args.first().map(String::as_str).unwrap_or("list");
    match sub {
        "list" => {
            let mut status_filter: Option<Status> = None;
            let mut search = String::new();
            let mut full = false;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--status" => {
                        status_filter = Some(parse_status(next_val(args, &mut i, "--status")?)?);
                    }
                    "--search" => {
                        search = next_val(args, &mut i, "--search")?.to_lowercase();
                    }
                    "--full" => full = true,
                    other => return Err(CliError::usage(format!("Unknown flag: {other}"))),
                }
                i += 1;
            }
            let (_, service) = open_service(&io.opts, true)?;
            let jobs: Vec<Job> = service
                .list()?
                .into_iter()
                .filter(|job| status_filter.is_none_or(|s| job.status == s))
                .filter(|job| {
                    search.is_empty()
                        || job.settings.title.to_lowercase().contains(&search)
                        || job.media.file_name.to_lowercase().contains(&search)
                        || job.id.to_lowercase().contains(&search)
                })
                .collect();
            let data = if full {
                serde_json::to_value(&jobs).map_err(|e| CliError::runtime(e.to_string()))?
            } else {
                Value::Array(jobs.iter().map(job_summary).collect())
            };
            io.emit_ok(data, || {
                if jobs.is_empty() {
                    return "No jobs found.".into();
                }
                jobs.iter()
                    .map(|job| {
                        format!(
                            "{}  [{:?}]  {}/{}  {} -> {}  {}",
                            job.id,
                            job.status,
                            job.completed_steps,
                            STEPS,
                            job.settings.source_lang.code(),
                            job.settings.target_lang.code(),
                            job.settings.title
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            });
            Ok(())
        }
        "get" => {
            let id = args.get(1).ok_or_else(|| {
                CliError::usage("Usage: speeto jobs get <id> [--segments] [--findings]")
            })?;
            let mut include_segments = false;
            let mut include_findings = false;
            for flag in &args[2..] {
                match flag.as_str() {
                    "--segments" => include_segments = true,
                    "--findings" => include_findings = true,
                    other => return Err(CliError::usage(format!("Unknown flag: {other}"))),
                }
            }
            let (_, service) = open_service(&io.opts, true)?;
            let job = service.get(id)?;
            let data = if include_segments || include_findings {
                let mut val = job_summary(&job);
                if include_segments {
                    val["segments"] = serde_json::to_value(&job.segments)
                        .map_err(|e| CliError::runtime(e.to_string()))?;
                }
                if include_findings {
                    val["findings"] = serde_json::to_value(&job.findings)
                        .map_err(|e| CliError::runtime(e.to_string()))?;
                }
                val
            } else {
                serde_json::to_value(&job).map_err(|e| CliError::runtime(e.to_string()))?
            };
            io.emit_ok(data, || {
                format!(
                    "{} — {} ({:?}, {}/{}, {} segments, {} warnings)",
                    job.id,
                    job.settings.title,
                    job.status,
                    job.completed_steps,
                    STEPS,
                    job.segments.len(),
                    count_warnings(&job)
                )
            });
            Ok(())
        }
        "delete" => {
            let id = args
                .get(1)
                .ok_or_else(|| CliError::usage("Usage: speeto jobs delete <id>"))?;
            let (_, service) = open_service(&io.opts, false)?;
            service.delete(id)?;
            io.emit_ok(json!({ "deleted": id }), || format!("Deleted job {id}"));
            Ok(())
        }
        other => Err(CliError::usage(format!(
            "Unknown jobs subcommand: {other}. Expected: list, get, delete."
        ))),
    }
}

fn cmd_import(io: &mut Io<'_>, args: &[String]) -> CliResult<()> {
    if args.is_empty() {
        return Err(CliError::usage("Usage: speeto import <path>..."));
    }
    let paths: Vec<PathBuf> = args.iter().map(PathBuf::from).collect();
    let (_, service) = open_service(&io.opts, false)?;
    let jobs = if paths.len() == 1 {
        vec![service.import(&paths[0])?]
    } else {
        service.import_many(&paths)?
    };
    let data = Value::Array(jobs.iter().map(job_summary).collect());
    io.emit_ok(data, || {
        jobs.iter()
            .map(|j| format!("Imported {} ({})", j.id, j.settings.title))
            .collect::<Vec<_>>()
            .join("\n")
    });
    Ok(())
}

fn cmd_youtube(io: &mut Io<'_>, args: &[String]) -> CliResult<()> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    match sub {
        "probe" => {
            let url = args
                .get(1)
                .ok_or_else(|| CliError::usage("Usage: speeto youtube probe <url>"))?;
            let (_, service) = open_service(&io.opts, true)?;
            let playlist = service.probe_youtube(url)?;
            let val =
                serde_json::to_value(&playlist).map_err(|e| CliError::runtime(e.to_string()))?;
            io.emit_ok(val, || {
                let mut lines = vec![format!(
                    "{} ({} entries)",
                    playlist.title,
                    playlist.entries.len()
                )];
                for e in &playlist.entries {
                    lines.push(format!("  [{}] {} ({})", e.index, e.title, e.id));
                }
                lines.join("\n")
            });
            Ok(())
        }
        "import" => {
            let url = args.get(1).ok_or_else(|| {
                CliError::usage("Usage: speeto youtube import <url> [--indices 1,2,3 | --all]")
            })?;
            let mut indices: Option<Vec<usize>> = None;
            let mut all = false;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--indices" => {
                        let raw = next_val(args, &mut i, "--indices")?;
                        let parsed = raw
                            .split(',')
                            .filter(|s| !s.trim().is_empty())
                            .map(|s| {
                                s.trim().parse::<usize>().map_err(|_| {
                                    CliError::usage(format!("Invalid index '{s}' in --indices"))
                                })
                            })
                            .collect::<CliResult<Vec<_>>>()?;
                        indices = Some(parsed);
                    }
                    "--all" => all = true,
                    other => return Err(CliError::usage(format!("Unknown flag: {other}"))),
                }
                i += 1;
            }
            let (_, service) = open_service(&io.opts, false)?;
            let playlist = service.probe_youtube(url)?;
            let total = playlist.entries.len();
            let chosen: Vec<_> = if let Some(idxs) = indices {
                playlist
                    .entries
                    .into_iter()
                    .filter(|e| idxs.contains(&e.index))
                    .collect()
            } else if all || total == 1 {
                playlist.entries
            } else {
                return Err(CliError::usage(format!(
                    "Playlist has {total} items. Pass --indices 1,2,... or --all."
                )));
            };
            if chosen.is_empty() {
                return Err(CliError::not_found(
                    "No matching YouTube playlist entries selected.",
                ));
            }
            let mut imported = Vec::new();
            for item in &chosen {
                io.emit_event(
                    json!({"event": "youtube_download", "index": item.index, "title": item.title}),
                    || format!("Downloading [{}] {}...", item.index, item.title),
                );
                imported.push(service.import_youtube_item(item, total)?);
            }
            let data = Value::Array(imported.iter().map(job_summary).collect());
            io.emit_ok(data, || {
                imported
                    .iter()
                    .map(|j| format!("Imported {} ({})", j.id, j.settings.title))
                    .collect::<Vec<_>>()
                    .join("\n")
            });
            Ok(())
        }
        other => Err(CliError::usage(format!(
            "Unknown youtube subcommand: {other}. Expected: probe, import."
        ))),
    }
}

#[derive(Default)]
struct ConfigFlags {
    title: Option<String>,
    source_lang: Option<SourceLanguage>,
    target_lang: Option<Language>,
    domain: Option<String>,
    audience: Option<String>,
    profile: Option<Profile>,
    privacy: Option<Privacy>,
    dub_voice: Option<bool>,
    rewrite_enabled: Option<bool>,
    max_minutes: Option<u16>,
    max_cu: Option<f64>,
    glossary_id: Option<String>,
    glossary_file: Option<PathBuf>,
    glossary_inline: Option<String>,
    subtitle_path: Option<PathBuf>,
    consent: bool,
}

fn parse_config_flag(flags: &mut ConfigFlags, args: &[String], i: &mut usize) -> CliResult<bool> {
    match args[*i].as_str() {
        "--title" => flags.title = Some(next_val(args, i, "--title")?.to_string()),
        "--source-lang" => {
            flags.source_lang = Some(parse_source_language(next_val(args, i, "--source-lang")?)?)
        }
        "--target-lang" => {
            flags.target_lang = Some(parse_language(next_val(args, i, "--target-lang")?)?)
        }
        "--domain" => flags.domain = Some(next_val(args, i, "--domain")?.to_string()),
        "--audience" => flags.audience = Some(next_val(args, i, "--audience")?.to_string()),
        "--profile" => flags.profile = Some(parse_profile(next_val(args, i, "--profile")?)?),
        "--privacy" => flags.privacy = Some(parse_privacy(next_val(args, i, "--privacy")?)?),
        "--dub" => flags.dub_voice = Some(parse_bool(next_val(args, i, "--dub")?)?),
        "--rewrite" => flags.rewrite_enabled = Some(parse_bool(next_val(args, i, "--rewrite")?)?),
        "--max-minutes" => {
            let v = next_val(args, i, "--max-minutes")?
                .parse::<u16>()
                .map_err(|_| CliError::usage("Invalid --max-minutes"))?;
            flags.max_minutes = Some(v);
        }
        "--max-cu" => {
            let v = next_val(args, i, "--max-cu")?
                .parse::<f64>()
                .map_err(|_| CliError::usage("Invalid --max-cu"))?;
            flags.max_cu = Some(v);
        }
        "--glossary-id" => {
            flags.glossary_id = Some(next_val(args, i, "--glossary-id")?.to_string())
        }
        "--glossary-file" => {
            flags.glossary_file = Some(PathBuf::from(next_val(args, i, "--glossary-file")?))
        }
        "--glossary" => flags.glossary_inline = Some(next_val(args, i, "--glossary")?.to_string()),
        "--subtitle" => flags.subtitle_path = Some(PathBuf::from(next_val(args, i, "--subtitle")?)),
        "--consent" => flags.consent = true,
        _ => return Ok(false),
    }
    Ok(true)
}

fn resolve_glossary_text(service: &Localizer, flags: &ConfigFlags) -> CliResult<Option<String>> {
    let mut entries = Vec::new();
    let mut any = false;
    if let Some(gid) = &flags.glossary_id {
        let g = service
            .list_glossaries()?
            .into_iter()
            .find(|item| item.id == *gid)
            .ok_or_else(|| CliError::not_found(format!("Glossary not found: {gid}")))?;
        entries.extend(g.entries);
        any = true;
    }
    if let Some(path) = &flags.glossary_file {
        let raw = fs::read_to_string(path).map_err(|e| CliError::runtime(e.to_string()))?;
        entries.extend(parse_glossary_entries(&raw));
        any = true;
    }
    if let Some(raw) = &flags.glossary_inline {
        entries.extend(parse_glossary_entries(raw));
        any = true;
    }
    if !any {
        return Ok(None);
    }
    Ok(Some(format_glossary_entries(&normalize_glossary_entries(
        entries,
    ))))
}

fn apply_config_flags(service: &Localizer, id: &str, flags: &ConfigFlags) -> CliResult<Job> {
    let mut job = service.get(id)?;
    if let Some(sub_path) = &flags.subtitle_path {
        job = service.attach_subtitles(id, sub_path)?;
        if let Some(track) = job.tracks.iter().find(|t| t.id == "external") {
            let mut s = job.settings.clone();
            s.subtitle_id = Some(track.id.clone());
            job = service.settings(id, s)?;
        }
    }
    let mut s = job.settings.clone();
    let mut changed = false;
    if let Some(v) = &flags.title {
        s.title = v.clone();
        changed = true;
    }
    if let Some(v) = flags.source_lang {
        s.source_lang = v;
        changed = true;
    }
    if let Some(v) = flags.target_lang {
        s.target_lang = v;
        changed = true;
    }
    if let Some(v) = &flags.domain {
        s.domain = v.clone();
        changed = true;
    }
    if let Some(v) = &flags.audience {
        s.audience = v.clone();
        changed = true;
    }
    if let Some(v) = flags.profile {
        s.profile = v;
        changed = true;
    }
    if let Some(v) = flags.privacy {
        s.privacy = v;
        changed = true;
    }
    if let Some(v) = flags.dub_voice {
        s.dub_voice = v;
        changed = true;
    }
    if let Some(v) = flags.rewrite_enabled {
        s.rewrite_enabled = v;
        changed = true;
    }
    if let Some(v) = flags.max_minutes {
        s.max_minutes = v;
        changed = true;
    }
    if let Some(v) = flags.max_cu {
        s.max_cu = v;
        changed = true;
    }
    if let Some(g) = resolve_glossary_text(service, flags)? {
        s.glossary = g;
        changed = true;
    }
    if flags.consent && !s.simulated_consent {
        s.simulated_consent = true;
        changed = true;
    }
    if changed {
        job = service.settings(id, s)?;
    }
    Ok(job)
}

fn cmd_configure(io: &mut Io<'_>, args: &[String]) -> CliResult<()> {
    let id = args
        .first()
        .ok_or_else(|| CliError::usage("Usage: speeto configure <id> [options]"))?;
    let mut flags = ConfigFlags::default();
    let mut i = 1;
    while i < args.len() {
        if !parse_config_flag(&mut flags, args, &mut i)? {
            return Err(CliError::usage(format!("Unknown flag: {}", args[i])));
        }
        i += 1;
    }
    let (_, service) = open_service(&io.opts, false)?;
    let job = apply_config_flags(&service, id, &flags)?;
    io.emit_ok(job_summary(&job), || {
        format!(
            "Configured {} ({} -> {}, consent={})",
            job.id,
            job.settings.source_lang.code(),
            job.settings.target_lang.code(),
            job.settings.simulated_consent
        )
    });
    Ok(())
}

fn cmd_prepare(io: &mut Io<'_>, args: &[String]) -> CliResult<()> {
    let id = args
        .first()
        .ok_or_else(|| CliError::usage("Usage: speeto prepare <id>"))?;
    let (_, service) = open_service(&io.opts, false)?;
    let job = service.prepare(id)?;
    io.emit_ok(job_summary(&job), || {
        format!("Prepared {} (prepared={})", job.id, job.prepared)
    });
    Ok(())
}

fn cmd_action(io: &mut Io<'_>, args: &[String]) -> CliResult<()> {
    let (Some(id), Some(act_raw)) = (args.first(), args.get(1)) else {
        return Err(CliError::usage(
            "Usage: speeto action <id> <start|pause|resume|cancel|approve|reconcile>",
        ));
    };
    let act = parse_action(act_raw)?;
    let (_, service) = open_service(&io.opts, false)?;
    let job = service.action(id, act)?;
    io.emit_ok(job_summary(&job), || {
        format!(
            "{} -> status={:?} cleanup={:?}",
            job.id, job.status, job.cleanup
        )
    });
    Ok(())
}

fn run_job_loop(
    io: &mut Io<'_>,
    service: &Localizer,
    id: &str,
    wait: bool,
    resume_flag: bool,
    consent: bool,
    poll_ms: u64,
) -> CliResult<Job> {
    let mut job = service.get(id)?;
    if consent && !job.settings.simulated_consent && job.status == Status::Draft {
        let mut s = job.settings.clone();
        s.simulated_consent = true;
        job = service.settings(id, s)?;
    }
    if !job.prepared && job.status == Status::Draft {
        io.emit_event(json!({"event": "prepare_start", "jobId": id}), || {
            format!("Preparing media for {id}...")
        });
        job = service.prepare(id)?;
    }
    if job.cleanup == Cleanup::Pending {
        job = service.action(id, Action::Reconcile)?;
    }
    if job.status != Status::Running {
        let action = if resume_flag
            || matches!(
                job.status,
                Status::Failed | Status::Paused | Status::Interrupted
            ) {
            Action::Resume
        } else {
            Action::Start
        };
        job = service.action(id, action)?;
        io.emit_event(
            json!({"event": "started", "jobId": id, "status": job.status, "completedSteps": job.completed_steps, "totalSteps": STEPS}),
            || format!("Started {id} ({:?}, {}/{})", job.status, job.completed_steps, STEPS),
        );
    }
    if !wait {
        return Ok(job);
    }
    let started = Instant::now();
    let mut last_step = job.completed_steps;
    while job.status == Status::Running {
        if poll_ms > 0 {
            thread::sleep(Duration::from_millis(poll_ms));
        }
        advance_with_drive_auth(io, service)?;
        job = service.get(id)?;
        if job.completed_steps != last_step || job.status != Status::Running {
            last_step = job.completed_steps;
            let pct = ((job.completed_steps as f64 / STEPS as f64) * 100.0).round() as u32;
            let elapsed_s = started.elapsed().as_secs();
            io.emit_event(
                json!({
                    "event": "progress",
                    "jobId": id,
                    "status": job.status,
                    "completedSteps": job.completed_steps,
                    "totalSteps": STEPS,
                    "percent": pct,
                    "elapsedSecs": elapsed_s,
                    "message": job.message,
                }),
                || {
                    format!(
                        "[{id}] {}/{} ({pct}%) {:?} · {elapsed_s}s",
                        job.completed_steps, STEPS, job.status
                    )
                },
            );
        }
    }
    if job.cleanup == Cleanup::Pending {
        job = service.action(id, Action::Reconcile)?;
    }
    Ok(job)
}

fn cmd_run(io: &mut Io<'_>, args: &[String]) -> CliResult<()> {
    let id = args.first().ok_or_else(|| {
        CliError::usage(
            "Usage: speeto run <id> [--wait|--no-wait] [--poll-ms N] [--resume] [--consent]",
        )
    })?;
    let mut wait = true;
    let mut resume = false;
    let mut consent = false;
    let mut poll_ms_opt = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--wait" => wait = true,
            "--no-wait" => wait = false,
            "--resume" => resume = true,
            "--consent" => consent = true,
            "--poll-ms" => {
                poll_ms_opt = Some(
                    next_val(args, &mut i, "--poll-ms")?
                        .parse::<u64>()
                        .map_err(|_| CliError::usage("Invalid --poll-ms"))?,
                );
            }
            other => return Err(CliError::usage(format!("Unknown flag: {other}"))),
        }
        i += 1;
    }
    let (_, service) = open_service(&io.opts, false)?;
    let poll_ms = poll_ms_opt.unwrap_or(if service.health().live_provider {
        1500
    } else {
        50
    });
    let job = run_job_loop(io, &service, id, wait, resume, consent, poll_ms)?;
    if job.status == Status::Failed {
        return Err(CliError::runtime(
            job.message
                .clone()
                .unwrap_or_else(|| format!("Job {id} failed.")),
        ));
    }
    io.emit_ok(job_summary(&job), || {
        format!(
            "{} finished: {:?} ({}/{}, {} segments, {} warnings)",
            job.id,
            job.status,
            job.completed_steps,
            STEPS,
            job.segments.len(),
            count_warnings(&job)
        )
    });
    Ok(())
}

fn cmd_batch(io: &mut Io<'_>, args: &[String]) -> CliResult<()> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    match sub {
        "enqueue" => {
            let mut ids = Vec::new();
            let mut flags = ConfigFlags::default();
            let mut i = 1;
            while i < args.len() {
                if args[i].starts_with("--") {
                    if !parse_config_flag(&mut flags, args, &mut i)? {
                        return Err(CliError::usage(format!("Unknown flag: {}", args[i])));
                    }
                } else {
                    ids.push(args[i].clone());
                }
                i += 1;
            }
            if ids.is_empty() {
                return Err(CliError::usage(
                    "Usage: speeto batch enqueue <id>... [options] --consent",
                ));
            }
            let (_, service) = open_service(&io.opts, false)?;
            let prefs = service.prefs();
            let glossary = resolve_glossary_text(&service, &flags)?.unwrap_or_default();
            let batch = BatchSettings {
                domain: flags.domain.unwrap_or_else(|| "Giáo dục tổng quát".into()),
                audience: flags.audience.unwrap_or_else(|| "Người mới bắt đầu".into()),
                source_lang: flags.source_lang.unwrap_or(prefs.default_source_lang),
                target_lang: flags.target_lang.unwrap_or(prefs.default_target_lang),
                profile: flags.profile.unwrap_or(Profile::Balanced),
                privacy: flags.privacy.unwrap_or(Privacy::Internal),
                max_minutes: flags.max_minutes.unwrap_or(60),
                max_cu: flags.max_cu.unwrap_or(5.0),
                glossary,
                simulated_consent: flags.consent,
                scenario: Scenario::Normal,
                dub_voice: flags.dub_voice.unwrap_or(false),
                rewrite_enabled: flags.rewrite_enabled.unwrap_or(false),
            };
            let queued = service.enqueue_batch(&ids, batch)?;
            let data = Value::Array(queued.iter().map(job_summary).collect());
            io.emit_ok(data, || format!("Enqueued {} job(s).", queued.len()));
            Ok(())
        }
        "run" => {
            let mut poll_ms_opt = None;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--poll-ms" => {
                        poll_ms_opt = Some(
                            next_val(args, &mut i, "--poll-ms")?
                                .parse::<u64>()
                                .map_err(|_| CliError::usage("Invalid --poll-ms"))?,
                        );
                    }
                    other => return Err(CliError::usage(format!("Unknown flag: {other}"))),
                }
                i += 1;
            }
            let (_, service) = open_service(&io.opts, false)?;
            let poll_ms = poll_ms_opt.unwrap_or(if service.health().live_provider {
                1500
            } else {
                50
            });
            loop {
                let jobs = service.list()?;
                let active = jobs
                    .iter()
                    .any(|j| matches!(j.status, Status::Running | Status::Queued));
                if !active {
                    let done: Vec<Value> = jobs.iter().map(job_summary).collect();
                    io.emit_ok(json!({ "jobs": done }), || "Batch queue finished.".into());
                    return Ok(());
                }
                if let Some(running) = jobs.iter().find(|j| j.status == Status::Running) {
                    io.emit_event(
                        json!({"event": "batch_tick", "jobId": running.id, "completedSteps": running.completed_steps, "totalSteps": STEPS}),
                        || {
                            format!(
                                "Running {} ({}/{})",
                                running.id, running.completed_steps, STEPS
                            )
                        },
                    );
                }
                advance_with_drive_auth(io, &service)?;
                if poll_ms > 0 {
                    thread::sleep(Duration::from_millis(poll_ms));
                }
            }
        }
        "clear" => {
            let (_, service) = open_service(&io.opts, false)?;
            let cleared = service.clear_queue()?;
            io.emit_ok(json!({ "cleared": cleared }), || {
                format!("Cleared {cleared} queued job(s).")
            });
            Ok(())
        }
        other => Err(CliError::usage(format!(
            "Unknown batch subcommand: {other}. Expected: enqueue, run, clear."
        ))),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SegmentEditItem {
    #[serde(alias = "id")]
    segment_id: String,
    text: String,
    #[serde(default = "default_true")]
    reviewed: bool,
}

const fn default_true() -> bool {
    true
}

fn cmd_segments(io: &mut Io<'_>, args: &[String]) -> CliResult<()> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    match sub {
        "list" => {
            let id = args.get(1).ok_or_else(|| {
                CliError::usage("Usage: speeto segments list <id> [--warnings-only] [--unreviewed] [--limit N] [--offset N]")
            })?;
            let mut warnings_only = false;
            let mut unreviewed = false;
            let mut limit = usize::MAX;
            let mut offset = 0usize;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--warnings-only" => warnings_only = true,
                    "--unreviewed" => unreviewed = true,
                    "--limit" => {
                        limit = next_val(args, &mut i, "--limit")?
                            .parse::<usize>()
                            .map_err(|_| CliError::usage("Invalid --limit"))?;
                    }
                    "--offset" => {
                        offset = next_val(args, &mut i, "--offset")?
                            .parse::<usize>()
                            .map_err(|_| CliError::usage("Invalid --offset"))?;
                    }
                    other => return Err(CliError::usage(format!("Unknown flag: {other}"))),
                }
                i += 1;
            }
            let (_, service) = open_service(&io.opts, true)?;
            let job = service.get(id)?;
            let finding_seg_ids: std::collections::HashSet<&str> =
                job.findings.iter().map(|f| f.segment_id.as_str()).collect();
            let filtered: Vec<&Segment> = job
                .segments
                .iter()
                .filter(|seg| !warnings_only || finding_seg_ids.contains(seg.id.as_str()))
                .filter(|seg| !unreviewed || !seg.reviewed)
                .skip(offset)
                .take(limit)
                .collect();
            let val =
                serde_json::to_value(&filtered).map_err(|e| CliError::runtime(e.to_string()))?;
            io.emit_ok(val, || {
                filtered
                    .iter()
                    .map(|s| {
                        let text = s.edited_translation.as_deref().unwrap_or(&s.translation);
                        format!(
                            "{} [{} -> {}] reviewed={} | {}",
                            s.id,
                            crate::export::clock(s.start_ms, '.'),
                            crate::export::clock(s.end_ms, '.'),
                            s.reviewed,
                            text
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            });
            Ok(())
        }
        "edit" => {
            let (Some(id), Some(seg_id)) = (args.get(1), args.get(2)) else {
                return Err(CliError::usage(
                    "Usage: speeto segments edit <id> <segment_id> --text <text> [--reviewed true|false]",
                ));
            };
            let mut text = None;
            let mut reviewed = true;
            let mut i = 3;
            while i < args.len() {
                match args[i].as_str() {
                    "--text" => text = Some(next_val(args, &mut i, "--text")?.to_string()),
                    "--reviewed" => reviewed = parse_bool(next_val(args, &mut i, "--reviewed")?)?,
                    other => return Err(CliError::usage(format!("Unknown flag: {other}"))),
                }
                i += 1;
            }
            let text = text.ok_or_else(|| CliError::usage("Missing required --text"))?;
            let (_, service) = open_service(&io.opts, false)?;
            let job = service.edit(id, seg_id, text, reviewed)?;
            io.emit_ok(
                json!({ "jobId": job.id, "segmentId": seg_id, "openWarnings": count_warnings(&job) }),
                || {
                    format!(
                        "Updated {seg_id} in {} (open warnings: {})",
                        job.id,
                        count_warnings(&job)
                    )
                },
            );
            Ok(())
        }
        "batch-edit" => {
            let id = args.get(1).ok_or_else(|| {
                CliError::usage("Usage: speeto segments batch-edit <id> --file <path_or_dash>")
            })?;
            let mut file = None;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--file" => file = Some(next_val(args, &mut i, "--file")?.to_string()),
                    other => return Err(CliError::usage(format!("Unknown flag: {other}"))),
                }
                i += 1;
            }
            let file =
                file.ok_or_else(|| CliError::usage("Missing required --file <path_or_->"))?;
            let raw = if file == "-" {
                let mut buf = String::new();
                io::stdin()
                    .read_to_string(&mut buf)
                    .map_err(|e| CliError::runtime(e.to_string()))?;
                buf
            } else {
                fs::read_to_string(&file).map_err(|e| CliError::runtime(e.to_string()))?
            };
            let edits: Vec<SegmentEditItem> = serde_json::from_str(&raw)
                .map_err(|e| CliError::usage(format!("Invalid JSON: {e}")))?;
            let (_, service) = open_service(&io.opts, false)?;
            let mut updated = 0usize;
            let mut job = service.get(id)?;
            for item in edits {
                job = service.edit(id, &item.segment_id, item.text, item.reviewed)?;
                updated += 1;
            }
            io.emit_ok(
                json!({ "jobId": job.id, "updated": updated, "openWarnings": count_warnings(&job) }),
                || {
                    format!(
                        "Applied {updated} edit(s) to {} (open warnings: {})",
                        job.id,
                        count_warnings(&job)
                    )
                },
            );
            Ok(())
        }
        other => Err(CliError::usage(format!(
            "Unknown segments subcommand: {other}. Expected: list, edit, batch-edit."
        ))),
    }
}

fn cmd_findings(io: &mut Io<'_>, args: &[String]) -> CliResult<()> {
    let id = args
        .first()
        .ok_or_else(|| CliError::usage("Usage: speeto findings <id> [--open-only]"))?;
    let mut open_only = false;
    for flag in &args[1..] {
        match flag.as_str() {
            "--open-only" => open_only = true,
            other => return Err(CliError::usage(format!("Unknown flag: {other}"))),
        }
    }
    let (_, service) = open_service(&io.opts, true)?;
    let job = service.get(id)?;
    let seg_map: HashMap<&str, &Segment> =
        job.segments.iter().map(|s| (s.id.as_str(), s)).collect();
    let enriched: Vec<Value> = job
        .findings
        .iter()
        .filter_map(|f| {
            let seg = seg_map.get(f.segment_id.as_str()).copied();
            let reviewed = seg.is_some_and(|s| s.reviewed);
            if open_only && reviewed {
                return None;
            }
            Some(json!({
                "id": f.id,
                "segmentId": f.segment_id,
                "level": f.level,
                "title": f.title,
                "detail": f.detail,
                "reviewed": reviewed,
                "startMs": seg.map(|s| s.start_ms),
                "endMs": seg.map(|s| s.end_ms),
                "source": seg.map(|s| &s.source),
                "translation": seg.map(|s| s.edited_translation.as_deref().unwrap_or(&s.translation)),
            }))
        })
        .collect();
    io.emit_ok(Value::Array(enriched.clone()), || {
        if enriched.is_empty() {
            return "No findings.".into();
        }
        enriched
            .iter()
            .map(|f| {
                format!(
                    "[{}] {} ({}) reviewed={} — {}",
                    f["level"].as_str().unwrap_or(""),
                    f["title"].as_str().unwrap_or(""),
                    f["segmentId"].as_str().unwrap_or(""),
                    f["reviewed"].as_bool().unwrap_or(false),
                    f["detail"].as_str().unwrap_or("")
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    });
    Ok(())
}

fn export_video_with_cli_progress(
    io: &mut Io<'_>,
    service: &Localizer,
    id: &str,
    out_dir: &Path,
    pad_pct: u32,
    font_size: u32,
    max_line: u32,
) -> CliResult<PathBuf> {
    fs::create_dir_all(out_dir).map_err(|e| CliError::runtime(e.to_string()))?;
    let progress = Arc::new(AtomicU32::new(0));
    let started = Instant::now();
    let p_clone = Arc::clone(&progress);
    let pad_fraction = f64::from(pad_pct.min(30)) / 100.0;
    let font_size = font_size.clamp(12, 36);
    let max_line = max_line.clamp(16, 60) as usize;
    // Run FFmpeg export on a scoped worker so progress writes go directly through `io`
    // on the main thread instead of locking `io::stdout()` from a second thread.
    let result = thread::scope(|scope| {
        let worker = scope.spawn(move || {
            service.export_video_with_progress(
                id,
                out_dir,
                pad_fraction,
                font_size,
                max_line,
                Some(p_clone),
            )
        });
        let mut last = u32::MAX;
        while !worker.is_finished() {
            let cur = progress.load(Ordering::Relaxed);
            if cur != last {
                last = cur;
                let pct = (cur as f64 / 10.0).round() as u32;
                let elapsed = started.elapsed().as_secs();
                io.emit_event(
                    json!({
                        "event": "export_progress",
                        "jobId": id,
                        "percent": pct,
                        "elapsedSecs": elapsed,
                    }),
                    || format!("Exporting MP4 [{id}]: {pct}% · {elapsed}s"),
                );
            }
            thread::sleep(Duration::from_millis(200));
        }
        worker
            .join()
            .map_err(|_| CliError::runtime("MP4 export worker panicked."))?
            .map_err(CliError::from)
    })?;
    let elapsed = started.elapsed().as_secs();
    io.emit_event(
        json!({
            "event": "export_progress",
            "jobId": id,
            "percent": 100,
            "elapsedSecs": elapsed,
        }),
        || format!("Exported MP4 [{id}]: 100% · {elapsed}s"),
    );
    Ok(result)
}

fn cmd_export(io: &mut Io<'_>, args: &[String]) -> CliResult<()> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    match sub {
        "text" => {
            let id = args.get(1).ok_or_else(|| {
                CliError::usage(
                    "Usage: speeto export text <id> --format <srt|vtt|md|json|narration> [--out <path>] [--max-line N] [--stdout]",
                )
            })?;
            let mut format = None;
            let mut out_path = None;
            let mut max_line = None;
            let mut to_stdout = false;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--format" => format = Some(parse_format(next_val(args, &mut i, "--format")?)?),
                    "--out" => out_path = Some(PathBuf::from(next_val(args, &mut i, "--out")?)),
                    "--max-line" => {
                        max_line = Some(
                            parse_u32(next_val(args, &mut i, "--max-line")?, "--max-line")?
                                .clamp(16, 60) as usize,
                        );
                    }
                    "--stdout" => to_stdout = true,
                    other => return Err(CliError::usage(format!("Unknown flag: {other}"))),
                }
                i += 1;
            }
            let format = format.ok_or_else(|| CliError::usage("Missing required --format"))?;
            let (_, service) = open_service(&io.opts, true)?;
            let max_line = max_line.unwrap_or_else(|| service.prefs().max_line as usize);
            let preview = service.export_with_max(id, format, max_line)?;
            if let Some(target) = out_path {
                let dest = if target.is_dir() {
                    target.join(&preview.filename)
                } else {
                    if let Some(parent) = target.parent().filter(|p| !p.as_os_str().is_empty()) {
                        fs::create_dir_all(parent).map_err(|e| CliError::runtime(e.to_string()))?;
                    }
                    target
                };
                fs::write(&dest, preview.content.as_bytes())
                    .map_err(|e| CliError::runtime(e.to_string()))?;
                io.emit_ok(
                    json!({
                        "jobId": id,
                        "path": dest,
                        "filename": preview.filename,
                        "warnings": preview.warnings,
                        "bytes": preview.content.len(),
                    }),
                    || format!("Exported {}", dest.display()),
                );
            } else if to_stdout || io.opts.json {
                io.emit_ok(
                    json!({
                        "jobId": id,
                        "filename": preview.filename,
                        "warnings": preview.warnings,
                        "content": preview.content,
                    }),
                    || preview.content.clone(),
                );
            } else {
                return Err(CliError::usage("Specify --out <path> or --stdout."));
            }
            Ok(())
        }
        "video" => {
            let id = args.get(1).ok_or_else(|| {
                CliError::usage(
                    "Usage: speeto export video <id> --out-dir <dir> [--pad-pct N] [--font-size N] [--max-line N]",
                )
            })?;
            let mut out_dir = None;
            let mut pad_pct = None;
            let mut font_size = None;
            let mut max_line = None;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--out-dir" => {
                        out_dir = Some(PathBuf::from(next_val(args, &mut i, "--out-dir")?))
                    }
                    "--pad-pct" => {
                        pad_pct = Some(parse_u32(
                            next_val(args, &mut i, "--pad-pct")?,
                            "--pad-pct",
                        )?)
                    }
                    "--font-size" => {
                        font_size = Some(parse_u32(
                            next_val(args, &mut i, "--font-size")?,
                            "--font-size",
                        )?)
                    }
                    "--max-line" => {
                        max_line = Some(parse_u32(
                            next_val(args, &mut i, "--max-line")?,
                            "--max-line",
                        )?)
                    }
                    other => return Err(CliError::usage(format!("Unknown flag: {other}"))),
                }
                i += 1;
            }
            let out_dir = out_dir.ok_or_else(|| CliError::usage("Missing required --out-dir"))?;
            let (_, service) = open_service(&io.opts, true)?;
            let prefs = service.prefs();
            let path = export_video_with_cli_progress(
                io,
                &service,
                id,
                &out_dir,
                pad_pct.unwrap_or(prefs.pad_pct),
                font_size.unwrap_or(prefs.font_size),
                max_line.unwrap_or(prefs.max_line),
            )?;
            io.emit_ok(json!({ "jobId": id, "path": path }), || {
                format!("Exported MP4: {}", path.display())
            });
            Ok(())
        }
        "batch-video" => {
            let mut ids = Vec::new();
            let mut all_ready = false;
            let mut out_dir = None;
            let mut pad_pct = None;
            let mut font_size = None;
            let mut max_line = None;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--all-ready" => all_ready = true,
                    "--out-dir" => {
                        out_dir = Some(PathBuf::from(next_val(args, &mut i, "--out-dir")?))
                    }
                    "--pad-pct" => {
                        pad_pct = Some(parse_u32(
                            next_val(args, &mut i, "--pad-pct")?,
                            "--pad-pct",
                        )?)
                    }
                    "--font-size" => {
                        font_size = Some(parse_u32(
                            next_val(args, &mut i, "--font-size")?,
                            "--font-size",
                        )?)
                    }
                    "--max-line" => {
                        max_line = Some(parse_u32(
                            next_val(args, &mut i, "--max-line")?,
                            "--max-line",
                        )?)
                    }
                    s if s.starts_with("--") => {
                        return Err(CliError::usage(format!("Unknown flag: {s}")));
                    }
                    id => ids.push(id.to_string()),
                }
                i += 1;
            }
            let out_dir = out_dir.ok_or_else(|| CliError::usage("Missing required --out-dir"))?;
            let (_, service) = open_service(&io.opts, true)?;
            let prefs = service.prefs();
            if all_ready && ids.is_empty() {
                ids = service
                    .list()?
                    .into_iter()
                    .filter(|j| {
                        matches!(j.status, Status::Review | Status::Completed)
                            && j.media.video
                            && !j.segments.is_empty()
                    })
                    .map(|j| j.id)
                    .collect();
            }
            if ids.is_empty() {
                return Err(CliError::usage("Pass job IDs or --all-ready."));
            }
            let mut exported = Vec::new();
            let mut errors = Vec::new();
            for id in &ids {
                match export_video_with_cli_progress(
                    io,
                    &service,
                    id,
                    &out_dir,
                    pad_pct.unwrap_or(prefs.pad_pct),
                    font_size.unwrap_or(prefs.font_size),
                    max_line.unwrap_or(prefs.max_line),
                ) {
                    Ok(path) => exported.push(json!({ "jobId": id, "path": path })),
                    Err(e) => errors.push(json!({ "jobId": id, "error": e.message })),
                }
            }
            io.emit_ok(json!({ "exported": exported, "errors": errors }), || {
                format!(
                    "Batch export complete: {} exported, {} failed.",
                    exported.len(),
                    errors.len()
                )
            });
            Ok(())
        }
        other => Err(CliError::usage(format!(
            "Unknown export subcommand: {other}. Expected: text, video, batch-video."
        ))),
    }
}

fn parse_entry_pair(raw: &str) -> CliResult<GlossaryEntry> {
    for sep in ["→", " => ", " = ", "=>", "="] {
        if let Some((s, t)) = raw.split_once(sep) {
            let source = s.trim().to_string();
            let target = t.trim().to_string();
            if !source.is_empty() && !target.is_empty() {
                return Ok(GlossaryEntry { source, target });
            }
        }
    }
    Err(CliError::usage(format!(
        "Invalid --entry '{raw}'. Use 'source=>target'."
    )))
}

fn cmd_glossary(io: &mut Io<'_>, args: &[String]) -> CliResult<()> {
    let sub = args.first().map(String::as_str).unwrap_or("list");
    match sub {
        "list" => {
            let (_, service) = open_service(&io.opts, true)?;
            let list = service.list_glossaries()?;
            let val = serde_json::to_value(&list).map_err(|e| CliError::runtime(e.to_string()))?;
            io.emit_ok(val, || {
                if list.is_empty() {
                    return "No glossaries found.".into();
                }
                list.iter()
                    .map(|g| {
                        format!(
                            "{}  {} ({}, {} terms)",
                            g.id,
                            g.name,
                            g.domain,
                            g.entries.len()
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            });
            Ok(())
        }
        "get" => {
            let id = args
                .get(1)
                .ok_or_else(|| CliError::usage("Usage: speeto glossary get <id>"))?;
            let (_, service) = open_service(&io.opts, true)?;
            let g = service
                .list_glossaries()?
                .into_iter()
                .find(|item| item.id == *id)
                .ok_or_else(|| CliError::not_found(format!("Glossary not found: {id}")))?;
            let val = serde_json::to_value(&g).map_err(|e| CliError::runtime(e.to_string()))?;
            io.emit_ok(val.clone(), || {
                serde_json::to_string_pretty(&val).unwrap_or_default()
            });
            Ok(())
        }
        "create" => {
            let mut name = None;
            let mut domain = String::from("Giáo dục tổng quát");
            let mut entries = Vec::new();
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--name" => name = Some(next_val(args, &mut i, "--name")?.to_string()),
                    "--domain" => domain = next_val(args, &mut i, "--domain")?.to_string(),
                    "--file" => {
                        let raw = fs::read_to_string(next_val(args, &mut i, "--file")?)
                            .map_err(|e| CliError::runtime(e.to_string()))?;
                        entries.extend(parse_glossary_entries(&raw));
                    }
                    "--entry" => {
                        entries.push(parse_entry_pair(next_val(args, &mut i, "--entry")?)?)
                    }
                    other => return Err(CliError::usage(format!("Unknown flag: {other}"))),
                }
                i += 1;
            }
            let name = name.ok_or_else(|| CliError::usage("Missing required --name"))?;
            let (_, service) = open_service(&io.opts, false)?;
            let g = service.create_glossary(name, domain, entries)?;
            let val = serde_json::to_value(&g).map_err(|e| CliError::runtime(e.to_string()))?;
            io.emit_ok(val, || format!("Created glossary {} ({})", g.id, g.name));
            Ok(())
        }
        "update" => {
            let id = args
                .get(1)
                .ok_or_else(|| CliError::usage("Usage: speeto glossary update <id> [--name N] [--domain D] [--file F] [--entry S=>T]"))?;
            let (_, service) = open_service(&io.opts, false)?;
            let mut existing = service
                .list_glossaries()?
                .into_iter()
                .find(|item| item.id == *id)
                .ok_or_else(|| CliError::not_found(format!("Glossary not found: {id}")))?;
            let mut replace_entries = Vec::new();
            let mut has_entries = false;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--name" => existing.name = next_val(args, &mut i, "--name")?.to_string(),
                    "--domain" => existing.domain = next_val(args, &mut i, "--domain")?.to_string(),
                    "--file" => {
                        let raw = fs::read_to_string(next_val(args, &mut i, "--file")?)
                            .map_err(|e| CliError::runtime(e.to_string()))?;
                        replace_entries.extend(parse_glossary_entries(&raw));
                        has_entries = true;
                    }
                    "--entry" => {
                        replace_entries.push(parse_entry_pair(next_val(args, &mut i, "--entry")?)?);
                        has_entries = true;
                    }
                    other => return Err(CliError::usage(format!("Unknown flag: {other}"))),
                }
                i += 1;
            }
            if has_entries {
                existing.entries = replace_entries;
            }
            let updated =
                service.update_glossary(id, existing.name, existing.domain, existing.entries)?;
            let val =
                serde_json::to_value(&updated).map_err(|e| CliError::runtime(e.to_string()))?;
            io.emit_ok(val, || {
                format!(
                    "Updated glossary {} ({} terms)",
                    updated.id,
                    updated.entries.len()
                )
            });
            Ok(())
        }
        "delete" => {
            let id = args
                .get(1)
                .ok_or_else(|| CliError::usage("Usage: speeto glossary delete <id>"))?;
            let (_, service) = open_service(&io.opts, false)?;
            service.delete_glossary(id)?;
            io.emit_ok(json!({ "deleted": id }), || {
                format!("Deleted glossary {id}")
            });
            Ok(())
        }
        other => Err(CliError::usage(format!(
            "Unknown glossary subcommand: {other}. Expected: list, get, create, update, delete."
        ))),
    }
}

fn cmd_localize(io: &mut Io<'_>, args: &[String]) -> CliResult<()> {
    let source = args.first().ok_or_else(|| {
        CliError::usage("Usage: speeto localize <path_or_youtube_url> --out-dir <dir> [options]")
    })?;
    let mut out_dir = None;
    let mut formats = vec![ExportFormat::Srt];
    let mut burn_mp4 = false;
    let mut pad_pct = None;
    let mut font_size = None;
    let mut max_line = None;
    let mut poll_ms_opt = None;
    let mut flags = ConfigFlags::default();
    let mut i = 1;
    while i < args.len() {
        if parse_config_flag(&mut flags, args, &mut i)? {
            i += 1;
            continue;
        }
        match args[i].as_str() {
            "--out-dir" => out_dir = Some(PathBuf::from(next_val(args, &mut i, "--out-dir")?)),
            "--formats" => {
                formats = next_val(args, &mut i, "--formats")?
                    .split(',')
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| parse_format(s.trim()))
                    .collect::<CliResult<Vec<_>>>()?;
            }
            "--burn-mp4" => burn_mp4 = true,
            "--pad-pct" => {
                pad_pct = Some(parse_u32(
                    next_val(args, &mut i, "--pad-pct")?,
                    "--pad-pct",
                )?)
            }
            "--font-size" => {
                font_size = Some(parse_u32(
                    next_val(args, &mut i, "--font-size")?,
                    "--font-size",
                )?)
            }
            "--max-line" => {
                max_line = Some(parse_u32(
                    next_val(args, &mut i, "--max-line")?,
                    "--max-line",
                )?)
            }
            "--poll-ms" => {
                poll_ms_opt = Some(
                    next_val(args, &mut i, "--poll-ms")?
                        .parse::<u64>()
                        .map_err(|_| CliError::usage("Invalid --poll-ms"))?,
                );
            }
            other => return Err(CliError::usage(format!("Unknown flag: {other}"))),
        }
        i += 1;
    }
    let out_dir = out_dir.ok_or_else(|| CliError::usage("Missing required --out-dir"))?;
    fs::create_dir_all(&out_dir).map_err(|e| CliError::runtime(e.to_string()))?;

    let (_, service) = open_service(&io.opts, false)?;
    let job = if source.starts_with("http://") || source.starts_with("https://") {
        let playlist = service.probe_youtube(source)?;
        let first = playlist
            .entries
            .into_iter()
            .next()
            .ok_or_else(|| CliError::not_found("No playable YouTube entries found."))?;
        service.import_youtube_item(&first, 1)?
    } else {
        service.import(Path::new(source))?
    };
    let job = apply_config_flags(&service, &job.id, &flags)?;
    let poll_ms = poll_ms_opt.unwrap_or(if service.health().live_provider {
        1500
    } else {
        50
    });
    let job = run_job_loop(io, &service, &job.id, true, false, flags.consent, poll_ms)?;
    if job.status == Status::Failed {
        return Err(CliError::runtime(
            job.message
                .clone()
                .unwrap_or_else(|| "Localization failed.".into()),
        ));
    }

    let prefs = service.prefs();
    let effective_max_line = max_line.unwrap_or(prefs.max_line).clamp(16, 60);
    let mut exported_files = Vec::new();
    for format in formats {
        let preview = service.export_with_max(&job.id, format, effective_max_line as usize)?;
        let dest = out_dir.join(&preview.filename);
        fs::write(&dest, preview.content.as_bytes())
            .map_err(|e| CliError::runtime(e.to_string()))?;
        exported_files.push(dest);
    }
    let mut mp4_path = None;
    if burn_mp4 {
        let path = export_video_with_cli_progress(
            io,
            &service,
            &job.id,
            &out_dir,
            pad_pct.unwrap_or(prefs.pad_pct),
            font_size.unwrap_or(prefs.font_size),
            effective_max_line,
        )?;
        mp4_path = Some(path);
    }
    io.emit_ok(
        json!({
            "job": job_summary(&job),
            "files": exported_files,
            "mp4": mp4_path,
        }),
        || {
            format!(
                "Localized {} -> {} file(s){}",
                job.id,
                exported_files.len(),
                mp4_path
                    .as_ref()
                    .map(|p| format!(", mp4={}", p.display()))
                    .unwrap_or_default()
            )
        },
    );
    Ok(())
}

fn next_val<'a>(args: &'a [String], i: &mut usize, flag: &str) -> CliResult<&'a str> {
    *i += 1;
    args.get(*i)
        .map(String::as_str)
        .ok_or_else(|| CliError::usage(format!("Missing value for {flag}")))
}

fn parse_u32(raw: &str, flag: &str) -> CliResult<u32> {
    raw.parse::<u32>()
        .map_err(|_| CliError::usage(format!("Invalid integer for {flag}: {raw}")))
}

fn parse_bool(raw: &str) -> CliResult<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "on" | "yes" => Ok(true),
        "false" | "0" | "off" | "no" => Ok(false),
        other => Err(CliError::usage(format!(
            "Invalid boolean '{other}'. Expected: on|off|true|false."
        ))),
    }
}

fn parse_language(raw: &str) -> CliResult<Language> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "en" => Ok(Language::En),
        "vi" => Ok(Language::Vi),
        "cn" | "zh" => Ok(Language::Cn),
        "fr" => Ok(Language::Fr),
        "es" => Ok(Language::Es),
        "jp" | "ja" => Ok(Language::Jp),
        "kr" | "ko" => Ok(Language::Kr),
        "br" | "pt" | "pt-br" => Ok(Language::Br),
        "ru" => Ok(Language::Ru),
        other => Err(CliError::usage(format!("Invalid language: {other}"))),
    }
}

fn parse_source_language(raw: &str) -> CliResult<SourceLanguage> {
    if raw.trim().eq_ignore_ascii_case("auto") {
        return Ok(SourceLanguage::Auto);
    }
    let lang = parse_language(raw)?;
    Ok(match lang {
        Language::En => SourceLanguage::En,
        Language::Vi => SourceLanguage::Vi,
        Language::Cn => SourceLanguage::Cn,
        Language::Fr => SourceLanguage::Fr,
        Language::Es => SourceLanguage::Es,
        Language::Jp => SourceLanguage::Jp,
        Language::Kr => SourceLanguage::Kr,
        Language::Br => SourceLanguage::Br,
        Language::Ru => SourceLanguage::Ru,
    })
}

fn parse_format(raw: &str) -> CliResult<ExportFormat> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "srt" => Ok(ExportFormat::Srt),
        "vtt" => Ok(ExportFormat::Vtt),
        "md" | "markdown" => Ok(ExportFormat::Markdown),
        "json" => Ok(ExportFormat::Json),
        "narration" | "txt" | "script" => Ok(ExportFormat::Narration),
        other => Err(CliError::usage(format!("Invalid export format: {other}"))),
    }
}

fn parse_profile(raw: &str) -> CliResult<Profile> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "economy" => Ok(Profile::Economy),
        "balanced" => Ok(Profile::Balanced),
        "expert" => Ok(Profile::Expert),
        "local" | "local-only" => Ok(Profile::LocalOnly),
        other => Err(CliError::usage(format!("Invalid profile: {other}"))),
    }
}

fn parse_privacy(raw: &str) -> CliResult<Privacy> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "public" => Ok(Privacy::Public),
        "internal" => Ok(Privacy::Internal),
        "confidential" => Ok(Privacy::Confidential),
        "restricted" => Ok(Privacy::Restricted),
        other => Err(CliError::usage(format!("Invalid privacy: {other}"))),
    }
}

fn parse_gpu_order(raw: &str) -> CliResult<ColabGpuOrder> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "l4-then-t4" => Ok(ColabGpuOrder::L4ThenT4),
        "t4-then-l4" => Ok(ColabGpuOrder::T4ThenL4),
        "t4-only" | "t4" => Ok(ColabGpuOrder::T4Only),
        "l4-only" | "l4" => Ok(ColabGpuOrder::L4Only),
        "a100-then-l4-then-t4" => Ok(ColabGpuOrder::A100ThenL4ThenT4),
        other => Err(CliError::usage(format!("Invalid GPU order: {other}"))),
    }
}

fn parse_llm_model(raw: &str) -> CliResult<LlmModelPreset> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "gemma4-12b" | "gemma-4-12b" => Ok(LlmModelPreset::Gemma4_12B),
        "gemma4-e4b" | "gemma-4-e4b" => Ok(LlmModelPreset::Gemma4E4b),
        "qwen25-7b" | "qwen-2.5-7b" => Ok(LlmModelPreset::Qwen25_7B),
        other => Err(CliError::usage(format!("Invalid LLM preset: {other}"))),
    }
}

fn parse_status(raw: &str) -> CliResult<Status> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "draft" => Ok(Status::Draft),
        "queued" => Ok(Status::Queued),
        "running" => Ok(Status::Running),
        "paused" => Ok(Status::Paused),
        "interrupted" => Ok(Status::Interrupted),
        "review" => Ok(Status::Review),
        "completed" => Ok(Status::Completed),
        "cancelling" => Ok(Status::Cancelling),
        "cancelled" => Ok(Status::Cancelled),
        "failed" => Ok(Status::Failed),
        other => Err(CliError::usage(format!("Invalid status: {other}"))),
    }
}

fn parse_action(raw: &str) -> CliResult<Action> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "prepare" => Ok(Action::Prepare),
        "start" => Ok(Action::Start),
        "pause" => Ok(Action::Pause),
        "resume" => Ok(Action::Resume),
        "cancel" => Ok(Action::Cancel),
        "reconcile" => Ok(Action::Reconcile),
        "approve" => Ok(Action::Approve),
        other => Err(CliError::usage(format!("Invalid action: {other}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exec(args: &[&str]) -> (i32, String, String) {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_args_io(args.iter().copied(), &mut out, &mut err);
        (
            code,
            String::from_utf8_lossy(&out).into_owned(),
            String::from_utf8_lossy(&err).into_owned(),
        )
    }

    #[test]
    fn schema_and_skill_output_valid_content() {
        let (code, out, _) = exec(&["--json", "schema"]);
        assert_eq!(code, 0);
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(v["data"]["name"], "speeto");
        assert!(v["data"]["commands"].as_array().unwrap().len() >= 20);

        let (code, skill, _) = exec(&["skill"]);
        assert_eq!(code, 0);
        assert!(skill.contains("name: speeto"));
        assert!(skill.contains("INSTANCE_LOCKED"));
    }

    #[test]
    fn prefs_and_glossary_round_trip_via_cli() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().to_str().unwrap();

        let (code, out, _) = exec(&[
            "--data-dir",
            d,
            "--provider",
            "mock",
            "--json",
            "prefs",
            "set",
            "--target-lang",
            "jp",
            "--pad-pct",
            "20",
            "--font-size",
            "24",
            "--max-line",
            "32",
        ]);
        assert_eq!(code, 0, "{out}");
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["data"]["padPct"], 20);
        assert_eq!(v["data"]["fontSize"], 24);
        assert_eq!(v["data"]["maxLine"], 32);

        let (code, out, _) = exec(&[
            "--data-dir",
            d,
            "--provider",
            "mock",
            "--json",
            "glossary",
            "create",
            "--name",
            "ML Core",
            "--entry",
            "gradient descent=>hạ gradient",
            "--entry",
            "epoch=>kỷ nguyên",
        ]);
        assert_eq!(code, 0, "{out}");
        let created: Value = serde_json::from_str(&out).unwrap();
        let gid = created["data"]["id"].as_str().unwrap().to_string();

        let (code, out, _) = exec(&["--data-dir", d, "--json", "glossary", "get", &gid]);
        assert_eq!(code, 0, "{out}");
        let fetched: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(fetched["data"]["entries"].as_array().unwrap().len(), 2);

        let (code, _, _) = exec(&["--data-dir", d, "--json", "glossary", "delete", &gid]);
        assert_eq!(code, 0);
    }

    #[test]
    fn full_mock_agent_workflow_review_edit_approve_export() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().to_str().unwrap();

        // Seed demo workspace to get a realistic Review job with segments & findings.
        {
            let svc = Localizer::open(
                dir.path().to_path_buf(),
                Box::<Ffmpeg>::default(),
                Box::new(SwitchableProvider::with_colab(None, false)),
            )
            .unwrap();
            svc.seed_demo().unwrap();
        }

        let (code, out, _) = exec(&["--data-dir", d, "--json", "jobs", "list"]);
        assert_eq!(code, 0, "{out}");
        let listed: Value = serde_json::from_str(&out).unwrap();
        let job_id = listed["data"][0]["id"].as_str().unwrap().to_string();

        let (code, out, _) = exec(&[
            "--data-dir",
            d,
            "--json",
            "findings",
            &job_id,
            "--open-only",
        ]);
        assert_eq!(code, 0, "{out}");
        let findings: Value = serde_json::from_str(&out).unwrap();
        let seg_id = findings["data"][0]["segmentId"]
            .as_str()
            .unwrap()
            .to_string();

        let edits_path = dir.path().join("edits.json");
        fs::write(
            &edits_path,
            serde_json::to_string(&json!([
                { "segmentId": seg_id, "text": "Bản dịch kiểm tra bởi agent.", "reviewed": true }
            ]))
            .unwrap(),
        )
        .unwrap();
        let (code, out, _) = exec(&[
            "--data-dir",
            d,
            "--json",
            "segments",
            "batch-edit",
            &job_id,
            "--file",
            edits_path.to_str().unwrap(),
        ]);
        assert_eq!(code, 0, "{out}");
        let edit_res: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(edit_res["data"]["updated"], 1);

        let (code, out, _) = exec(&[
            "--data-dir",
            d,
            "--json",
            "export",
            "text",
            &job_id,
            "--format",
            "srt",
            "--stdout",
        ]);
        assert_eq!(code, 0, "{out}");
        let exported: Value = serde_json::from_str(&out).unwrap();
        assert!(exported["data"]["content"]
            .as_str()
            .unwrap()
            .contains("Bản dịch kiểm tra bởi agent."));
    }

    #[test]
    fn readonly_cli_succeeds_while_instance_locked_and_write_fails_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().to_str().unwrap();

        let _gui_lock = Localizer::open(
            dir.path().to_path_buf(),
            Box::<Ffmpeg>::default(),
            Box::new(SwitchableProvider::with_colab(None, false)),
        )
        .unwrap();

        let (code, out, _) = exec(&["--data-dir", d, "--json", "status"]);
        assert_eq!(code, 0, "{out}");
        let status: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(status["ok"], true);

        let (code, out, _) = exec(&["--data-dir", d, "--json", "jobs", "list"]);
        assert_eq!(code, 0, "{out}");

        let (code, out, _) = exec(&["--data-dir", d, "--json", "prefs", "set", "--pad-pct", "22"]);
        assert_eq!(code, EXIT_UNAVAILABLE, "{out}");
        let err: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(err["ok"], false);
        assert_eq!(err["error"]["code"], "INSTANCE_LOCKED");
    }

    #[test]
    fn parse_drive_auth_and_no_browser_flags() {
        let (opts, rest) = parse_global_opts(&[
            "--drive-auth".into(),
            "prompt".into(),
            "--no-browser".into(),
            "status".into(),
        ])
        .unwrap();
        assert_eq!(opts.drive_auth, DriveAuthMode::Prompt);
        assert!(opts.no_browser);
        assert!(drive_auth_interactive(&opts));
        assert_eq!(rest, vec!["status"]);

        let (opts, _) = parse_global_opts(&["--drive-auth=skip".into(), "status".into()]).unwrap();
        assert_eq!(opts.drive_auth, DriveAuthMode::Skip);
        assert!(!drive_auth_interactive(&opts));

        let (opts, _) = parse_global_opts(&["--drive-auth=auto".into(), "status".into()]).unwrap();
        assert_eq!(opts.drive_auth, DriveAuthMode::Auto);

        let (code, out, _) = exec(&["--json", "--drive-auth", "invalid", "status"]);
        assert_eq!(code, EXIT_USAGE, "{out}");
        let err: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(err["error"]["code"], "USAGE");
    }

    #[test]
    fn read_drive_auth_continue_handles_enter_skip_and_eof() {
        assert_eq!(
            read_drive_auth_continue(&mut io::Cursor::new("\n")),
            (true, "enter")
        );
        assert_eq!(
            read_drive_auth_continue(&mut io::Cursor::new("ok\n")),
            (true, "enter")
        );
        assert_eq!(
            read_drive_auth_continue(&mut io::Cursor::new("skip\n")),
            (false, "skip")
        );
        assert_eq!(
            read_drive_auth_continue(&mut io::Cursor::new("CANCEL\n")),
            (false, "skip")
        );
        assert_eq!(
            read_drive_auth_continue(&mut io::Cursor::new("n\n")),
            (false, "skip")
        );
        assert_eq!(
            read_drive_auth_continue(&mut io::Cursor::new("")),
            (false, "eof")
        );
    }
}
