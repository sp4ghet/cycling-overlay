# GUI Sync Mode Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add a "Sync" mode to the Tauri GUI that shows a video clip under the overlay preview and lets the user nudge a clock offset until the two agree, then copy `--clock-offset <n>` for the CLI's `batch` subcommand.

**Architecture:** Backend gains two Tauri commands in `gui/src-tauri/src/clip.rs` (`probe_clip` via ffprobe, `clip_frame` via ffmpeg → PNG data URL), exposes the activity's UTC start in `ActivityInfo`, and persists `sync_clip_path` / `clock_offset_seconds` in the session. Frontend adds pure mapping helpers (`sync.ts`), sync stores, a `<SyncStrip>` (clip picker + offset nudger + copy) and `<ClipSeekbar>`, and layers the clip (HTML5 `<video>` when decodable, else an ffmpeg still) beneath the existing overlay `<img>` in `PreviewPane`. Every offset/clip-time change re-renders only the overlay through the existing `preview_frame` command.

**Tech Stack:** Rust (Tauri 2, serde, std::process), Svelte 4 + TypeScript, Vitest (jsdom), ffmpeg/ffprobe on PATH.

**Design doc:** `docs/plans/2026-08-31-gui-sync-offset-design.md` — read it first.

**Conventions:**
- Work in the worktree `.worktrees/gui-sync-offset` (branch `feature/gui-sync-offset`).
- Rust: `cargo fmt --all`; `cargo test -p cycling-overlay-gui`; `cargo clippy -p cycling-overlay-gui` — new code must add no warnings (one pre-existing dead-code warning in `state.rs` is known).
- Frontend (run from `gui/`): `npm test` (vitest), `npm run check` (svelte-check), `npm run format` (prettier, enforced by the pre-commit hook for `gui/**`).
- Commit messages end with `Co-Authored-By: Claude Fable 5 <noreply@anthropic.com>`.
- Tauri commands receive camelCase args from `invoke` and map them to snake_case Rust params automatically.
- The GUI cannot import the CLI crate (binary-only); `probe` logic is re-implemented here deliberately.

**Deviations during execution** (the tasks below are the plan as written; the code is the truth):
- `clip_frame` has no `accurate` parameter: a single input-side `-ss` is frame-accurate on modern ffmpeg, and the two-stage seek measured 1.7 s at 1920 px on 4K HEVC. It returns JPEG (`-c:v mjpeg -q:v 3`, `data:image/jpeg;base64,…`), not PNG, and is an `async` command (ffmpeg on `spawn_blocking`). `clipFrame` in `tauri.ts` mirrors this: `(path, tSeconds, downscaleWidth, ffmpegPathOverride)`.
- `probe_clip` takes a `tauri::AppHandle` and grants asset-protocol scope for the path (`asset_protocol_scope().allow_file`); `tauri.conf.json` enables `assetProtocol` with no static scope. Session restore therefore re-probes rather than reusing cached `ClipInfo`.
- `quiet_command` (no console window on Windows) and `tool_name` live in `binary.rs`, shared by `clip.rs`; the plan had `tool_name` private to `clip.rs`.
- `clip::fmt_utc` formats every IPC timestamp as RFC 3339 with milliseconds (`.000Z`), used for both `ClipInfo.creation_time_utc` and `ActivityInfo.start_time_utc`.
- `createLatestWins` gained a `serial` option (one fetch in flight, newest pending args win); `clip-frame-dispatcher.ts` uses it so ffmpeg never fans out. Release-width stills are scaled to the layout width, not native.
- `loadSyncClip` lives in `gui/src/lib/sync-actions.ts` (the Task 6 note's "do that" option) and is called by both `SyncStrip` and `App` restore.
- The `<video>` metadata timeout is a `use:metadataTimeout` element-mount action, and the element is `{#key $syncClip}`-remounted so re-picking the same path re-runs the probe. Stills is the default display mode; `video` is only set on `loadedmetadata` with `videoWidth > 0`.
- Polish after Task 7 (`a925c10`): the display-mode badge is a click toggle `video` ⇄ `stills`, enabled only once the `<video>` reported metadata (`videoAvailable` store) — escape hatch for HEVC that decodes black; session restore only probes (`loadSyncClip(path, { fetchFrame: false })`) and the first still is fetched lazily when Sync is ticked; clip scrubbing commits `clipT` at most every 100 ms and renders the overlay downscaled while dragging (`clipDragging` store); unticking Sync restores the pre-Sync seekbar position.
- Final counts: 41 vitest tests (7 files); 28 cargo tests in `cycling-overlay-gui` plus 1 `#[ignore]`d real-ffmpeg smoke test.

---

### Task 1: Expose activity start time + session fields (backend)

**Files:**
- Modify: `gui/src-tauri/src/state.rs` (`ActivityInfo`, `load_activity`)
- Modify: `gui/src-tauri/src/session.rs` (`SessionState`, `Default`, tests)
- Modify: `gui/src/lib/types.ts` (`SessionState`, `ActivityInfo`)
- Modify: `gui/src/lib/stores.ts` (`defaultSession`)

**Step 1: Write the failing Rust test** — append to `session.rs` tests:

```rust
    #[test]
    fn sync_fields_default_and_round_trip() {
        let d = SessionState::default();
        assert_eq!(d.sync_clip_path, None);
        assert_eq!(d.clock_offset_seconds, 0.0);
        let s = load_from_str(r#"{"sync_clip_path":"C:/x.mp4","clock_offset_seconds":-1.5}"#).unwrap();
        assert_eq!(s.sync_clip_path, Some(PathBuf::from("C:/x.mp4")));
        assert_eq!(s.clock_offset_seconds, -1.5);
        let back = load_from_str(&to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
    }
```

**Step 2: Run it** — `cargo test -p cycling-overlay-gui session 2>&1 | grep -E "^(error|test result)" | head -3` → compile error (no such fields).

**Step 3: Implement** — in `SessionState` add after `ffmpeg_path_override`:

```rust
    /// Clip loaded in the preview's Sync mode (persisted so the comparison
    /// survives restarts).
    pub sync_clip_path: Option<PathBuf>,
    /// Camera clock offset in seconds, i.e. the value for `batch --clock-offset`.
    pub clock_offset_seconds: f64,
```
and in `Default`: `sync_clip_path: None, clock_offset_seconds: 0.0,`.

In `state.rs`, add `pub start_time_utc: String,` to `ActivityInfo` and set it in `load_activity` with `start_time_utc: activity.start_time.to_rfc3339(),` (the `DateTime` inherent method needs no extra import; if the compiler wants the `chrono` crate in scope add `chrono.workspace = true` to `gui/src-tauri/Cargo.toml`).

Frontend mirrors — `types.ts`: add `start_time_utc: string;` to `ActivityInfo` and `sync_clip_path: string | null; clock_offset_seconds: number;` to `SessionState`. `stores.ts` `defaultSession`: add `sync_clip_path: null, clock_offset_seconds: 0,`.

**Step 4: Verify** — `cargo test -p cycling-overlay-gui 2>&1 | grep -E "^test result"` all ok; `cd gui && npm run check` clean; `npm test` 14 passing.

**Step 5: Commit**
```
cargo fmt --all && (cd gui && npm run format >/dev/null)
git add gui/src-tauri/src/state.rs gui/src-tauri/src/session.rs gui/src/lib/types.ts gui/src/lib/stores.ts
git commit -m "feat(gui): expose activity start time; persist sync clip + clock offset"
```

---

### Task 2: `clip.rs` — ffprobe parser + `probe_clip` command

**Files:**
- Create: `gui/src-tauri/src/clip.rs`
- Modify: `gui/src-tauri/src/main.rs` (`mod clip;`, register `clip::probe_clip`)

**Step 1: Write the failing tests** — create `clip.rs` with the types and tests only:

```rust
//! Clip inspection for the preview's Sync mode: ffprobe metadata and
//! ffmpeg single-frame extraction.

use base64::Engine;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::binary;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ClipInfo {
    pub duration_seconds: f64,
    /// RFC 3339 UTC, e.g. `2026-08-29T21:22:05+00:00`.
    pub creation_time_utc: String,
    pub video_codec: Option<String>,
    pub pix_fmt: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Captured from a DJI Osmo Action 4 clip.
    const OSMO: &str = r#"{
      "streams": [
        {"codec_name": "hevc", "pix_fmt": "yuv420p10le"},
        {"codec_name": "aac"}
      ],
      "format": {
        "duration": "37.954583",
        "tags": {"creation_time": "2026-08-27T22:00:05.000000Z"}
      }
    }"#;

    #[test]
    fn parses_osmo_output() {
        let c = parse_ffprobe_json(OSMO).unwrap();
        assert!((c.duration_seconds - 37.954583).abs() < 1e-6);
        assert_eq!(c.creation_time_utc, "2026-08-27T22:00:05+00:00");
        assert_eq!(c.video_codec.as_deref(), Some("hevc"));
        assert_eq!(c.pix_fmt.as_deref(), Some("yuv420p10le"));
    }

    #[test]
    fn local_offset_is_normalised_to_utc() {
        let json = r#"{"streams":[],"format":{"duration":"1","tags":{"creation_time":"2026-08-30T07:00:05+09:00"}}}"#;
        let c = parse_ffprobe_json(json).unwrap();
        assert_eq!(c.creation_time_utc, "2026-08-29T22:00:05+00:00");
    }

    #[test]
    fn missing_creation_time_is_error() {
        let json = r#"{"streams":[],"format":{"duration":"1","tags":{}}}"#;
        let err = parse_ffprobe_json(json).unwrap_err();
        assert!(err.contains("creation_time"), "{err}");
    }

    #[test]
    fn bad_duration_is_error() {
        let json = r#"{"streams":[],"format":{"duration":"N/A","tags":{"creation_time":"2026-08-27T22:00:05Z"}}}"#;
        assert!(parse_ffprobe_json(json).unwrap_err().contains("duration"));
    }

    #[test]
    fn ffprobe_sibling_of_ffmpeg_override() {
        let dir = tempfile::tempdir().unwrap();
        let ffmpeg = dir.path().join(if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" });
        let ffprobe = dir.path().join(if cfg!(windows) { "ffprobe.exe" } else { "ffprobe" });
        std::fs::File::create(&ffmpeg).unwrap();
        std::fs::File::create(&ffprobe).unwrap();
        assert_eq!(ffprobe_override_from(Some(&ffmpeg)), Some(ffprobe));
        assert_eq!(ffprobe_override_from(None), None);
    }
}
```
Add `mod clip;` to `main.rs` (alphabetical: after `mod binary;`).

`chrono` is needed for RFC3339 parsing: add `chrono.workspace = true` to `gui/src-tauri/Cargo.toml` `[dependencies]` (the workspace already declares it with the `serde` feature).

**Step 2: Run** — `cargo test -p cycling-overlay-gui clip 2>&1 | grep -E "^error" | head -3` → missing `parse_ffprobe_json` / `ffprobe_override_from`.

**Step 3: Implement** — insert between `ClipInfo` and the tests:

```rust
#[derive(Deserialize)]
struct Probe {
    #[serde(default)]
    streams: Vec<ProbeStream>,
    format: ProbeFormat,
}
#[derive(Deserialize)]
struct ProbeStream {
    codec_name: Option<String>,
    pix_fmt: Option<String>,
}
#[derive(Deserialize)]
struct ProbeFormat {
    duration: Option<String>,
    #[serde(default)]
    tags: ProbeTags,
}
#[derive(Deserialize, Default)]
struct ProbeTags {
    creation_time: Option<String>,
}

/// Parse the JSON from
/// `ffprobe -v error -print_format json -show_entries format=duration:format_tags=creation_time:stream=codec_name,pix_fmt`.
pub fn parse_ffprobe_json(json: &str) -> Result<ClipInfo, String> {
    let p: Probe = serde_json::from_str(json).map_err(|e| format!("ffprobe JSON: {}", e))?;
    let dur_str = p.format.duration.ok_or("ffprobe reported no duration")?;
    let duration_seconds: f64 = dur_str
        .parse()
        .ok()
        .filter(|d: &f64| d.is_finite() && *d >= 0.0)
        .ok_or_else(|| format!("bad duration '{}'", dur_str))?;
    let ct = p
        .format
        .tags
        .creation_time
        .ok_or("clip has no creation_time tag; cannot place it on the activity timeline")?;
    let creation_time_utc = chrono::DateTime::parse_from_rfc3339(&ct)
        .map_err(|e| format!("unparseable creation_time '{}': {}", ct, e))?
        .with_timezone(&chrono::Utc)
        .to_rfc3339();
    // First stream with a pix_fmt is the video stream.
    let video = p.streams.iter().find(|s| s.pix_fmt.is_some());
    Ok(ClipInfo {
        duration_seconds,
        creation_time_utc,
        video_codec: video.and_then(|s| s.codec_name.clone()),
        pix_fmt: video.and_then(|s| s.pix_fmt.clone()),
    })
}

fn tool_name(base: &str) -> String {
    if cfg!(windows) {
        format!("{}.exe", base)
    } else {
        base.to_string()
    }
}

/// The GUI stores an override *for ffmpeg*; ffprobe is assumed to live next
/// to it. Returns that sibling if it exists.
pub fn ffprobe_override_from(ffmpeg_override: Option<&Path>) -> Option<PathBuf> {
    let dir = ffmpeg_override?.parent()?;
    let p = dir.join(tool_name("ffprobe"));
    p.exists().then_some(p)
}

fn resolve_tool(base: &str, override_path: Option<&Path>) -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    binary::resolve(override_path, &exe, &tool_name(base))
        .ok_or_else(|| format!("{} not found (checked override, sibling, PATH)", tool_name(base)))
}

#[tauri::command]
pub fn probe_clip(path: PathBuf, ffmpeg_path_override: Option<PathBuf>) -> Result<ClipInfo, String> {
    let ffprobe = resolve_tool("ffprobe", ffprobe_override_from(ffmpeg_path_override.as_deref()).as_deref())?;
    let out = Command::new(&ffprobe)
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_entries",
            "format=duration:format_tags=creation_time:stream=codec_name,pix_fmt",
        ])
        .arg(&path)
        .output()
        .map_err(|e| format!("failed to run ffprobe: {}", e))?;
    if !out.status.success() {
        return Err(format!(
            "ffprobe failed on {}: {}",
            path.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    parse_ffprobe_json(&String::from_utf8_lossy(&out.stdout))
}
```
Register `clip::probe_clip` in the `generate_handler!` list. `base64::Engine` is unused until Task 3 — remove that import for now and re-add it in Task 3 (no warnings allowed).

**Step 4: Verify** — `cargo test -p cycling-overlay-gui 2>&1 | grep -E "^test result"` → clip tests 5 passing; `cargo clippy -p cycling-overlay-gui 2>&1 | grep -E "^warning" | grep -v "layout_path"` empty.

Manual check (ffprobe is on PATH): `cargo test` doesn't cover the spawn; that's exercised in Task 7's manual run.

**Step 5: Commit**
```
cargo fmt --all
git add gui/src-tauri/src/clip.rs gui/src-tauri/src/main.rs gui/src-tauri/Cargo.toml Cargo.lock
git commit -m "feat(gui): probe_clip command (ffprobe creation_time + duration)"
```

---

### Task 3: `clip_frame` command + asset protocol

**Files:**
- Modify: `gui/src-tauri/src/clip.rs`
- Modify: `gui/src-tauri/src/main.rs` (register)
- Modify: `gui/src-tauri/tauri.conf.json` (asset protocol)

**Step 1: Write the failing test** — append to `clip.rs` tests:

```rust
    #[test]
    fn ffmpeg_args_fast_vs_accurate_seek() {
        let clip = Path::new("c.mp4");
        let fast = ffmpeg_frame_args(clip, 12.5, Some(800), false);
        // Fast seek: -ss before -i.
        let i_ss = fast.iter().position(|a| a == "-ss").unwrap();
        let i_in = fast.iter().position(|a| a == "-i").unwrap();
        assert!(i_ss < i_in, "{fast:?}");
        assert!(fast.contains(&"scale=800:-2".to_string()));
        let accurate = ffmpeg_frame_args(clip, 12.5, None, true);
        let i_ss = accurate.iter().position(|a| a == "-ss").unwrap();
        let i_in = accurate.iter().position(|a| a == "-i").unwrap();
        assert!(i_ss > i_in, "{accurate:?}");
        assert!(!accurate.iter().any(|a| a.starts_with("scale=")));
        assert_eq!(accurate.last().unwrap(), "-"); // PNG to stdout
    }
```

**Step 2: Run** — compile error: `ffmpeg_frame_args` missing.

**Step 3: Implement** — add to `clip.rs` (restore `use base64::Engine;`):

```rust
/// Build the ffmpeg argv that writes one PNG frame of `clip` at `t` to stdout.
/// `accurate = false` puts `-ss` before `-i` (keyframe-fast, ±0.5 s); `true`
/// puts it after (frame-exact, decodes from the previous keyframe).
pub fn ffmpeg_frame_args(clip: &Path, t: f64, downscale_width: Option<u32>, accurate: bool) -> Vec<String> {
    let t = format!("{:.3}", t.max(0.0));
    let mut a: Vec<String> = vec!["-v".into(), "error".into(), "-nostdin".into()];
    if !accurate {
        a.extend(["-ss".to_string(), t.clone()]);
    }
    a.extend(["-i".to_string(), clip.to_string_lossy().into_owned()]);
    if accurate {
        a.extend(["-ss".to_string(), t]);
    }
    a.extend(["-frames:v".to_string(), "1".to_string()]);
    if let Some(w) = downscale_width {
        a.extend(["-vf".to_string(), format!("scale={}:-2", w)]);
    }
    a.extend([
        "-f".to_string(),
        "image2pipe".to_string(),
        "-c:v".to_string(),
        "png".to_string(),
        "-".to_string(),
    ]);
    a
}

/// Extract one frame as a `data:image/png;base64,…` URL.
#[tauri::command]
pub fn clip_frame(
    path: PathBuf,
    t_seconds: f64,
    downscale_width: Option<u32>,
    accurate: bool,
    ffmpeg_path_override: Option<PathBuf>,
) -> Result<String, String> {
    let ffmpeg = resolve_tool("ffmpeg", ffmpeg_path_override.as_deref())?;
    let out = Command::new(&ffmpeg)
        .args(ffmpeg_frame_args(&path, t_seconds, downscale_width, accurate))
        .output()
        .map_err(|e| format!("failed to run ffmpeg: {}", e))?;
    if !out.status.success() || out.stdout.is_empty() {
        return Err(format!(
            "ffmpeg frame extraction failed at {:.3}s: {}",
            t_seconds,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&out.stdout)
    ))
}
```
Register `clip::clip_frame` in `main.rs`.

**Asset protocol** (for the `<video>` path): in `tauri.conf.json` replace `"security": { "csp": null }` with:
```json
    "security": {
      "csp": null,
      "assetProtocol": { "enable": true, "scope": ["**"] }
    }
```
(`**` = any path; the app is a local desktop tool and the user picks the file, so a broad scope is acceptable.) The scope entries are globs; on Windows Tauri also accepts `**` for absolute paths.

**Step 4: Verify** — `cargo test -p cycling-overlay-gui 2>&1 | grep -E "^test result"`; `cargo clippy -p cycling-overlay-gui` no new warnings; `cargo build -p cycling-overlay-gui` succeeds (config is validated at build time via `generate_context!`). Quick manual check of the ffmpeg argv against a real clip — run from the worktree root:
`ffmpeg -v error -nostdin -ss 5 -i "C:/Users/sp4ghet/Videos/Video Editing/Projects/arakawa 2026/Footage/DJI_20260828070005_0124_D.MP4" -frames:v 1 -vf scale=800:-2 -f image2pipe -c:v png - | head -c 8 | xxd` → begins with `8950 4e47` (PNG magic).

**Step 5: Commit**
```
cargo fmt --all
git add gui/src-tauri/src/clip.rs gui/src-tauri/src/main.rs gui/src-tauri/tauri.conf.json
git commit -m "feat(gui): clip_frame command (ffmpeg still) + enable asset protocol"
```

---

### Task 4: Frontend types, wrappers, and pure sync helpers

**Files:**
- Modify: `gui/src/lib/types.ts` (add `ClipInfo`)
- Modify: `gui/src/lib/tauri.ts` (add `probeClip`, `clipFrame`)
- Create: `gui/src/lib/sync.ts`, `gui/src/lib/sync.test.ts`

**Step 1: Write the failing tests** — `gui/src/lib/sync.test.ts`:

```ts
import { describe, it, expect } from "vitest";
import { activityTimeFor, formatOffsetArg, inRange, stepOffset } from "./sync";

const A0 = "2026-08-29T21:20:53+00:00"; // activity start
const C0 = "2026-08-29T21:22:05+00:00"; // clip creation_time (+72 s)

describe("activityTimeFor", () => {
  it("maps clip time onto the activity timeline", () => {
    expect(activityTimeFor(C0, 0, 0, A0)).toBe(72);
    expect(activityTimeFor(C0, 10, 0, A0)).toBe(82);
  });
  it("applies the clock offset (negative = camera fast)", () => {
    expect(activityTimeFor(C0, 10, -1.5, A0)).toBe(80.5);
  });
  it("handles clips that start before the activity (negative result)", () => {
    expect(activityTimeFor("2026-08-29T21:20:00+00:00", 3, 0, A0)).toBe(-50);
  });
  it("handles clips on the next UTC day", () => {
    expect(activityTimeFor("2026-08-30T00:00:00+00:00", 0, 0, A0)).toBe(9547);
  });
  it("returns NaN for unparseable timestamps", () => {
    expect(activityTimeFor("nope", 0, 0, A0)).toBeNaN();
  });
});

describe("inRange", () => {
  it("is inclusive of 0 and exclusive of duration", () => {
    expect(inRange(0, 100)).toBe(true);
    expect(inRange(99.9, 100)).toBe(true);
    expect(inRange(100, 100)).toBe(false);
    expect(inRange(-0.1, 100)).toBe(false);
    expect(inRange(NaN, 100)).toBe(false);
  });
});

describe("formatOffsetArg", () => {
  it("renders the CLI flag with a compact number", () => {
    expect(formatOffsetArg(0)).toBe("--clock-offset 0");
    expect(formatOffsetArg(-1.5)).toBe("--clock-offset -1.5");
    expect(formatOffsetArg(2)).toBe("--clock-offset 2");
    expect(formatOffsetArg(0.1 + 0.2)).toBe("--clock-offset 0.3");
  });
});

describe("stepOffset", () => {
  it("adds the step and rounds away float noise", () => {
    expect(stepOffset(0, 0.1)).toBe(0.1);
    expect(stepOffset(0.1, 0.1)).toBe(0.2);
    expect(stepOffset(0.3, -0.1)).toBe(0.2);
    expect(stepOffset(-1.5, 10)).toBe(8.5);
  });
});
```

**Step 2: Run** — `cd gui && npx vitest run src/lib/sync.test.ts` → fails: cannot resolve `./sync`.

**Step 3: Implement** — `gui/src/lib/sync.ts`:

```ts
/**
 * Pure helpers for Sync mode. Mirrors the CLI's `plan_clip` arithmetic in
 * `crates/cli/src/batch.rs`:
 *
 *   activity_t = (clip_creation_time + clock_offset) - activity_start + clip_t
 */

/** Seconds into the activity that correspond to `clipT` seconds into the clip. NaN if a timestamp is unparseable. */
export function activityTimeFor(
  clipCreationUtc: string,
  clipT: number,
  clockOffset: number,
  activityStartUtc: string,
): number {
  const clip = Date.parse(clipCreationUtc);
  const act = Date.parse(activityStartUtc);
  if (Number.isNaN(clip) || Number.isNaN(act)) return NaN;
  return (clip - act) / 1000 + clipT + clockOffset;
}

export function inRange(t: number, durationSeconds: number): boolean {
  return Number.isFinite(t) && t >= 0 && t < durationSeconds;
}

/** Round to 3 decimals so repeated ±0.1 nudges don't accumulate float noise. */
export function stepOffset(current: number, step: number): number {
  return Math.round((current + step) * 1000) / 1000;
}

export function formatOffsetArg(offset: number): string {
  const n = Math.round(offset * 1000) / 1000;
  return `--clock-offset ${n}`;
}
```

`types.ts` — add:
```ts
export interface ClipInfo {
  duration_seconds: number;
  creation_time_utc: string;
  video_codec: string | null;
  pix_fmt: string | null;
}
```

`tauri.ts` — add (import `ClipInfo` in the type import list):
```ts
export const probeClip = (path: string, ffmpegPathOverride: string | null) =>
  invoke<ClipInfo>("probe_clip", { path, ffmpegPathOverride });
export const clipFrame = (
  path: string,
  tSeconds: number,
  downscaleWidth: number | null,
  accurate: boolean,
  ffmpegPathOverride: string | null,
) =>
  invoke<string>("clip_frame", { path, tSeconds, downscaleWidth, accurate, ffmpegPathOverride });
```

**Step 4: Verify** — `npx vitest run` → 14 + 13 new = 27 passing; `npm run check` clean.

**Step 5: Commit**
```
(cd gui && npm run format >/dev/null)
git add gui/src/lib/sync.ts gui/src/lib/sync.test.ts gui/src/lib/types.ts gui/src/lib/tauri.ts
git commit -m "feat(gui): sync-mode mapping helpers + clip command wrappers"
```

---

### Task 5: Sync stores + latest-wins clip-frame dispatcher

**Files:**
- Create: `gui/src/lib/sync-stores.ts`
- Create: `gui/src/lib/latest-wins.ts`, `gui/src/lib/latest-wins.test.ts`
- Create: `gui/src/lib/clip-frame-dispatcher.ts`

**Step 1: Write the failing test** — `gui/src/lib/latest-wins.test.ts`:

```ts
import { describe, it, expect, vi } from "vitest";
import { createLatestWins } from "./latest-wins";

describe("createLatestWins", () => {
  it("applies in-order results", async () => {
    const fetch = vi.fn().mockResolvedValueOnce("A").mockResolvedValueOnce("B");
    const apply = vi.fn();
    const req = createLatestWins<[number], string>(fetch, apply);
    await req(1);
    await req(2);
    expect(apply.mock.calls.map((c) => c[0])).toEqual(["A", "B"]);
  });

  it("drops a stale result that resolves after a newer one", async () => {
    let resolveA!: (v: string) => void;
    const fetch = vi
      .fn()
      .mockImplementationOnce(() => new Promise<string>((r) => (resolveA = r)))
      .mockResolvedValueOnce("B");
    const apply = vi.fn();
    const req = createLatestWins<[number], string>(fetch, apply);
    const pA = req(1);
    await req(2);
    resolveA("A");
    await pA;
    expect(apply.mock.calls.map((c) => c[0])).toEqual(["B"]);
  });

  it("reports busy around each request and swallows errors via onError", async () => {
    const fetch = vi.fn().mockRejectedValueOnce(new Error("boom"));
    const apply = vi.fn();
    const busy = vi.fn();
    const onError = vi.fn();
    const req = createLatestWins<[number], string>(fetch, apply, { setBusy: busy, onError });
    await req(1);
    expect(apply).not.toHaveBeenCalled();
    expect(onError).toHaveBeenCalledOnce();
    expect(busy.mock.calls.map((c) => c[0])).toEqual([true, false]);
  });
});
```

**Step 2: Run** — fails: cannot resolve `./latest-wins`.

**Step 3: Implement**

`gui/src/lib/latest-wins.ts`:
```ts
/**
 * Wrap an async fetch so that only the newest request's result is applied.
 * Requests issued later win; a slower, older response is dropped. Same idea
 * as `preview-dispatcher.ts`, generalised so the clip-frame path can reuse it.
 */
export function createLatestWins<A extends unknown[], R>(
  fetch: (...args: A) => Promise<R>,
  apply: (result: R) => void,
  opts: { setBusy?: (b: boolean) => void; onError?: (e: unknown) => void } = {},
): (...args: A) => Promise<void> {
  let nextId = 0;
  let lastApplied = -1;
  return async (...args: A) => {
    const id = nextId++;
    opts.setBusy?.(true);
    try {
      const r = await fetch(...args);
      if (id > lastApplied) {
        lastApplied = id;
        apply(r);
      }
    } catch (e) {
      (opts.onError ?? ((err) => console.error("latest-wins fetch failed:", err)))(e);
    } finally {
      opts.setBusy?.(false);
    }
  };
}
```
(Leave `preview-dispatcher.ts` as is — its tests pin its behaviour; refactoring it onto the factory is optional and not part of this task.)

`gui/src/lib/sync-stores.ts`:
```ts
import { writable, derived, type Writable, type Readable } from "svelte/store";
import type { ClipInfo } from "./types";
import { session, activityInfo } from "./stores";
import { activityTimeFor } from "./sync";

export const syncMode: Writable<boolean> = writable(false);
/** Probed info for the loaded clip; null until a clip is picked successfully. */
export const syncClip: Writable<ClipInfo | null> = writable(null);
export const syncClipPath: Writable<string | null> = writable(null);
/** Seconds into the clip. */
export const clipT: Writable<number> = writable(0);
export type ClipDisplayMode = "video" | "stills";
export const clipDisplayMode: Writable<ClipDisplayMode> = writable("stills");
export const clipFrameImage: Writable<string | null> = writable(null);
export const clipFrameBusy: Writable<boolean> = writable(false);
export const syncError: Writable<string | null> = writable(null);

/** Activity-relative time implied by (clip, clipT, offset); NaN when no clip/activity. */
export const syncActivityT: Readable<number> = derived(
  [syncClip, clipT, session, activityInfo],
  ([$clip, $t, $session, $act]) =>
    $clip && $act
      ? activityTimeFor($clip.creation_time_utc, $t, $session.clock_offset_seconds, $act.start_time_utc)
      : NaN,
);
```

`gui/src/lib/clip-frame-dispatcher.ts`:
```ts
import { get } from "svelte/store";
import { clipFrame } from "./tauri";
import { session } from "./stores";
import { clipFrameImage, clipFrameBusy, syncClipPath, syncError } from "./sync-stores";
import { createLatestWins } from "./latest-wins";

const run = createLatestWins(
  (t: number, downscaleWidth: number | null, accurate: boolean) => {
    const path = get(syncClipPath);
    if (!path) return Promise.reject(new Error("no clip loaded"));
    return clipFrame(path, t, downscaleWidth, accurate, get(session).ffmpeg_path_override);
  },
  (url) => {
    clipFrameImage.set(url);
    syncError.set(null);
  },
  { setBusy: (b) => clipFrameBusy.set(b), onError: (e) => syncError.set(String(e)) },
);

/** Fetch the clip still at `t`. Downscaled + fast seek while dragging; full-res accurate seek on release. */
export function requestClipFrame(t: number, dragging: boolean): Promise<void> {
  return dragging ? run(t, 800, false) : run(t, null, true);
}
```

**Step 4: Verify** — `npx vitest run` → 30 passing; `npm run check` clean.

**Step 5: Commit**
```
(cd gui && npm run format >/dev/null)
git add gui/src/lib/sync-stores.ts gui/src/lib/latest-wins.ts gui/src/lib/latest-wins.test.ts gui/src/lib/clip-frame-dispatcher.ts
git commit -m "feat(gui): sync stores + latest-wins clip-frame dispatcher"
```

---

### Task 6: Components and wiring

**Files:**
- Create: `gui/src/components/SyncStrip.svelte`, `gui/src/components/ClipSeekbar.svelte`
- Modify: `gui/src/components/PreviewPane.svelte`, `gui/src/App.svelte`

No unit tests for Svelte markup in this repo (no testing-library); behaviour is verified by `npm run check` plus the manual run in Task 7. Keep logic in the stores/helpers already tested.

**Step 1: `ClipSeekbar.svelte`** — same shape as `Seekbar.svelte`, over the clip:

```svelte
<script lang="ts">
  import { syncClip, clipT, clipDisplayMode } from "../lib/sync-stores";
  import { requestClipFrame } from "../lib/clip-frame-dispatcher";
  import { formatTimeSpec } from "../lib/time";

  $: duration = $syncClip?.duration_seconds ?? 0;

  let dragging = false;
  const THROTTLE_MS = 100;
  let lastTick = 0;

  function onInput(e: Event) {
    const v = Number((e.target as HTMLInputElement).value);
    clipT.set(v);
    if ($clipDisplayMode !== "stills" || !dragging) return;
    const now = performance.now();
    if (now - lastTick < THROTTLE_MS) return;
    lastTick = now;
    requestClipFrame(v, true);
  }
  function onDown() {
    dragging = true;
  }
  function onUp() {
    if (!dragging) return;
    dragging = false;
    if ($clipDisplayMode === "stills") requestClipFrame($clipT, false);
  }
</script>

<section class="seekbar">
  <input
    type="range"
    min="0"
    max={duration}
    step="0.1"
    value={$clipT}
    on:input={onInput}
    on:mousedown={onDown}
    on:mouseup={onUp}
    on:touchstart={onDown}
    on:touchend={onUp}
    disabled={!$syncClip}
  />
  <div class="labels">
    <span>clip {formatTimeSpec($clipT)}</span>
    <span>{formatTimeSpec(duration)}</span>
  </div>
</section>

<style>
  .seekbar {
    padding: 0.5rem 1rem;
    background: #1a1a1a;
  }
  .seekbar input {
    width: 100%;
  }
  .labels {
    display: flex;
    justify-content: space-between;
    font-size: 0.85rem;
    color: #aaa;
    margin-top: 0.25rem;
  }
</style>
```

**Step 2: `SyncStrip.svelte`** — clip picker, badge, offset row, copy:

```svelte
<script lang="ts">
  import { open } from "@tauri-apps/plugin-dialog";
  import { session } from "../lib/stores";
  import {
    syncClip,
    syncClipPath,
    clipT,
    clipDisplayMode,
    clipFrameImage,
    syncError,
    syncActivityT,
  } from "../lib/sync-stores";
  import { probeClip } from "../lib/tauri";
  import { requestClipFrame } from "../lib/clip-frame-dispatcher";
  import { formatOffsetArg, stepOffset } from "../lib/sync";
  import { formatTimeSpec } from "../lib/time";

  export let onOffsetChanged: () => void = () => {};

  const STEPS = [-10, -1, -0.1, 0.1, 1, 10];
  let copied = false;

  $: offset = $session.clock_offset_seconds;
  $: arg = formatOffsetArg(offset);
  $: fileName = $syncClipPath?.split(/[\\/]/).pop() ?? "";

  /** Load (or reload) a clip: probe, reset time, fetch the first still. */
  export async function loadClip(path: string): Promise<void> {
    syncError.set(null);
    try {
      const info = await probeClip(path, $session.ffmpeg_path_override);
      syncClipPath.set(path);
      syncClip.set(info);
      clipT.set(0);
      clipDisplayMode.set("stills");
      clipFrameImage.set(null);
      session.update((s) => ({ ...s, sync_clip_path: path }));
      await requestClipFrame(0, false);
    } catch (e) {
      syncError.set(String(e));
      syncClip.set(null);
      syncClipPath.set(null);
    }
  }

  async function pickClip() {
    const path = await open({
      multiple: false,
      filters: [{ name: "Video", extensions: ["mp4", "mov", "MP4", "MOV"] }],
    });
    if (typeof path !== "string") return;
    await loadClip(path);
  }

  function setOffset(v: number) {
    if (!Number.isFinite(v)) return;
    session.update((s) => ({ ...s, clock_offset_seconds: v }));
    onOffsetChanged();
  }
  function nudge(step: number) {
    setOffset(stepOffset(offset, step));
  }
  function onOffsetInput(e: Event) {
    const v = Number((e.target as HTMLInputElement).value);
    if (Number.isFinite(v)) setOffset(v);
  }
  async function copyArg() {
    try {
      await navigator.clipboard.writeText(arg);
      copied = true;
      setTimeout(() => (copied = false), 1200);
    } catch (e) {
      syncError.set(`copy failed: ${e}`);
    }
  }
  function fmtSigned(t: number): string {
    return (t < 0 ? "-" : "") + formatTimeSpec(Math.abs(t));
  }
</script>

<section class="strip">
  <div class="row">
    <button on:click={pickClip}>Browse clip…</button>
    {#if $syncClip}
      <span class="name" title={$syncClipPath}>{fileName}</span>
      <span class="meta">starts {$syncClip.creation_time_utc}</span>
      <span class="badge">{$clipDisplayMode}</span>
      {#if $syncClip.video_codec}
        <span class="meta">{$syncClip.video_codec}{$syncClip.pix_fmt ? ` / ${$syncClip.pix_fmt}` : ""}</span>
      {/if}
    {:else}
      <span class="meta">Pick a clip to compare against the overlay.</span>
    {/if}
  </div>
  <div class="row">
    <span class="label">Clock offset</span>
    {#each STEPS.slice(0, 3) as s}
      <button class="nudge" on:click={() => nudge(s)}>{s}s</button>
    {/each}
    <input class="offset" type="number" step="0.1" value={offset} on:change={onOffsetInput} />
    <span class="unit">s</span>
    {#each STEPS.slice(3) as s}
      <button class="nudge" on:click={() => nudge(s)}>+{s}s</button>
    {/each}
    <code class="arg">{arg}</code>
    <button on:click={copyArg}>{copied ? "Copied" : "Copy"}</button>
  </div>
  {#if $syncClip && !Number.isNaN($syncActivityT)}
    <div class="row meta">activity time {fmtSigned($syncActivityT)}</div>
  {/if}
  {#if $syncError}
    <div class="row error" role="alert">{$syncError}</div>
  {/if}
</section>

<style>
  .strip {
    background: #1e1e1e;
    border-top: 1px solid #333;
    padding: 0.4rem 1rem;
    display: flex;
    flex-direction: column;
    gap: 0.35rem;
    font-size: 0.85rem;
    color: #ccc;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    flex-wrap: wrap;
  }
  .name {
    font-family: ui-monospace, "Cascadia Code", Menlo, monospace;
    max-width: 24rem;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .meta {
    color: #888;
  }
  .badge {
    background: #345;
    color: #cde;
    padding: 0 0.4rem;
    border-radius: 3px;
    font-size: 0.75rem;
  }
  .label {
    color: #aaa;
    margin-right: 0.25rem;
  }
  .nudge {
    padding: 0.1rem 0.4rem;
    font-family: ui-monospace, "Cascadia Code", Menlo, monospace;
  }
  .offset {
    width: 5.5rem;
    font-family: ui-monospace, "Cascadia Code", Menlo, monospace;
  }
  .unit {
    color: #888;
  }
  .arg {
    margin-left: auto;
    background: #111;
    padding: 0.15rem 0.5rem;
    border-radius: 3px;
    color: #9d9;
  }
  .error {
    color: #f99;
  }
</style>
```

**Step 3: `PreviewPane.svelte`** — add the clip layer and the Sync toggle. Replace the `<script>` and the `.canvas` block:

```svelte
<script lang="ts">
  import { convertFileSrc } from "@tauri-apps/api/core";
  import { previewImage, previewBusy, layoutInfo, activityInfo } from "../lib/stores";
  import {
    syncMode,
    syncClip,
    syncClipPath,
    clipT,
    clipDisplayMode,
    clipFrameImage,
    syncActivityT,
  } from "../lib/sync-stores";
  import { inRange } from "../lib/sync";
  import { ffmpegMissing } from "../lib/runtime-stores";

  $: aspect = $layoutInfo ? `${$layoutInfo.width} / ${$layoutInfo.height}` : "16 / 9";
  $: overlayVisible =
    !$syncMode || !$syncClip || ($activityInfo && inRange($syncActivityT, $activityInfo.duration_seconds));
  $: videoSrc = $syncClipPath ? convertFileSrc($syncClipPath) : null;

  let video: HTMLVideoElement | undefined;

  // Try HTML5 playback; WebView2 often lacks HEVC, in which case the element
  // errors (or never reports dimensions) and we stay in stills mode.
  function onVideoMeta() {
    if (video && video.videoWidth > 0) {
      clipDisplayMode.set("video");
      video.currentTime = $clipT;
    }
  }
  function onVideoError() {
    clipDisplayMode.set("stills");
  }
  // Keep the (paused) video on the clip time chosen via the seekbar.
  $: if (video && $clipDisplayMode === "video" && Math.abs(video.currentTime - $clipT) > 0.05) {
    video.currentTime = $clipT;
  }
</script>

<section class="preview" class:busy={$previewBusy}>
  {#if $layoutInfo}
    <div class="canvas" style="aspect-ratio: {aspect};">
      {#if $syncMode && $syncClip}
        {#if videoSrc}
          <video
            bind:this={video}
            class="clip"
            class:hidden={$clipDisplayMode !== "video"}
            src={videoSrc}
            preload="metadata"
            muted
            playsinline
            on:loadedmetadata={onVideoMeta}
            on:error={onVideoError}
          />
        {/if}
        {#if $clipDisplayMode === "stills" && $clipFrameImage}
          <img class="clip" src={$clipFrameImage} alt="Clip frame" />
        {/if}
      {/if}
      {#if $previewImage && overlayVisible}
        <img class="overlay" src={$previewImage} alt="Preview frame" />
      {/if}
      {#if $syncMode && $syncClip && !overlayVisible}
        <div class="hint">clip time is outside the activity</div>
      {/if}
    </div>
    <div class="caption">
      <span>{$layoutInfo.width} × {$layoutInfo.height}</span>
      <label class="toggle" title={$ffmpegMissing ? "ffmpeg/ffprobe required" : "Compare against a clip"}>
        <input type="checkbox" bind:checked={$syncMode} disabled={!$activityInfo || $ffmpegMissing} />
        Sync
      </label>
    </div>
  {:else}
    <div class="empty">Load an activity and layout to see a preview.</div>
  {/if}
</section>
```
and in the `<style>`: make `.canvas { position: relative; }`, change the old `.canvas img` rule to apply to `.canvas .clip, .canvas .overlay` (`width:100%; height:100%; object-fit:contain; display:block;`), add
```css
  .overlay,
  .clip {
    position: absolute;
    inset: 0;
  }
  .hidden {
    display: none;
  }
  .hint {
    position: absolute;
    inset: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    color: #f99;
    background: rgba(0, 0, 0, 0.4);
    font-size: 0.9rem;
  }
  .caption {
    display: flex;
    gap: 1rem;
    align-items: center;
  }
  .toggle {
    display: flex;
    gap: 0.3rem;
    align-items: center;
    cursor: pointer;
    color: #aaa;
  }
```
Because `.canvas` has `aspect-ratio` and `display:flex`, give it an explicit size relationship: absolutely positioned children need the box to have height — the aspect-ratio box already has it. Keep `outline` and checkerboard as they are.

**Step 4: `App.svelte` wiring**
- Imports: `SyncStrip`, `ClipSeekbar`, and `syncMode, syncActivityT, syncClip` from `sync-stores`.
- Overlay re-render in sync mode: add a subscription in `onMount` (push its unsubscribe into a local array cleaned in `onDestroy`):
  ```ts
  const unsubSync = syncActivityT.subscribe((t) => {
    if (get(syncMode) && get(syncClip) && Number.isFinite(t)) {
      previewT.set(t);
      requestPreview(t);
    }
  });
  ```
  Also when `syncMode` turns on with a clip already loaded, this fires because the derived store re-evaluates? It doesn't (syncMode isn't an input). Add a second subscription: `syncMode.subscribe((on) => { if (on) { const t = get(syncActivityT); if (Number.isFinite(t)) requestPreview(t); } else { requestPreview(get(session).from_seconds ?? 0); } })`.
- Session restore: after the activity restore block, if `s.sync_clip_path` and the activity loaded, `syncClipPath.set(s.sync_clip_path)` then call `probeClip` (same code path as `SyncStrip.loadClip` — to avoid duplicating, move `loadClip` into `sync-stores.ts`? Simpler: move the `loadClip` function body from SyncStrip into a new exported function `loadSyncClip(path)` in `gui/src/lib/sync-actions.ts` that both SyncStrip and App call. Do that: SyncStrip's `pickClip` calls `loadSyncClip(path)`.) On restore failure push to `restoreErrors` like the others and clear `sync_clip_path` in the session.
- Markup: replace `<Seekbar />` with
  ```svelte
  {#if $syncMode}
    <SyncStrip />
    <ClipSeekbar />
  {:else}
    <Seekbar />
  {/if}
  ```

**Step 5: Verify** — `cd gui && npm run check` (0 errors; warnings about unused exports acceptable only if pre-existing), `npx vitest run` all green, `npm run build` succeeds, and `cargo build -p cycling-overlay-gui` succeeds.

**Step 6: Commit**
```
(cd gui && npm run format >/dev/null)
git add gui/src
git commit -m "feat(gui): Sync mode — clip layer, offset nudger, clip seekbar"
```

---

### Task 7: Manual run + README checklist

**Files:**
- Modify: `gui/README.md` (Layout list + manual checklist)

**Step 1: Launch** — `cd gui && cargo tauri dev` (needs `cargo-tauri`; if missing: `cargo install tauri-cli --version '^2.0' --locked`). If the environment can't open a window (headless), skip to Step 3 and say so in the report.

**Step 2: Walk the checklist** using `example/Greenline.gpx` (or `.fit`), `examples/layout-cycling.json`, and a clip from `C:\Users\sp4ghet\Videos\Video Editing\Projects\20260830_greenline\00 Footage\Commute\test` (Aug 30 ride; the clip there overlaps it at ~00:01:12):
1. Load activity + layout; tick **Sync** → strip and clip seekbar appear, activity seekbar hidden.
2. **Browse clip…** → filename, `starts 2026-08-29T21:22:05+00:00`, badge `stills` (or `video` if WebView2 decodes HEVC — either is fine), first frame visible under the overlay.
3. Drag clip seekbar → frame updates while dragging (downscaled), sharp on release; overlay updates to matching activity time.
4. Nudge `-1s` a few times → only the overlay changes; `--clock-offset -3` in the code box; **Copy** → clipboard has it.
5. Set offset to `-99999` → hint "clip time is outside the activity", overlay hidden; set back → restored.
6. Untick Sync → normal seekbar and preview return.
7. Close and reopen the app → Sync still off, but ticking it shows the previous clip and offset.

**Step 3: README** — in `gui/README.md` "Layout" add `SyncStrip`, `ClipSeekbar` to the components line and `sync.ts`, `sync-stores.ts`, `latest-wins.ts`, `clip-frame-dispatcher.ts` to the lib list; add `clip` to the backend modules. Append to the manual test checklist:

```markdown
10. **Sync mode** — with an activity + layout loaded, tick *Sync*, *Browse clip…* to a DJI clip. Badge reads `stills` (or `video` when WebView2 can decode the codec) and the clip frame shows under the overlay. Scrub the clip seekbar; nudge the offset with the ± buttons — only the overlay re-renders. *Copy* puts `--clock-offset <n>` on the clipboard. Reopen the app: clip path and offset are restored.
```

**Step 4: Commit**
```
git add gui/README.md
git commit -m "docs(gui): sync mode in layout + manual checklist"
```

---

### Task 8: Final verification

1. `cargo fmt --all -- --check`; `cargo clippy -p cycling-overlay-gui --all-targets 2>&1 | grep -E "^warning"` → only the pre-existing `layout_path`/`with_activity` warning; `cargo test --workspace` green.
2. `cd gui && npm run format:check && npm run check && npx vitest run && npm run build` all clean.
3. `git status --short` clean in the worktree.
4. Use superpowers:finishing-a-development-branch.
