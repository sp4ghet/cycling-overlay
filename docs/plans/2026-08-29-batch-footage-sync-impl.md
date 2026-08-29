# Batch Footage Sync Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add a `cycling-overlay batch` subcommand that probes a directory of action-cam clips with `ffprobe`, maps each clip's UTC `creation_time` onto the activity's timeline, and renders one overlay per clip whose frame 0 matches the clip's frame 0.

**Architecture:** Pure glue around the existing `render` path. `probe.rs` wraps `ffprobe` (JSON parsing is a separate pure function). `batch.rs` has a pure `plan()` that turns `(activity start/duration, clip infos, clock offset)` into per-clip `[from, to]` ranges + in-clip offsets, and a `run()` that loops over the plan, synthesizes a `RenderArgs` per clip, and calls the existing `run::render`. Shared render flags are extracted into a `CommonRenderOpts` clap struct flattened into both `RenderArgs` and `BatchArgs`. The frame pipeline is untouched.

**Tech Stack:** Rust 2021 (workspace at repo root), clap 4 derive, chrono 0.4 (already a workspace dep), serde/serde_json (workspace deps), anyhow. Tests: `cargo test -p cycling-overlay`; integration tests use `assert_cmd` + `tempfile` (already dev-deps). ffmpeg/ffprobe on PATH for `#[cfg(feature = "ffmpeg-tests")]` tests only.

**Design doc:** `docs/plans/2026-08-29-batch-footage-sync-design.md` — read it first.

**Conventions to keep:**
- Run `cargo fmt --all` before every commit (pre-commit hook enforces it).
- Existing CLI flag names for `render` must not change — the GUI shells out to it (`gui/src-tauri/src/export.rs:77-96`).
- Exit codes: 0 ok, 1 usage/runtime, 2 parse, 3 ffmpeg (`crates/cli/src/main.rs::classify_error`).
- Every test run: `cargo test -p cycling-overlay 2>&1 | grep -E "^(test |test result|error)"`.

---

### Task 1: Extract `CommonRenderOpts` from `RenderArgs`

Refactor only — no behaviour change. Splits the flags that both `render` and `batch` need into one flattened struct.

**Files:**
- Modify: `crates/cli/src/args.rs` (struct `RenderArgs`, lines 49-110)
- Modify: `crates/cli/src/run.rs` (every `args.<field>` read of a moved field)

**Step 1: Run the full CLI test suite to record the baseline**

Run: `cargo test -p cycling-overlay 2>&1 | grep -E "^test result"`
Expected: all `ok`, 0 failed (unit + `dry_run` + `progress_json` integration tests).

**Step 2: Restructure the args**

Replace the `RenderArgs` struct in `crates/cli/src/args.rs` with:

```rust
/// Flags shared by `render` and `batch`: everything about *how* to render,
/// as opposed to *what time range* / *where to write*.
#[derive(clap::Args, Debug, Clone)]
pub struct CommonRenderOpts {
    /// Input activity file (GPX or FIT).
    #[arg(short, long)]
    pub input: PathBuf,

    /// Layout JSON file.
    #[arg(short, long)]
    pub layout: PathBuf,

    /// Frames per second. Overrides the layout's canvas.fps.
    #[arg(long)]
    pub fps: Option<u32>,

    /// Canvas size, e.g. 1920x1080. Overrides the layout's canvas.width/height.
    #[arg(long, value_parser = parse_size)]
    pub size: Option<(u32, u32)>,

    /// Number of render threads. Defaults to num_cpus::get().
    #[arg(long)]
    pub threads: Option<usize>,

    /// ProRes qscale (0 = lossless, 13 = aggressive). Default 11. Only
    /// applies to --codec prores4444.
    #[arg(long, default_value_t = 11)]
    pub qscale: u32,

    /// H.264/HEVC quality — CRF for libx264, CQ for NVENC. Lower = higher
    /// quality. Default 20. Only applies when codec is not prores4444.
    #[arg(long, default_value_t = 20)]
    pub crf: u32,

    /// Output codec. Non-ProRes codecs drop alpha and use a chromakey fill.
    #[arg(long, value_enum, default_value_t = Codec::Prores4444)]
    pub codec: Codec,

    /// Chromakey fill color (hex #rrggbb) used for non-alpha codecs.
    /// Defaults to magenta (#ff00ff), which almost never appears in real UI.
    #[arg(long, default_value = "#ff00ff")]
    pub chromakey: String,

    /// Parse + validate only; don't render.
    #[arg(long)]
    pub dry_run: bool,

    /// Emit one JSON line per progress event to stderr instead of a
    /// drawn progress bar. Used by the GUI to stream progress.
    #[arg(long, default_value_t = false)]
    pub progress_json: bool,
}

#[derive(clap::Args, Debug, Clone)]
pub struct RenderArgs {
    #[command(flatten)]
    pub common: CommonRenderOpts,

    /// Output video path (should end in .mov for ProRes 4444).
    #[arg(short, long)]
    pub output: PathBuf,

    /// Start time offset from activity start: HH:MM:SS, MM:SS, or seconds.
    #[arg(long, value_parser = parse_time_spec_cli)]
    pub from: Option<Duration>,

    /// End time offset from activity start. Defaults to activity end.
    #[arg(long, value_parser = parse_time_spec_cli)]
    pub to: Option<Duration>,
}
```

Note the ISO-timestamp mention is dropped from the `--from` doc comment (it was never implemented).

**Step 3: Fix the call sites**

In `crates/cli/src/main.rs`, change `if r.dry_run` to `if r.common.dry_run`.

In `crates/cli/src/run.rs`, `load_and_validate` and `render` read fields off `args`. Update every moved field to go through `args.common.`: `input`, `layout`, `size`, `fps`, `threads`, `progress_json`, `codec`, `chromakey`, `qscale`, `crf`. `args.output`, `args.from`, `args.to` stay as they are. Also in `dry_run`, `args.output` stays.

Run: `cargo build -p cycling-overlay 2>&1 | grep -E "^(error|warning)" -A5` and fix until clean.

**Step 4: Verify the tests still pass and the CLI surface is unchanged**

Run: `cargo test -p cycling-overlay 2>&1 | grep -E "^test result"`
Expected: same counts as Step 1, 0 failed.

Run: `cargo run -q -p cycling-overlay -- render --help | grep -E "^\s+-"`
Expected: every flag from before is still listed (`-i`, `-l`, `-o`, `--from`, `--to`, `--fps`, `--size`, `--threads`, `--qscale`, `--crf`, `--codec`, `--chromakey`, `--dry-run`, `--progress-json`).

**Step 5: Commit**

```bash
cargo fmt --all
git add crates/cli/src/args.rs crates/cli/src/run.rs crates/cli/src/main.rs
git commit -m "refactor(cli): extract CommonRenderOpts from RenderArgs"
```

---

### Task 2: `probe::parse_ffprobe_json` (pure parser)

**Files:**
- Create: `crates/cli/src/probe.rs`
- Modify: `crates/cli/src/main.rs` (add `mod probe;`)
- Modify: `crates/cli/Cargo.toml` (add `chrono.workspace = true`, `serde.workspace = true`)

**Step 1: Add dependencies**

In `crates/cli/Cargo.toml` under `[dependencies]` add:

```toml
chrono.workspace = true
serde.workspace = true
```

**Step 2: Write the failing tests**

Create `crates/cli/src/probe.rs` with the tests only (no implementation yet):

```rust
//! ffprobe wrapper: read clip duration + UTC creation time.

use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

/// What we need to know about one clip to place it on the activity timeline.
#[derive(Debug, Clone, PartialEq)]
pub struct ClipInfo {
    pub duration: Duration,
    pub creation_time: DateTime<Utc>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    /// Captured from `ffprobe -v error -print_format json
    /// -show_entries format=duration:format_tags=creation_time` on a
    /// DJI Osmo Action 4 clip.
    const OSMO_JSON: &str = r#"{
        "format": {
            "duration": "877.930667",
            "tags": {
                "creation_time": "2026-04-21T05:14:11.000000Z"
            }
        }
    }"#;

    #[test]
    fn parses_osmo_action_4_output() {
        let info = parse_ffprobe_json(OSMO_JSON).unwrap();
        assert_eq!(
            info.creation_time,
            Utc.with_ymd_and_hms(2026, 4, 21, 5, 14, 11).unwrap()
        );
        assert!((info.duration.as_secs_f64() - 877.930667).abs() < 1e-6);
    }

    #[test]
    fn missing_creation_time_is_an_error() {
        let json = r#"{"format":{"duration":"10.0","tags":{}}}"#;
        let err = parse_ffprobe_json(json).unwrap_err().to_string();
        assert!(err.contains("creation_time"), "got: {err}");
    }

    #[test]
    fn missing_tags_block_is_an_error() {
        let json = r#"{"format":{"duration":"10.0"}}"#;
        let err = parse_ffprobe_json(json).unwrap_err().to_string();
        assert!(err.contains("creation_time"), "got: {err}");
    }

    #[test]
    fn bad_timestamp_is_an_error() {
        let json = r#"{"format":{"duration":"10.0","tags":{"creation_time":"yesterday"}}}"#;
        let err = parse_ffprobe_json(json).unwrap_err().to_string();
        assert!(err.contains("creation_time"), "got: {err}");
    }

    #[test]
    fn bad_duration_is_an_error() {
        let json = r#"{"format":{"duration":"N/A","tags":{"creation_time":"2026-04-21T05:14:11Z"}}}"#;
        assert!(parse_ffprobe_json(json).is_err());
    }
}
```

Add `mod probe;` to `crates/cli/src/main.rs` after `mod pipeline;`.

**Step 3: Run tests to verify they fail**

Run: `cargo test -p cycling-overlay probe 2>&1 | grep -E "^(error|test result)" | head`
Expected: compile error `cannot find function parse_ffprobe_json`.

**Step 4: Write the implementation**

Insert between the `ClipInfo` struct and the tests module:

```rust
#[derive(Deserialize)]
struct FfprobeOut {
    format: FfprobeFormat,
}

#[derive(Deserialize)]
struct FfprobeFormat {
    duration: Option<String>,
    #[serde(default)]
    tags: FfprobeTags,
}

#[derive(Deserialize, Default)]
struct FfprobeTags {
    creation_time: Option<String>,
}

/// Parse the JSON produced by
/// `ffprobe -v error -print_format json -show_entries format=duration:format_tags=creation_time`.
pub fn parse_ffprobe_json(json: &str) -> Result<ClipInfo> {
    let out: FfprobeOut = serde_json::from_str(json).context("parsing ffprobe JSON")?;
    let dur_str = out
        .format
        .duration
        .ok_or_else(|| anyhow!("ffprobe reported no duration"))?;
    let secs: f64 = dur_str
        .parse()
        .map_err(|_| anyhow!("ffprobe duration is not a number: '{}'", dur_str))?;
    if !(secs.is_finite() && secs >= 0.0) {
        return Err(anyhow!("ffprobe duration out of range: {}", secs));
    }
    let ct_str = out.format.tags.creation_time.ok_or_else(|| {
        anyhow!("clip has no creation_time tag; cannot place it on the activity timeline")
    })?;
    let creation_time = DateTime::parse_from_rfc3339(&ct_str)
        .map_err(|e| anyhow!("unparseable creation_time '{}': {}", ct_str, e))?
        .with_timezone(&Utc);
    Ok(ClipInfo {
        duration: Duration::from_secs_f64(secs),
        creation_time,
    })
}

/// Run ffprobe on `clip` and return its duration + creation time.
pub fn probe_clip(clip: &Path) -> Result<ClipInfo> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_entries",
            "format=duration:format_tags=creation_time",
        ])
        .arg(clip)
        .output()
        .map_err(|e| anyhow!("failed to run ffprobe (is it on PATH?): {}", e))?;
    if !output.status.success() {
        return Err(anyhow!(
            "ffprobe failed on {:?}: {}",
            clip,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    parse_ffprobe_json(&String::from_utf8_lossy(&output.stdout))
        .with_context(|| format!("probing {:?}", clip))
}
```

`main.rs` will warn that `probe_clip` is unused until Task 5 — that's fine (`cargo build` warns, doesn't fail). If the pre-commit hook or CI treats warnings as errors, add `#[allow(dead_code)]` on `probe_clip` temporarily and remove it in Task 5.

**Step 5: Run tests to verify they pass**

Run: `cargo test -p cycling-overlay probe 2>&1 | grep -E "^(test |test result)"`
Expected: 5 `probe::tests::*` tests `ok`.

**Step 6: Commit**

```bash
cargo fmt --all
git add crates/cli/Cargo.toml Cargo.lock crates/cli/src/probe.rs crates/cli/src/main.rs
git commit -m "feat(cli): add ffprobe wrapper for clip duration + creation_time"
```

---

### Task 3: `batch::plan` (pure time mapping)

**Files:**
- Create: `crates/cli/src/batch.rs`
- Modify: `crates/cli/src/main.rs` (add `mod batch;`)

**Step 1: Write the failing tests**

Create `crates/cli/src/batch.rs`:

```rust
//! `batch` subcommand: one overlay per clip, aligned by UTC creation time.

use crate::probe::ClipInfo;
use chrono::{DateTime, Utc};
use std::path::PathBuf;
use std::time::Duration;

/// Why a clip will not be rendered.
#[derive(Debug, Clone, PartialEq)]
pub enum Skip {
    /// Clip ends before the activity starts, or starts after it ends.
    OutsideActivity,
    /// ffprobe failed; message is the error text.
    ProbeFailed(String),
}

/// One row of the batch plan.
#[derive(Debug, Clone, PartialEq)]
pub struct PlannedClip {
    pub clip: PathBuf,
    /// `creation_time + clock_offset`, i.e. the corrected UTC start.
    pub clip_start: Option<DateTime<Utc>>,
    pub clip_duration: Option<Duration>,
    pub action: Action,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Render {
        /// Activity-relative range to render.
        from: Duration,
        to: Duration,
        /// Where the overlay's frame 0 lands inside the clip. Non-zero only
        /// when the clip started before the activity.
        in_clip_offset: Duration,
    },
    Skip(Skip),
}

/// Map one probed clip onto the activity timeline.
///
/// `activity_start` / `activity_duration` describe the activity;
/// `clock_offset_s` is added to the clip's `creation_time` to correct camera
/// clock drift (may be negative).
pub fn plan_clip(
    clip: PathBuf,
    probed: Result<ClipInfo, String>,
    activity_start: DateTime<Utc>,
    activity_duration: Duration,
    clock_offset_s: f64,
) -> PlannedClip {
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn t0() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 4, 21, 5, 0, 0).unwrap()
    }
    const HOUR: Duration = Duration::from_secs(3600);

    fn info(start_offset_s: i64, dur_s: u64) -> Result<ClipInfo, String> {
        Ok(ClipInfo {
            creation_time: t0() + chrono::Duration::seconds(start_offset_s),
            duration: Duration::from_secs(dur_s),
        })
    }

    fn plan(probed: Result<ClipInfo, String>, offset: f64) -> PlannedClip {
        plan_clip(PathBuf::from("c.mp4"), probed, t0(), HOUR, offset)
    }

    #[test]
    fn fully_inside() {
        let p = plan(info(600, 300), 0.0);
        assert_eq!(
            p.action,
            Action::Render {
                from: Duration::from_secs(600),
                to: Duration::from_secs(900),
                in_clip_offset: Duration::ZERO,
            }
        );
        assert_eq!(p.clip_start, Some(t0() + chrono::Duration::seconds(600)));
        assert_eq!(p.clip_duration, Some(Duration::from_secs(300)));
    }

    #[test]
    fn straddles_activity_start() {
        // Clip starts 30 s before the ride, lasts 90 s.
        let p = plan(info(-30, 90), 0.0);
        assert_eq!(
            p.action,
            Action::Render {
                from: Duration::ZERO,
                to: Duration::from_secs(60),
                in_clip_offset: Duration::from_secs(30),
            }
        );
    }

    #[test]
    fn straddles_activity_end() {
        let p = plan(info(3500, 300), 0.0);
        assert_eq!(
            p.action,
            Action::Render {
                from: Duration::from_secs(3500),
                to: HOUR,
                in_clip_offset: Duration::ZERO,
            }
        );
    }

    #[test]
    fn entirely_before_is_skipped() {
        assert_eq!(plan(info(-500, 100), 0.0).action, Action::Skip(Skip::OutsideActivity));
    }

    #[test]
    fn entirely_after_is_skipped() {
        assert_eq!(plan(info(3600, 100), 0.0).action, Action::Skip(Skip::OutsideActivity));
    }

    #[test]
    fn ending_exactly_at_start_is_skipped() {
        assert_eq!(plan(info(-100, 100), 0.0).action, Action::Skip(Skip::OutsideActivity));
    }

    #[test]
    fn clock_offset_shifts_clip() {
        // Camera 2.5 s fast: subtract 2.5 s.
        let p = plan(info(600, 300), -2.5);
        assert_eq!(
            p.action,
            Action::Render {
                from: Duration::from_secs_f64(597.5),
                to: Duration::from_secs_f64(897.5),
                in_clip_offset: Duration::ZERO,
            }
        );
    }

    #[test]
    fn probe_failure_is_recorded() {
        let p = plan(Err("no creation_time".into()), 0.0);
        assert_eq!(p.action, Action::Skip(Skip::ProbeFailed("no creation_time".into())));
        assert_eq!(p.clip_start, None);
        assert_eq!(p.clip, PathBuf::from("c.mp4"));
    }
}
```

Add `mod batch;` to `crates/cli/src/main.rs`.

**Step 2: Run tests to verify they fail**

Run: `cargo test -p cycling-overlay batch 2>&1 | grep -E "^(test |test result)"`
Expected: 8 tests FAIL (panic `not yet implemented`).

**Step 3: Implement `plan_clip`**

Replace the `todo!()` body:

```rust
    let info = match probed {
        Ok(i) => i,
        Err(e) => {
            return PlannedClip {
                clip,
                clip_start: None,
                clip_duration: None,
                action: Action::Skip(Skip::ProbeFailed(e)),
            }
        }
    };
    let offset_ms = (clock_offset_s * 1000.0).round() as i64;
    let clip_start = info.creation_time + chrono::Duration::milliseconds(offset_ms);

    // Signed seconds from activity start to clip start / end.
    let from_s = (clip_start - activity_start).num_milliseconds() as f64 / 1000.0;
    let to_s = from_s + info.duration.as_secs_f64();
    let end_s = activity_duration.as_secs_f64();

    let action = if to_s <= 0.0 || from_s >= end_s {
        Action::Skip(Skip::OutsideActivity)
    } else {
        let from = from_s.max(0.0);
        let to = to_s.min(end_s);
        Action::Render {
            from: Duration::from_secs_f64(from),
            to: Duration::from_secs_f64(to),
            in_clip_offset: Duration::from_secs_f64((-from_s).max(0.0)),
        }
    };
    PlannedClip {
        clip,
        clip_start: Some(clip_start),
        clip_duration: Some(info.duration),
        action,
    }
```

**Step 4: Run tests to verify they pass**

Run: `cargo test -p cycling-overlay batch 2>&1 | grep -E "^(test |test result)"`
Expected: 8 `batch::tests::*` ok.

**Step 5: Commit**

```bash
cargo fmt --all
git add crates/cli/src/batch.rs crates/cli/src/main.rs
git commit -m "feat(cli): batch time-mapping planner"
```

---

### Task 4: Output naming + clip discovery

**Files:**
- Modify: `crates/cli/src/batch.rs`

**Step 1: Write the failing tests**

Append to the `tests` module in `batch.rs`:

```rust
    #[test]
    fn output_name_uses_stem_suffix_and_codec_ext() {
        use crate::args::Codec;
        let out_dir = PathBuf::from("out");
        let clip = PathBuf::from("footage/DJI_0004_D.MP4");
        assert_eq!(
            output_path(&out_dir, &clip, "_overlay", Codec::Prores4444),
            PathBuf::from("out/DJI_0004_D_overlay.mov")
        );
        assert_eq!(
            output_path(&out_dir, &clip, "_ov", Codec::H264Nvenc),
            PathBuf::from("out/DJI_0004_D_ov.mp4")
        );
    }

    #[test]
    fn discover_clips_from_directory_filters_and_sorts() {
        let tmp = tempfile::TempDir::new().unwrap();
        for name in ["b.MP4", "a.mp4", "c.mov", "notes.txt", "d.MOV"] {
            std::fs::write(tmp.path().join(name), b"").unwrap();
        }
        std::fs::create_dir(tmp.path().join("sub")).unwrap();
        std::fs::write(tmp.path().join("sub/e.mp4"), b"").unwrap();

        let clips = discover_clips(&[tmp.path().to_path_buf()]).unwrap();
        let names: Vec<String> = clips
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["a.mp4", "b.MP4", "c.mov", "d.MOV"]);
    }

    #[test]
    fn discover_clips_accepts_explicit_files() {
        let tmp = tempfile::TempDir::new().unwrap();
        let f = tmp.path().join("x.mp4");
        std::fs::write(&f, b"").unwrap();
        assert_eq!(discover_clips(&[f.clone()]).unwrap(), vec![f]);
    }

    #[test]
    fn discover_clips_rejects_missing_path() {
        assert!(discover_clips(&[PathBuf::from("does/not/exist.mp4")]).is_err());
    }
```

`tempfile` is already a dev-dependency of the CLI crate.

**Step 2: Run tests to verify they fail**

Run: `cargo test -p cycling-overlay batch 2>&1 | grep -E "^error" | head -3`
Expected: `cannot find function output_path` / `discover_clips`.

**Step 3: Implement**

Add to `batch.rs` (above the tests module), plus `use anyhow::{anyhow, Context, Result};` and `use crate::args::Codec;` at the top:

```rust
/// `<out_dir>/<clip stem><suffix>.<ext>` where ext follows the codec.
pub fn output_path(out_dir: &Path, clip: &Path, suffix: &str, codec: Codec) -> PathBuf {
    let stem = clip
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "clip".to_string());
    let ext = if codec.needs_chromakey() { "mp4" } else { "mov" };
    out_dir.join(format!("{}{}.{}", stem, suffix, ext))
}

/// Expand `--clips` inputs: each path is either a directory (scanned
/// non-recursively for .mp4/.mov, case-insensitive, sorted by name) or an
/// explicit clip file.
pub fn discover_clips(inputs: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for p in inputs {
        if p.is_dir() {
            let mut found: Vec<PathBuf> = std::fs::read_dir(p)
                .with_context(|| format!("reading clip directory {:?}", p))?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|f| f.is_file() && is_video_ext(f))
                .collect();
            found.sort();
            out.extend(found);
        } else if p.is_file() {
            out.push(p.clone());
        } else {
            return Err(anyhow!("clip path does not exist: {:?}", p));
        }
    }
    Ok(out)
}

fn is_video_ext(p: &Path) -> bool {
    matches!(
        p.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some("mp4") | Some("mov")
    )
}
```

Change the `use std::path::PathBuf;` line to `use std::path::{Path, PathBuf};`.

**Step 4: Run tests to verify they pass**

Run: `cargo test -p cycling-overlay batch 2>&1 | grep -E "^(test |test result)"`
Expected: 12 batch tests ok.

**Step 5: Commit**

```bash
cargo fmt --all
git add crates/cli/src/batch.rs
git commit -m "feat(cli): batch output naming + clip discovery"
```

---

### Task 5: `BatchArgs`, plan table, manifest, and the render loop

This wires everything into a working `batch` subcommand. Testing is via `--dry-run` integration test (no ffprobe needed? — it *is* needed to probe; so the integration test generates clips with ffmpeg and is gated behind `ffmpeg-tests`). The pure parts (table formatting, manifest JSON) get unit tests.

**Files:**
- Modify: `crates/cli/src/args.rs` (add `BatchArgs`, `Command::Batch`)
- Modify: `crates/cli/src/run.rs` (extract `load_activity`)
- Modify: `crates/cli/src/batch.rs` (add `run`, table, manifest)
- Modify: `crates/cli/src/main.rs` (dispatch)

**Step 1: Add `BatchArgs`**

In `crates/cli/src/args.rs`, extend the enum and add the struct:

```rust
#[derive(Subcommand, Debug)]
pub enum Command {
    /// Render an overlay video for the given time range.
    Render(RenderArgs),
    /// Render one overlay per video clip, aligned by each clip's UTC
    /// creation_time (read with ffprobe).
    Batch(BatchArgs),
}

#[derive(clap::Args, Debug, Clone)]
pub struct BatchArgs {
    #[command(flatten)]
    pub common: CommonRenderOpts,

    /// Clip directory (scanned non-recursively for .mp4/.mov) and/or
    /// explicit clip files. Repeatable.
    #[arg(long, required = true, num_args = 1..)]
    pub clips: Vec<PathBuf>,

    /// Where to write overlays. Defaults to the directory of each clip.
    #[arg(long)]
    pub output_dir: Option<PathBuf>,

    /// Seconds added to every clip's creation_time to correct camera clock
    /// drift. Negative if the camera runs fast. Default 0.
    #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
    pub clock_offset: f64,

    /// Appended to the clip's file stem to form the overlay name.
    #[arg(long, default_value = "_overlay")]
    pub suffix: String,
}
```

**Step 2: Extract `load_activity` in `run.rs`**

Replace step 1 of `load_and_validate` (the `let mut activity = match input_ext…` block, through `activity.prepare();`) with:

```rust
    let activity = load_activity(&args.common.input)?;
```

and add above `load_and_validate`:

```rust
/// Load a GPX or FIT file by extension and compute derived metrics.
pub fn load_activity(path: &std::path::Path) -> Result<Activity> {
    let input_ext = path
        .extension()
        .and_then(|e| e.to_str())
        .ok_or_else(|| anyhow!("input file has no extension: {:?}", path))?
        .to_ascii_lowercase();
    let mut activity = match input_ext.as_str() {
        "gpx" => load_gpx(path).with_context(|| format!("loading GPX {:?}", path))?,
        "fit" => load_fit(path).with_context(|| format!("loading FIT {:?}", path))?,
        other => {
            return Err(anyhow!(
                "unsupported input extension '{}'; use .gpx or .fit",
                other
            ))
        }
    };
    activity.prepare();
    Ok(activity)
}
```

Run: `cargo test -p cycling-overlay 2>&1 | grep -E "^test result"` — all still ok.

**Step 3: Write failing unit tests for the table and manifest**

Append to the `tests` module in `batch.rs`:

```rust
    fn sample_plan() -> Vec<PlannedClip> {
        vec![
            plan_clip(PathBuf::from("f/DJI_0004_D.MP4"), info(69, 878), t0(), HOUR, 0.0),
            plan_clip(PathBuf::from("f/DJI_0123_D.MP4"), info(-9000, 384), t0(), HOUR, 0.0),
            plan_clip(PathBuf::from("f/bad.mp4"), Err("boom".into()), t0(), HOUR, 0.0),
        ]
    }

    #[test]
    fn table_lists_every_clip_with_status() {
        let s = format_plan_table(t0(), HOUR, &sample_plan());
        assert!(s.contains("2026-04-21T05:00:00Z"), "{s}");
        assert!(s.contains("DJI_0004_D.MP4"), "{s}");
        assert!(s.contains("00:01:09"), "{s}"); // from
        assert!(s.contains("00:15:47"), "{s}"); // to
        assert!(s.contains("render"), "{s}");
        assert!(s.contains("skip: outside activity"), "{s}");
        assert!(s.contains("error: boom"), "{s}");
    }

    #[test]
    fn manifest_json_round_trips_status() {
        let plan = sample_plan();
        let outcomes = vec![
            Outcome::Rendered(PathBuf::from("o/DJI_0004_D_overlay.mov")),
            Outcome::Skipped("outside activity".into()),
            Outcome::Failed("boom".into()),
        ];
        let json = manifest_json(t0(), HOUR, 0.0, &plan, &outcomes);
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["clock_offset_s"], 0.0);
        assert_eq!(v["clips"].as_array().unwrap().len(), 3);
        assert_eq!(v["clips"][0]["status"], "rendered");
        assert_eq!(v["clips"][0]["from_s"], 69.0);
        assert_eq!(v["clips"][0]["to_s"], 947.0);
        assert_eq!(v["clips"][0]["in_clip_offset_s"], 0.0);
        assert_eq!(v["clips"][0]["output"], "o/DJI_0004_D_overlay.mov");
        assert_eq!(v["clips"][1]["status"], "skipped");
        assert_eq!(v["clips"][2]["status"], "failed");
        assert_eq!(v["clips"][2]["error"], "boom");
    }

    #[test]
    fn hms_formats_whole_and_fractional_seconds() {
        assert_eq!(hms(Duration::from_secs(69)), "00:01:09");
        assert_eq!(hms(Duration::from_secs_f64(3723.5)), "01:02:03.500");
    }
```

Run: `cargo test -p cycling-overlay batch 2>&1 | grep -E "^error" | head -3`
Expected: `cannot find function format_plan_table` etc.

**Step 4: Implement table, manifest, `hms`**

Add to `batch.rs`:

```rust
/// Per-clip result after the render loop.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Rendered(PathBuf),
    Skipped(String),
    Failed(String),
}

/// `HH:MM:SS`, with `.mmm` appended only when there is a fractional part.
pub fn hms(d: Duration) -> String {
    let total_ms = d.as_millis();
    let ms = total_ms % 1000;
    let s = total_ms / 1000;
    let base = format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60);
    if ms == 0 {
        base
    } else {
        format!("{}.{:03}", base, ms)
    }
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.display().to_string())
}

fn status_text(a: &Action) -> String {
    match a {
        Action::Render { .. } => "render".into(),
        Action::Skip(Skip::OutsideActivity) => "skip: outside activity".into(),
        Action::Skip(Skip::ProbeFailed(e)) => format!("error: {}", e),
    }
}

/// Human-readable plan, printed before rendering and by --dry-run.
pub fn format_plan_table(
    activity_start: DateTime<Utc>,
    activity_duration: Duration,
    plan: &[PlannedClip],
) -> String {
    let fmt = "%Y-%m-%dT%H:%M:%SZ";
    let end = activity_start + chrono::Duration::milliseconds(activity_duration.as_millis() as i64);
    let mut s = format!(
        "activity: {} -> {} ({})\n",
        activity_start.format(fmt),
        end.format(fmt),
        hms(activity_duration)
    );
    let name_w = plan
        .iter()
        .map(|p| file_name(&p.clip).len())
        .max()
        .unwrap_or(4)
        .max(4);
    s += &format!(
        "{:<name_w$}  {:<9}  {:<12}  {:<12}  {:<14}  status\n",
        "clip", "utc start", "from", "to", "in-clip offset"
    );
    for p in plan {
        let start = p
            .clip_start
            .map(|t| t.format("%H:%M:%SZ").to_string())
            .unwrap_or_else(|| "-".into());
        let (from, to, off) = match &p.action {
            Action::Render {
                from,
                to,
                in_clip_offset,
            } => (hms(*from), hms(*to), hms(*in_clip_offset)),
            _ => ("-".into(), "-".into(), "-".into()),
        };
        s += &format!(
            "{:<name_w$}  {:<9}  {:<12}  {:<12}  {:<14}  {}\n",
            file_name(&p.clip),
            start,
            from,
            to,
            off,
            status_text(&p.action)
        );
    }
    s
}

/// JSON manifest written next to the outputs after the loop.
pub fn manifest_json(
    activity_start: DateTime<Utc>,
    activity_duration: Duration,
    clock_offset_s: f64,
    plan: &[PlannedClip],
    outcomes: &[Outcome],
) -> String {
    use serde_json::{json, Value};
    let clips: Vec<Value> = plan
        .iter()
        .zip(outcomes)
        .map(|(p, o)| {
            let mut v = json!({
                "clip": p.clip.to_string_lossy(),
                "clip_start_utc": p.clip_start.map(|t| t.to_rfc3339()),
                "clip_duration_s": p.clip_duration.map(|d| d.as_secs_f64()),
            });
            if let Action::Render { from, to, in_clip_offset } = &p.action {
                v["from_s"] = json!(from.as_secs_f64());
                v["to_s"] = json!(to.as_secs_f64());
                v["in_clip_offset_s"] = json!(in_clip_offset.as_secs_f64());
            }
            match o {
                Outcome::Rendered(out) => {
                    v["status"] = json!("rendered");
                    v["output"] = json!(out.to_string_lossy());
                }
                Outcome::Skipped(why) => {
                    v["status"] = json!("skipped");
                    v["reason"] = json!(why);
                }
                Outcome::Failed(err) => {
                    v["status"] = json!("failed");
                    v["error"] = json!(err);
                }
            }
            v
        })
        .collect();
    let doc = json!({
        "activity_start_utc": activity_start.to_rfc3339(),
        "activity_duration_s": activity_duration.as_secs_f64(),
        "clock_offset_s": clock_offset_s,
        "clips": clips,
    });
    serde_json::to_string_pretty(&doc).expect("manifest serializes")
}
```

Note: on Windows `to_string_lossy()` keeps backslashes; the manifest test uses forward-slash literals built via `PathBuf::from("o/…")`, which round-trips unchanged, so the assertion holds on all platforms.

Run: `cargo test -p cycling-overlay batch 2>&1 | grep -E "^(test |test result)"`
Expected: 15 batch tests ok.

**Step 5: Implement `batch::run` and dispatch**

Add to `batch.rs`:

```rust
use crate::args::{BatchArgs, RenderArgs};
use crate::probe::probe_clip;
use crate::run::{load_activity, render};

/// Entry point for `cycling-overlay batch`.
pub fn run(args: &BatchArgs) -> Result<()> {
    let activity = load_activity(&args.common.input)?;
    let start = activity.start_time;
    let dur = activity.duration();
    drop(activity); // render() reloads per clip; keep memory flat.

    let clips = discover_clips(&args.clips)?;
    if clips.is_empty() {
        return Err(anyhow!("no .mp4/.mov clips found in {:?}", args.clips));
    }

    let plan: Vec<PlannedClip> = clips
        .into_iter()
        .map(|c| {
            let probed = probe_clip(&c).map_err(|e| format!("{:#}", e));
            plan_clip(c, probed, start, dur, args.clock_offset)
        })
        .collect();

    print!("{}", format_plan_table(start, dur, &plan));
    if args.common.dry_run {
        return Ok(());
    }

    let total = plan
        .iter()
        .filter(|p| matches!(p.action, Action::Render { .. }))
        .count();
    let mut outcomes = Vec::with_capacity(plan.len());
    let mut done = 0usize;
    for p in &plan {
        let (from, to) = match &p.action {
            Action::Render { from, to, .. } => (*from, *to),
            Action::Skip(Skip::OutsideActivity) => {
                outcomes.push(Outcome::Skipped("outside activity".into()));
                continue;
            }
            Action::Skip(Skip::ProbeFailed(e)) => {
                outcomes.push(Outcome::Failed(e.clone()));
                continue;
            }
        };
        done += 1;
        let out_dir = args
            .output_dir
            .clone()
            .or_else(|| p.clip.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."));
        std::fs::create_dir_all(&out_dir)
            .with_context(|| format!("creating output dir {:?}", out_dir))?;
        let output = output_path(&out_dir, &p.clip, &args.suffix, args.common.codec);

        if args.common.progress_json {
            eprintln!(
                r#"{{"type":"clip","index":{},"total":{},"clip":{}}}"#,
                done,
                total,
                serde_json::to_string(&file_name(&p.clip)).unwrap()
            );
        } else {
            eprintln!(
                "[{}/{}] {} -> {}",
                done,
                total,
                file_name(&p.clip),
                output.display()
            );
        }

        let rargs = RenderArgs {
            common: args.common.clone(),
            output: output.clone(),
            from: Some(from),
            to: Some(to),
        };
        match render(&rargs) {
            Ok(()) => outcomes.push(Outcome::Rendered(output)),
            Err(e) => {
                eprintln!("error: {:#}", e);
                outcomes.push(Outcome::Failed(format!("{:#}", e)));
            }
        }
    }

    // Manifest goes to --output-dir, or next to the first clip.
    let manifest_dir = args
        .output_dir
        .clone()
        .or_else(|| plan.first().and_then(|p| p.clip.parent().map(Path::to_path_buf)))
        .unwrap_or_else(|| PathBuf::from("."));
    let manifest_path = manifest_dir.join("batch-manifest.json");
    std::fs::write(
        &manifest_path,
        manifest_json(start, dur, args.clock_offset, &plan, &outcomes),
    )
    .with_context(|| format!("writing {:?}", manifest_path))?;

    let failed: Vec<&Outcome> = outcomes
        .iter()
        .filter(|o| matches!(o, Outcome::Failed(_)))
        .collect();
    let rendered = outcomes
        .iter()
        .filter(|o| matches!(o, Outcome::Rendered(_)))
        .count();
    eprintln!(
        "batch: {} rendered, {} skipped, {} failed; manifest at {}",
        rendered,
        outcomes.len() - rendered - failed.len(),
        failed.len(),
        manifest_path.display()
    );
    if failed.is_empty() {
        Ok(())
    } else {
        Err(anyhow!("{} clip(s) failed; see manifest", failed.len()))
    }
}
```

In `crates/cli/src/main.rs`, add the match arm:

```rust
        Command::Batch(b) => match batch::run(&b) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("error: {:?}", e);
                classify_error(&e)
            }
        },
```

Remove any temporary `#[allow(dead_code)]` from Task 2.

Run: `cargo build -p cycling-overlay 2>&1 | grep -E "^(error|warning)" -A5` — must be clean (no warnings).

**Step 6: Manual smoke test with real footage**

Run (from the worktree root; adjust paths if needed):

```bash
cargo run -q --release -p cycling-overlay -- batch \
  --input "C:/Users/sp4ghet/Documents/1Git/sp4ghet/gpx-overlay/example/Returning_my_friend_s_bike_since_he_s_back_from_Australia.gpx" \
  --layout examples/layout-cycling.json \
  --clips "C:/Users/sp4ghet/Videos/Video Editing/Projects/arakawa 2026/Footage" \
  --dry-run
```

Expected output (values from the design doc):

```
activity: 2026-04-21T05:13:02Z -> 2026-04-21T07:44:55Z (02:31:53)
clip                           utc start  from  to  in-clip offset  status
DJI_20260421141409_0004_D.MP4  05:14:11Z  00:01:09  00:15:46.930  00:00:00  render
DJI_20260421143030_0005_D.MP4  05:30:31Z  00:17:29  00:43:32.093  00:00:00  render
DJI_20260828064723_0123_D.MP4  21:47:24Z  -  -  -  skip: outside activity
DJI_20260828070005_0124_D.MP4  22:00:05Z  -  -  -  skip: outside activity
DJI_20260828074922_0127_D.MP4  22:49:23Z  -  -  -  skip: outside activity
```

(column padding will differ; check the numbers.) Exit code 0.

**Step 7: Commit**

```bash
cargo fmt --all
git add crates/cli/src
git commit -m "feat(cli): add batch subcommand (overlay per clip by UTC creation_time)"
```

---

### Task 6: Integration test (ffmpeg-gated)

**Files:**
- Create: `crates/cli/tests/batch.rs`

**Step 1: Write the test**

```rust
#![cfg(feature = "ffmpeg-tests")]

//! End-to-end: synthesize two tiny clips with known creation_time, run
//! `batch` against examples/short.gpx (2024-06-01T06:00:00Z → 06:00:19Z),
//! and check the outputs + manifest.

use assert_cmd::Command;
use std::path::{Path, PathBuf};
use std::process::Command as Proc;

fn workspace_root() -> PathBuf {
    let p = std::env::current_dir().unwrap();
    p.parent().unwrap().parent().unwrap().to_path_buf()
}

/// 16x16 black clip, `secs` long, stamped with `creation_time`.
fn make_clip(path: &Path, secs: f64, creation_time: &str) {
    let st = Proc::new("ffmpeg")
        .args([
            "-y", "-v", "error", "-f", "lavfi", "-i",
            &format!("color=c=black:s=16x16:r=10:d={secs}"),
            "-metadata", &format!("creation_time={creation_time}"),
            "-c:v", "libx264", "-pix_fmt", "yuv420p",
        ])
        .arg(path)
        .status()
        .expect("ffmpeg runs");
    assert!(st.success());
}

fn probe_duration(path: &Path) -> f64 {
    let out = Proc::new("ffprobe")
        .args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"])
        .arg(path)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
}

#[test]
fn batch_renders_one_overlay_per_clip_and_writes_manifest() {
    let ws = workspace_root();
    let tmp = tempfile::TempDir::new().unwrap();
    let clips = tmp.path().join("clips");
    std::fs::create_dir(&clips).unwrap();

    // Inside: 06:00:05 → 06:00:09. Straddles end: 06:00:15 → 06:00:25 (clipped to 19).
    // Outside: 07:00:00.
    make_clip(&clips.join("inside.mp4"), 4.0, "2024-06-01T06:00:05Z");
    make_clip(&clips.join("late.mp4"), 10.0, "2024-06-01T06:00:15Z");
    make_clip(&clips.join("outside.mp4"), 2.0, "2024-06-01T07:00:00Z");

    let out = tmp.path().join("out");
    Command::cargo_bin("cycling-overlay")
        .unwrap()
        .args([
            "batch",
            "--input", ws.join("examples/short.gpx").to_str().unwrap(),
            "--layout", ws.join("examples/layout.json").to_str().unwrap(),
            "--clips", clips.to_str().unwrap(),
            "--output-dir", out.to_str().unwrap(),
            "--codec", "h264",
            "--fps", "10",
        ])
        .assert()
        .success();

    let inside = out.join("inside_overlay.mp4");
    let late = out.join("late_overlay.mp4");
    assert!(inside.exists());
    assert!(late.exists());
    assert!(!out.join("outside_overlay.mp4").exists());
    assert!((probe_duration(&inside) - 4.0).abs() < 0.2);
    assert!((probe_duration(&late) - 4.0).abs() < 0.2); // 15 → 19

    let manifest: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(out.join("batch-manifest.json")).unwrap())
            .unwrap();
    let statuses: Vec<&str> = manifest["clips"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["status"].as_str().unwrap())
        .collect();
    assert_eq!(statuses, vec!["rendered", "rendered", "skipped"]);
    assert_eq!(manifest["clips"][0]["from_s"], 5.0);
}
```

If `examples/layout.json` declares a canvas larger than you'd like for a test, pass `--size` matching its canvas anyway — `--size` must equal the layout's declared size or widget rect validation fails (see README "Known limitations").

**Step 2: Run it**

Run: `cargo test -p cycling-overlay --features ffmpeg-tests --test batch 2>&1 | grep -E "^(test |test result|error|thread)"`
Expected: 1 test ok. If `h264` (libx264) is missing from your ffmpeg build the test will fail at render — switch to `--codec prores4444` and `.mov` names.

**Step 3: Commit**

```bash
cargo fmt --all
git add crates/cli/tests/batch.rs
git commit -m "test(cli): end-to-end batch test with synthesized clips"
```

---

### Task 7: Docs

**Files:**
- Modify: `README.md` (after the "### Useful flags" table, before "## Layouts")

**Step 1: Add a section**

```markdown
### Matching overlays to footage (`batch`)

If your ride is longer than your footage, let the tool align overlays to each clip instead of computing `--from/--to` by hand. `batch` reads every clip's UTC `creation_time` with `ffprobe`, maps it onto the activity, and renders one overlay per clip whose first frame is the clip's first frame:

```sh
./target/release/cycling-overlay batch \
    --input ride.gpx --layout examples/layout-cycling.json \
    --clips /path/to/footage --output-dir /path/to/overlays \
    --codec hevc_nvenc --dry-run        # drop --dry-run to render
```

- Outputs are named `<clip stem>_overlay.<ext>` (`--suffix` to change).
- `--clock-offset <secs>` corrects camera clock drift (negative if the camera runs fast). Check one clip in your editor, set the offset once, re-run.
- Clips outside the activity are skipped; clips that start before it are rendered from activity start and the printed **in-clip offset** tells you where to place the overlay on the clip. `batch-manifest.json` in the output dir records everything.
- Verified with DJI Osmo Action 4 (its `creation_time` is true UTC). Cameras that write local time need `--clock-offset` set to the timezone offset in seconds.
```

**Step 2: Commit**

```bash
git add README.md
git commit -m "docs: document batch subcommand"
```

---

### Task 8: Final verification

**Step 1:** `cargo fmt --all -- --check && cargo clippy -p cycling-overlay 2>&1 | grep -E "^(warning|error)" ; cargo test --workspace 2>&1 | grep -E "^test result"`
Expected: no clippy warnings in new code; all suites ok.

**Step 2:** Re-run the Task 5 Step 6 dry run on real footage, then a real render of a single clip to confirm end-to-end:

```bash
cargo run -q --release -p cycling-overlay -- batch \
  --input ".../Returning_my_friend_s_bike_since_he_s_back_from_Australia.gpx" \
  --layout examples/layout-cycling.json \
  --clips ".../Footage/DJI_20260421141409_0004_D.MP4" \
  --output-dir "<scratch dir>" --codec h264_nvenc
```

Expected: `[1/1] DJI_… -> …_overlay.mp4`, progress bar, `batch: 1 rendered, 0 skipped, 0 failed`, exit 0, output duration ≈ 877.9 s.

**Step 3:** Use superpowers:finishing-a-development-branch.
