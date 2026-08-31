# Sync Playback Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Real-time playback in Sync mode — the clip plays with audio while the overlay re-renders live at 20 fps, with an A–B loop and instant offset nudging.

**Architecture:** The backend streams overlay frames ahead of the playhead: the CLI's parallel render pipeline (`FrameScheduler` + `ReorderBuffer`, moved to the `render` crate) renders `[from, to]` at 20 fps downscaled to ~960 px, PNG-encodes, and pushes ordered binary messages through a Tauri `Channel`. The frontend buffers frames as `ImageBitmap`s keyed by activity time and, on every animation frame while the video plays, paints the frame matching `clip_time + offset` onto a `<canvas>` over the video. Nudges shift the lookup instantly; a planner requests only uncovered ranges. Pause falls back to the existing full-res `preview_frame` still.

**Tech Stack:** Rust (Tauri 2 `ipc::Channel` + `InvokeResponseBody::Raw`, rayon, tiny-skia), Svelte 4 + TS, Vitest (jsdom).

**Design doc:** `docs/plans/2026-08-31-sync-playback-design.md` — read it first.

**Conventions:** Worktree `.worktrees/sync-playback` (branch `feature/sync-playback`, based on PR #3's `feature/gui-sync-offset`). Rust: `cargo fmt --all`, zero new warnings (pre-existing: `state.rs` dead-code). Frontend from `gui/`: `npm run check` 0 errors (4 pre-existing Sidebar a11y warnings), `npm run format`, `npx vitest run` (baseline 41). Commits end with `Co-Authored-By: Claude Fable 5 <noreply@anthropic.com>`. Existing behaviour to preserve: everything in `gui/README.md` checklist items 1–10.

---

### Task 1: Move the frame pipeline into the `render` crate

Pure refactor. `FrameScheduler`/`ReorderBuffer` currently live in the CLI binary crate and can't be imported by the GUI.

**Files:**
- Create: `crates/render/src/pipeline.rs` (move content of `crates/cli/src/pipeline.rs`, including its tests)
- Modify: `crates/render/src/lib.rs` (add `pub mod pipeline;`)
- Delete: `crates/cli/src/pipeline.rs`
- Modify: `crates/cli/src/main.rs` (remove `mod pipeline;`)
- Modify: `crates/cli/src/run.rs` (`use crate::pipeline::{FrameScheduler, ReorderBuffer};` → `use render::pipeline::{FrameScheduler, ReorderBuffer};` — check the actual import line with grep)

**Steps:**
1. Baseline: `cargo test --workspace 2>&1 | grep -E "^test result"` — all green (record counts).
2. `git mv crates/cli/src/pipeline.rs crates/render/src/pipeline.rs`; add `pub mod pipeline;` to `crates/render/src/lib.rs`; fix the CLI imports; remove `mod pipeline;` from `main.rs`. The `#[allow(dead_code)]` attributes on `ReorderBuffer` helpers stay (the CLI doesn't call them all).
3. `cargo build --workspace 2>&1 | grep -E "^(error|warning)"` → only the pre-existing GUI warning. If `render` now warns about dead code (nothing in `render` itself uses the module), that's fine — it's `pub`.
4. `cargo test --workspace` → same totals as step 1 (the 4 pipeline tests now run under `render`).
5. Commit: `git add -A crates/render crates/cli && git commit -m "refactor: move frame pipeline into render crate"` (+ trailer).

---

### Task 2: Session fields for loop + mute

**Files:**
- Modify: `gui/src-tauri/src/session.rs`
- Modify: `gui/src/lib/types.ts`, `gui/src/lib/stores.ts`

**Step 1 — failing Rust test** (append to `session.rs` tests):
```rust
    #[test]
    fn playback_fields_default_and_round_trip() {
        let d = SessionState::default();
        assert_eq!(d.sync_loop, None);
        assert!(!d.sync_muted);
        let s =
            load_from_str(r#"{"sync_loop":{"a":12.5,"b":25.0},"sync_muted":true}"#).unwrap();
        assert_eq!(s.sync_loop, Some(LoopMarks { a: 12.5, b: 25.0 }));
        assert!(s.sync_muted);
        let back = load_from_str(&to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
    }
```
**Step 2:** run `cargo test -p cycling-overlay-gui session` → compile error.

**Step 3 — implement.** In `session.rs` above `SessionState`:
```rust
/// A–B loop marks on the sync clip, in clip seconds.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct LoopMarks {
    pub a: f64,
    pub b: f64,
}
```
Fields after `clock_offset_seconds`:
```rust
    /// A–B loop marks for sync playback (clip-relative seconds).
    pub sync_loop: Option<LoopMarks>,
    /// Whether sync playback audio is muted.
    pub sync_muted: bool,
```
Defaults: `sync_loop: None, sync_muted: false`.

TS mirrors — `types.ts`: `sync_loop: { a: number; b: number } | null; sync_muted: boolean;` on `SessionState`; `stores.ts` `defaultSession`: `sync_loop: null, sync_muted: false`.

**Step 4:** `cargo test -p cycling-overlay-gui` green; `cd gui && npm run check` 0 errors; `npx vitest run` 41.

**Step 5:** commit `feat(gui): persist sync loop marks + mute` (+ trailer), staging the three files.

---

### Task 3: Backend `stream.rs` — the overlay frame stream

**Files:**
- Create: `gui/src-tauri/src/stream.rs`
- Modify: `gui/src-tauri/src/main.rs` (`mod stream;` alphabetical; register `stream::start_overlay_stream`, `stream::stop_overlay_stream`; `.manage(stream::StreamState::default())`)
- Modify: `gui/src-tauri/Cargo.toml` (add `rayon = "1"`)
- Modify: `gui/src-tauri/src/state.rs` (add a snapshot accessor, Step 3)

**Step 1 — failing tests.** Create `stream.rs` with the testable core stubbed and tests:

```rust
//! Overlay frame streaming for sync playback: renders a time range through
//! the parallel pipeline and pushes ordered PNG frames to the frontend.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc::sync_channel, Arc, Mutex};
use std::thread;
use std::time::Duration;

use activity::Activity;
use layout::Layout;
use rayon::iter::{ParallelBridge, ParallelIterator};
use render::pipeline::{FrameScheduler, ReorderBuffer};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::State;
use tiny_skia::{Color, Pixmap};

use crate::state::AppState;

/// Hard limits: the frontend asks for 20 fps / ~960 px; anything wildly
/// beyond that is a bug, not a preference.
const MAX_FPS: u32 = 60;

/// One message = 8-byte little-endian header (stream_id, frame_index) + PNG.
pub fn encode_frame_msg(stream_id: u32, frame_index: u32, png: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(8 + png.len());
    v.extend_from_slice(&stream_id.to_le_bytes());
    v.extend_from_slice(&frame_index.to_le_bytes());
    v.extend_from_slice(png);
    v
}

pub struct StreamParams {
    pub from_seconds: f64,
    pub to_seconds: f64,
    pub fps: u32,
    pub width: u32,
}

/// Validate + clamp a stream request against the activity/layout.
/// Returns (from, to, fps, width) or a user-facing error.
pub fn validate(
    p: &StreamParams,
    activity_duration: f64,
    canvas_width: u32,
) -> Result<(f64, f64, u32, u32), String> {
    if !(p.from_seconds.is_finite() && p.to_seconds.is_finite()) {
        return Err("stream range must be finite".into());
    }
    if p.fps == 0 || p.fps > MAX_FPS {
        return Err(format!("fps out of range (1..={}): {}", MAX_FPS, p.fps));
    }
    if p.width == 0 || p.width > canvas_width {
        return Err(format!(
            "width out of range (1..={}): {}",
            canvas_width, p.width
        ));
    }
    let from = p.from_seconds.max(0.0);
    let to = p.to_seconds.min(activity_duration);
    if to <= from {
        return Err("stream range is empty after clamping".into());
    }
    Ok((from, to, p.fps, p.width))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_msg_layout() {
        let m = encode_frame_msg(7, 300, &[0x89, 0x50]);
        assert_eq!(m.len(), 10);
        assert_eq!(u32::from_le_bytes(m[0..4].try_into().unwrap()), 7);
        assert_eq!(u32::from_le_bytes(m[4..8].try_into().unwrap()), 300);
        assert_eq!(&m[8..], &[0x89, 0x50]);
    }

    #[test]
    fn validate_clamps_and_rejects() {
        let p = |from, to, fps, width| StreamParams {
            from_seconds: from,
            to_seconds: to,
            fps,
            width,
        };
        assert_eq!(
            validate(&p(-5.0, 4000.0, 20, 960), 3600.0, 1920).unwrap(),
            (0.0, 3600.0, 20, 960)
        );
        assert!(validate(&p(10.0, 10.0, 20, 960), 3600.0, 1920).is_err()); // empty
        assert!(validate(&p(0.0, 10.0, 0, 960), 3600.0, 1920).is_err()); // fps 0
        assert!(validate(&p(0.0, 10.0, 61, 960), 3600.0, 1920).is_err()); // fps cap
        assert!(validate(&p(0.0, 10.0, 20, 4000), 3600.0, 1920).is_err()); // width cap
        assert!(validate(&p(f64::NAN, 10.0, 20, 960), 3600.0, 1920).is_err());
        assert!(validate(&p(3900.0, 4000.0, 20, 960), 3600.0, 1920).is_err()); // fully past end
    }

    #[test]
    fn render_range_yields_ordered_pngs() {
        // 5 frames of the real short.gpx through the real pipeline into a Vec.
        let ws = std::env::current_dir().unwrap();
        let root = ws.parent().unwrap().parent().unwrap(); // gui/src-tauri -> repo root
        let mut activity = activity::load_gpx(&root.join("examples/short.gpx")).unwrap();
        activity.prepare();
        let layout: Layout = serde_json::from_str(
            &std::fs::read_to_string(root.join("examples/layout.json")).unwrap(),
        )
        .unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut got: Vec<(u32, Vec<u8>)> = Vec::new();
        render_range(
            &layout,
            &activity,
            0.0,
            1.0,
            5,
            480,
            &cancel,
            &mut |idx, png| got.push((idx, png)),
        )
        .unwrap();
        assert_eq!(got.len(), 5);
        for (i, (idx, png)) in got.iter().enumerate() {
            assert_eq!(*idx, i as u32, "in order");
            assert_eq!(&png[0..4], &[0x89, 0x50, 0x4E, 0x47], "PNG magic");
        }
    }

    #[test]
    fn render_range_honours_cancel() {
        let ws = std::env::current_dir().unwrap();
        let root = ws.parent().unwrap().parent().unwrap();
        let mut activity = activity::load_gpx(&root.join("examples/short.gpx")).unwrap();
        activity.prepare();
        let layout: Layout = serde_json::from_str(
            &std::fs::read_to_string(root.join("examples/layout.json")).unwrap(),
        )
        .unwrap();
        let cancel = Arc::new(AtomicBool::new(true)); // cancelled before start
        let mut n = 0usize;
        render_range(&layout, &activity, 0.0, 2.0, 5, 480, &cancel, &mut |_, _| n += 1).unwrap();
        assert_eq!(n, 0);
    }
}
```
Note the test cwd: cargo unit tests for `cycling-overlay-gui` run with cwd `gui/src-tauri`, so the repo root is two parents up (same trick as `crates/cli/tests/dry_run.rs`).

**Step 2:** `cargo test -p cycling-overlay-gui stream` → compile error (`render_range` missing).

**Step 3 — implement the core + commands.**

`render_range` (pure w.r.t. Tauri; sink-based so it's unit-testable):
```rust
/// Render `[from, to]` at `fps`, downscaled to `width`, calling `sink`
/// with (frame_index, png_bytes) IN ORDER. Checks `cancel` per frame.
#[allow(clippy::too_many_arguments)]
pub fn render_range(
    layout: &Layout,
    activity: &Activity,
    from: f64,
    to: f64,
    fps: u32,
    width: u32,
    cancel: &Arc<AtomicBool>,
    sink: &mut dyn FnMut(u32, Vec<u8>),
) -> Result<(), String> {
    let (src_w, src_h) = (layout.canvas.width, layout.canvas.height);
    let scale = (width as f32 / src_w as f32).min(1.0);
    let (dw, dh) = (
        (src_w as f32 * scale).round().max(1.0) as u32,
        (src_h as f32 * scale).round().max(1.0) as u32,
    );

    let sch = FrameScheduler::new(
        Duration::from_secs_f64(from),
        Duration::from_secs_f64(to),
        fps,
    );
    let total = sch.total_frames();
    const BUFFER_CAP: usize = 64;
    let (tx, rx) = sync_channel::<(u64, Vec<u8>)>(BUFFER_CAP);

    // Workers render in parallel; this thread drains the reorder buffer so
    // the sink sees frames in order.
    let render_result = thread::scope(|s| {
        let cancel = Arc::clone(cancel);
        let worker = s.spawn(move || -> Result<(), String> {
            sch.par_bridge().try_for_each_init(
                || tx.clone(),
                |sender, (idx, t)| -> Result<(), String> {
                    if cancel.load(Ordering::Relaxed) {
                        return Err("cancelled".into());
                    }
                    let mut full =
                        Pixmap::new(src_w, src_h).ok_or("pixmap alloc failed")?;
                    let mut text = render::TextCtx::new();
                    render::render_frame(
                        layout,
                        activity,
                        t,
                        &mut text,
                        &mut full,
                        Color::TRANSPARENT,
                    )
                    .map_err(|e| e.to_string())?;
                    let png = if scale < 1.0 {
                        let mut small =
                            Pixmap::new(dw, dh).ok_or("downscale alloc failed")?;
                        small.draw_pixmap(
                            0,
                            0,
                            full.as_ref(),
                            &tiny_skia::PixmapPaint::default(),
                            tiny_skia::Transform::from_scale(scale, scale),
                            None,
                        );
                        small.encode_png()
                    } else {
                        full.encode_png()
                    }
                    .map_err(|e| e.to_string())?;
                    sender.send((idx, png)).map_err(|e| e.to_string())?;
                    Ok(())
                },
            )
        });
        // Drain in order on this thread.
        let mut buf = ReorderBuffer::new(BUFFER_CAP);
        let mut emitted: u64 = 0;
        while emitted < total {
            match rx.recv() {
                Ok((idx, png)) => {
                    buf.push(idx, png);
                    for ready in buf.drain_ready() {
                        sink(emitted as u32, ready);
                        emitted += 1;
                    }
                }
                Err(_) => break, // workers gone (cancel or error)
            }
        }
        match worker.join() {
            Ok(Ok(())) | Ok(Err(_)) => Ok(()), // "cancelled" is not an error to the caller
            Err(_) => Err("render worker panicked".to_string()),
        }
    });
    render_result
}
```
Note: per-frame `TextCtx::new()` is simpler than thread-locals; if the `render_range_yields_ordered_pngs` test shows it's slow (> ~2 s for 5 frames), switch to the CLI's `thread_local!` scratch pattern (`crates/cli/src/run.rs`) and say so in the report. Also note cancel maps to `Ok`: a cancelled stream just stops.

State + commands:
```rust
#[derive(Default)]
pub struct StreamState {
    inner: Mutex<Option<Arc<AtomicBool>>>, // cancel flag of the active stream
    next_id: AtomicU32,
}

#[tauri::command]
pub fn start_overlay_stream(
    app_state: State<AppState>,
    stream_state: State<StreamState>,
    channel: Channel,
    from_seconds: f64,
    to_seconds: f64,
    fps: u32,
    width: u32,
) -> Result<u32, String> {
    let (layout, activity) = app_state
        .snapshot()
        .ok_or("no activity/layout loaded")?;
    let (from, to, fps, width) = validate(
        &StreamParams { from_seconds, to_seconds, fps, width },
        activity.duration().as_secs_f64(),
        layout.canvas.width,
    )?;

    let cancel = Arc::new(AtomicBool::new(false));
    let id = stream_state.next_id.fetch_add(1, Ordering::Relaxed) + 1;
    {
        let mut g = stream_state.inner.lock().map_err(|e| e.to_string())?;
        if let Some(old) = g.replace(Arc::clone(&cancel)) {
            old.store(true, Ordering::Relaxed); // cancel the previous stream
        }
    }

    thread::spawn(move || {
        let c2 = Arc::clone(&cancel);
        let _ = render_range(&layout, &activity, from, to, fps, width, &c2, &mut |idx, png| {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let _ = channel.send(InvokeResponseBody::Raw(encode_frame_msg(id, idx, &png)));
        });
        if !cancel.load(Ordering::Relaxed) {
            // Zero-PNG message = stream complete.
            let _ = channel.send(InvokeResponseBody::Raw(encode_frame_msg(id, u32::MAX, &[])));
        }
    });
    Ok(id)
}

#[tauri::command]
pub fn stop_overlay_stream(stream_state: State<StreamState>) -> Result<(), String> {
    let mut g = stream_state.inner.lock().map_err(|e| e.to_string())?;
    if let Some(old) = g.take() {
        old.store(true, Ordering::Relaxed);
    }
    Ok(())
}
```
`AppState::snapshot` in `state.rs` (clones both — `Activity` and `Layout` are `Clone`; if `Layout` isn't, derive it in `crates/layout` and note it):
```rust
    /// Owned snapshot for long-running work (streaming) so a mid-stream
    /// layout reload can't race the render.
    pub fn snapshot(&self) -> Option<(Layout, Activity)> {
        let g = self.inner.lock().ok()?;
        Some((g.layout.clone()?, g.activity.clone()?))
    }
```
Register in `main.rs`; add `rayon = "1"` to the GUI `Cargo.toml`.

**Step 4:** `cargo test -p cycling-overlay-gui 2>&1 | grep -E "^test result"` → +4 stream tests green; clippy + build clean (no new warnings).

**Step 5:** commit `feat(gui): overlay frame stream backend (parallel render over binary channel)` (+ trailer): `stream.rs`, `main.rs`, `state.rs`, `gui/src-tauri/Cargo.toml`, `Cargo.lock`, plus `crates/layout` if `Clone` was derived.

---

### Task 4: Frontend frame buffer + request planner (pure)

**Files:**
- Create: `gui/src/lib/overlay-stream.ts`, `gui/src/lib/overlay-stream.test.ts`

**Step 1 — failing tests** (`overlay-stream.test.ts`):
```ts
import { describe, it, expect } from "vitest";
import { FrameBuffer, planRequest, decodeFrameMsg } from "./overlay-stream";

function buf(fps = 20): FrameBuffer<string> {
  return new FrameBuffer<string>(fps, 40); // 40 s cap = 800 frames at 20fps
}

describe("FrameBuffer", () => {
  it("stores and retrieves by nearest activity time", () => {
    const b = buf();
    b.insert(100, "A"); // key 100 = t 5.0s
    expect(b.frameFor(5.0)).toBe("A");
    expect(b.frameFor(5.02)).toBe("A"); // nearest
    expect(b.frameFor(7.0)).toBeNull(); // too far (> 1 frame period)
  });

  it("evicts furthest-from-playhead beyond the cap", () => {
    const b = new FrameBuffer<string>(1, 3); // 1 fps, 3 frame cap
    const evicted: string[] = [];
    b.onEvict = (v) => evicted.push(v);
    b.insert(0, "t0");
    b.insert(1, "t1");
    b.insert(2, "t2");
    b.insert(10, "t10"); // playhead near 10 -> t0 is furthest
    b.evictAround(10);
    expect(b.size).toBe(3);
    expect(evicted).toEqual(["t0"]);
    expect(b.frameFor(10)).toBe("t10");
  });

  it("coverage reports contiguous seconds ahead", () => {
    const b = buf(2); // 2 fps
    for (const k of [10, 11, 12, 13]) b.insert(k, "x"); // t 5.0..6.5
    expect(b.coverageAhead(5.0)).toBeCloseTo(2.0, 5); // through 13/2 + period
    expect(b.coverageAhead(6.5)).toBeCloseTo(0.5, 5);
    expect(b.coverageAhead(8.0)).toBe(0);
  });
});

describe("planRequest", () => {
  const opts = { aheadSeconds: 30, minAheadSeconds: 8 };
  it("cold start requests a full window from the playhead", () => {
    const b = buf();
    expect(planRequest(100, b, opts)).toEqual({ from: 100, to: 130 });
  });
  it("returns null while coverage is sufficient", () => {
    const b = buf();
    for (let k = 2000; k < 2000 + 20 * 20; k++) b.insert(k, "x"); // 100..120s
    expect(planRequest(100, b, opts)).toBeNull(); // 20s ahead > minAhead
  });
  it("extends from the end of coverage, not the playhead", () => {
    const b = buf();
    for (let k = 2000; k < 2000 + 6 * 20; k++) b.insert(k, "x"); // 100..106s
    expect(planRequest(100, b, opts)).toEqual({ from: 106, to: 130 });
  });
  it("a big seek starts a fresh window", () => {
    const b = buf();
    for (let k = 2000; k < 2000 + 20 * 20; k++) b.insert(k, "x"); // 100..120s
    expect(planRequest(500, b, opts)).toEqual({ from: 500, to: 530 });
  });
});

describe("decodeFrameMsg", () => {
  it("splits header and png, flags the done marker", () => {
    const bytes = new Uint8Array([7, 0, 0, 0, 44, 1, 0, 0, 0x89, 0x50]);
    const m = decodeFrameMsg(bytes.buffer);
    expect(m).toEqual({ streamId: 7, frameIndex: 300, png: expect.anything(), done: false });
    expect(new Uint8Array(m.png!)).toEqual(new Uint8Array([0x89, 0x50]));
    const done = decodeFrameMsg(new Uint8Array([7, 0, 0, 0, 255, 255, 255, 255]).buffer);
    expect(done.done).toBe(true);
  });
});
```
(Key detail: `44, 1` little-endian = 300.)

**Step 2:** `npx vitest run src/lib/overlay-stream.test.ts` → cannot resolve.

**Step 3 — implement** (`overlay-stream.ts`, generic over the stored value so tests don't need `ImageBitmap`):
```ts
/** Frames keyed by round(activityT * fps). Generic so tests can store strings. */
export class FrameBuffer<T> {
  private map = new Map<number, T>();
  onEvict: (v: T) => void = () => {};
  constructor(
    readonly fps: number,
    readonly capSeconds: number,
  ) {}
  get size(): number {
    return this.map.size;
  }
  keyFor(activityT: number): number {
    return Math.round(activityT * this.fps);
  }
  insert(key: number, v: T): void {
    const old = this.map.get(key);
    if (old !== undefined) this.onEvict(old);
    this.map.set(key, v);
  }
  /** Nearest stored frame within one frame period, else null. */
  frameFor(activityT: number): T | null {
    const k = this.keyFor(activityT);
    for (const cand of [k, k - 1, k + 1]) {
      const v = this.map.get(cand);
      if (v !== undefined) return v;
    }
    return null;
  }
  /** Contiguous seconds buffered forward of `activityT` (inclusive frame periods). */
  coverageAhead(activityT: number): number {
    let k = this.keyFor(activityT);
    if (!this.map.has(k)) return 0;
    while (this.map.has(k + 1)) k++;
    return (k + 1) / this.fps - activityT;
  }
  /** Drop frames beyond the cap, furthest from `playheadT` first. */
  evictAround(playheadT: number): void {
    const cap = Math.max(1, Math.round(this.capSeconds * this.fps));
    if (this.map.size <= cap) return;
    const center = this.keyFor(playheadT);
    const keys = [...this.map.keys()].sort(
      (a, b) => Math.abs(b - center) - Math.abs(a - center),
    );
    for (const k of keys) {
      if (this.map.size <= cap) break;
      const v = this.map.get(k)!;
      this.map.delete(k);
      this.onEvict(v);
    }
  }
  clear(): void {
    for (const v of this.map.values()) this.onEvict(v);
    this.map.clear();
  }
}

export interface PlanOpts {
  aheadSeconds: number;
  minAheadSeconds: number;
}

/** Next [from, to] to request, or null when coverage suffices. */
export function planRequest<T>(
  playheadT: number,
  buffer: FrameBuffer<T>,
  opts: PlanOpts,
): { from: number; to: number } | null {
  const covered = buffer.coverageAhead(playheadT);
  if (covered >= opts.minAheadSeconds) return null;
  const from = covered > 0 ? playheadT + covered : playheadT;
  return { from, to: playheadT + opts.aheadSeconds };
}

export interface FrameMsg {
  streamId: number;
  frameIndex: number;
  png: ArrayBuffer | null;
  done: boolean;
}

/** Parse one channel message: 8-byte LE header (streamId, frameIndex) + PNG. */
export function decodeFrameMsg(data: ArrayBuffer): FrameMsg {
  const dv = new DataView(data);
  const streamId = dv.getUint32(0, true);
  const frameIndex = dv.getUint32(4, true);
  const done = frameIndex === 0xffffffff || data.byteLength === 8;
  return { streamId, frameIndex, png: done ? null : data.slice(8), done };
}
```
Adjust `coverageAhead` if the test disagrees on boundary arithmetic — the tests are the contract; report any change.

**Step 4:** `npx vitest run` → 41 + 9 = 50 green; `npm run check` 0 errors.

**Step 5:** commit `feat(gui): overlay frame buffer + stream request planner` (+ trailer).

---

### Task 5: Player, stores, and Tauri wrappers

**Files:**
- Modify: `gui/src/lib/tauri.ts` (stream wrappers)
- Modify: `gui/src/lib/sync-stores.ts` (playback stores)
- Create: `gui/src/lib/sync-player.ts`

**Step 1 — wrappers** (`tauri.ts`; `Channel` from `@tauri-apps/api/core`):
```ts
import { invoke, Channel } from "@tauri-apps/api/core";
// ...
export const startOverlayStream = (
  channel: Channel<ArrayBuffer>,
  fromSeconds: number,
  toSeconds: number,
  fps: number,
  width: number,
) => invoke<number>("start_overlay_stream", { channel, fromSeconds, toSeconds, fps, width });
export const stopOverlayStream = () => invoke<void>("stop_overlay_stream");
```
(The existing `import { invoke }` line changes to include `Channel`.)

**Step 2 — stores** (append to `sync-stores.ts`):
```ts
/** True while sync playback is running (video playing + overlay canvas live). */
export const playing: Writable<boolean> = writable(false);
/** A–B loop marks in clip seconds; null = unset. */
export const loopA: Writable<number | null> = writable(null);
export const loopB: Writable<number | null> = writable(null);
export const loopOn: Writable<boolean> = writable(false);
/** Seconds of overlay frames buffered ahead of the playhead. */
export const bufferedAhead: Writable<number> = writable(0);
```

**Step 3 — player** (`sync-player.ts`). No vitest for this file (it owns rAF + Channel + canvas; the logic that matters is already tested in `overlay-stream.ts`); keep it thin:
```ts
import { get } from "svelte/store";
import { Channel } from "@tauri-apps/api/core";
import { session, activityInfo } from "./stores";
import { syncClip, bufferedAhead, syncError } from "./sync-stores";
import { activityTimeFor } from "./sync";
import { FrameBuffer, planRequest, decodeFrameMsg } from "./overlay-stream";
import { startOverlayStream, stopOverlayStream } from "./tauri";

export const STREAM_FPS = 20;
export const STREAM_WIDTH = 960;
const PLAN_OPTS = { aheadSeconds: 30, minAheadSeconds: 8 };

/**
 * Streams overlay frames for the playing video and paints them on a canvas.
 * One instance per playback session; `start(video, canvas)` ... `stop()`.
 */
export class OverlayPlayer {
  private buffer = new FrameBuffer<ImageBitmap>(STREAM_FPS, 40);
  private raf = 0;
  private streamId = -1;
  private requesting = false;
  private video!: HTMLVideoElement;
  private ctx!: CanvasRenderingContext2D;

  constructor() {
    this.buffer.onEvict = (b) => b.close();
  }

  start(video: HTMLVideoElement, canvas: HTMLCanvasElement): void {
    this.video = video;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    this.ctx = ctx;
    const tick = () => {
      this.paint();
      this.plan();
      this.raf = requestAnimationFrame(tick);
    };
    this.raf = requestAnimationFrame(tick);
  }

  stop(): void {
    cancelAnimationFrame(this.raf);
    this.streamId = -1;
    stopOverlayStream().catch(() => {});
    this.buffer.clear();
    bufferedAhead.set(0);
  }

  private activityT(): number {
    const clip = get(syncClip);
    const act = get(activityInfo);
    if (!clip || !act) return NaN;
    return activityTimeFor(
      clip.creation_time_utc,
      this.video.currentTime,
      get(session).clock_offset_seconds,
      act.start_time_utc,
    );
  }

  private paint(): void {
    const t = this.activityT();
    if (!Number.isFinite(t)) return;
    const frame = this.buffer.frameFor(t);
    const { canvas } = this.ctx;
    if (frame) {
      if (canvas.width !== frame.width || canvas.height !== frame.height) {
        canvas.width = frame.width;
        canvas.height = frame.height;
      }
      this.ctx.clearRect(0, 0, canvas.width, canvas.height);
      this.ctx.drawImage(frame, 0, 0);
    }
    bufferedAhead.set(this.buffer.coverageAhead(t));
    this.buffer.evictAround(t);
  }

  private plan(): void {
    if (this.requesting) return;
    const t = this.activityT();
    if (!Number.isFinite(t)) return;
    const req = planRequest(t, this.buffer, PLAN_OPTS);
    if (!req) return;
    this.requesting = true;
    const channel = new Channel<ArrayBuffer>();
    channel.onmessage = (data) => this.onMessage(data);
    startOverlayStream(channel, req.from, req.to, STREAM_FPS, STREAM_WIDTH)
      .then((id) => {
        this.streamId = id;
      })
      .catch((e) => syncError.set(String(e)))
      .finally(() => {
        this.requesting = false;
      });
  }

  private onMessage(data: ArrayBuffer): void {
    const msg = decodeFrameMsg(data);
    if (msg.done || msg.streamId !== this.streamId || !msg.png) return;
    // Key by activity time: backend frame_index is relative to the stream's
    // `from`, which we don't store — instead derive from index/fps + from.
    // The stream's `from` is captured in the closure via req; see note below.
    void msg;
  }
}
```
**Design note the implementer must resolve (do it, don't ask):** `onMessage` needs the stream's `from` to key frames (`key = keyFor(from + frameIndex / fps)`). Capture `req.from` in the closure when creating the channel (`channel.onmessage = (data) => this.onMessage(data, req.from)`), and guard staleness by stream id: messages for an id other than the latest `startOverlayStream` result are dropped (also drop while `streamId === -1` right after `stop`). Insert via `createImageBitmap(new Blob([msg.png], { type: "image/png" }))` (async; `.then((bmp) => this.buffer.insert(key, bmp))`, swallow decode errors per-frame). This is the one subtle piece — write it carefully.

**Step 4:** `npm run check` 0 errors; `npx vitest run` still green (50). `npm run build` ok.

**Step 5:** commit `feat(gui): sync playback player + stream wrappers + stores` (+ trailer).

---

### Task 6: Transport UI + canvas wiring

No new unit tests (markup + thin glue; logic already covered). Verified by `npm run check`, build, and Task 7's manual run.

**Files:**
- Modify: `gui/src/components/SyncStrip.svelte` (transport row)
- Modify: `gui/src/components/PreviewPane.svelte` (canvas layer; expose the video element)
- Modify: `gui/src/components/ClipSeekbar.svelte` (playhead follow + loop ticks)
- Modify: `gui/src/App.svelte` (space key, pause-render guard)

**PreviewPane:** add `<canvas class="clip-canvas">` above the video layer (same `position:absolute; inset:0; width:100%; height:100%; object-fit` — for canvas use CSS `width/height: 100%` + `object-fit: contain`), shown only `{#if $playing}`; the overlay `<img>` hides while `$playing` (the canvas replaces it). Export the `video` element via a store rather than prop-drilling: add `export const videoEl: Writable<HTMLVideoElement | null> = writable(null)` to `sync-stores.ts`, set it in an action on the `<video>` (`use:registerVideo`), null on destroy. The `$: video.currentTime = $clipT` sync block must be gated `!$playing` (playback drives time, not the seekbar). `muted` becomes `muted={$playing ? $session.sync_muted : true}` (paused/scrub audio stays off).

**SyncStrip transport row** (only when `$clipDisplayMode === "video"` and `$videoAvailable`):
```svelte
<div class="row">
  <button on:click={togglePlay}>{$playing ? "Pause" : "Play"}</button>
  <button on:click={toggleMute} aria-label="Mute">{$session.sync_muted ? "🔇" : "🔊"}</button>
  <span class="label">A</span><button class="nudge" on:click={setA}>set</button>
  {#if $loopA != null}<span class="mark">{formatTimeSpec($loopA)}</span>{/if}
  <span class="label">B</span><button class="nudge" on:click={setB}>set</button>
  {#if $loopB != null}<span class="mark">{formatTimeSpec($loopB)}</span>{/if}
  <button class="nudge" on:click={() => loopOn.update((v) => !v)} disabled={$loopA == null || $loopB == null}>
    loop {$loopOn ? "on" : "off"}
  </button>
  <button class="nudge" on:click={clearLoop} disabled={$loopA == null && $loopB == null}>clear</button>
  {#if $playing}<span class="meta">buffered {$bufferedAhead.toFixed(0)}s</span>{/if}
</div>
```
Handlers: `togglePlay` — on play: `const v = get(videoEl); if (!v) return; player = new OverlayPlayer(); player.start(v, canvasFromStore…)` — simpler: `OverlayPlayer` is created in `PreviewPane` (it owns both elements) and started/stopped by subscribing to `playing`; SyncStrip only does `playing.set(!get(playing))` and `v.play()/v.pause()`. Concretely: `PreviewPane` holds `let player = new OverlayPlayer()` and a `$: ` block — when `$playing` and both elements exist → `player.start(videoElLocal, canvasEl); videoElLocal.play()`; when not → `videoElLocal?.pause(); player.stop()`. `SyncStrip.togglePlay = () => playing.update(p => !p)`. Video `ended`/`pause` events (user pauses via other means) → `playing.set(false)`.
`setA/setB`: read `get(videoEl)?.currentTime ?? get(clipT)`; if both set and a > b, swap; persist `session.sync_loop`. `clearLoop` nulls both + session + `loopOn.set(false)`. `toggleMute` flips `session.sync_muted`.
Loop jump: in `PreviewPane`, on the video's `timeupdate`: update `clipT.set(video.currentTime)` (throttled to ~10 Hz) so the seekbar follows; and `if (get(loopOn) && b != null && a != null && video.currentTime >= b) video.currentTime = a;`. On session restore, hydrate `loopA/loopB` from `session.sync_loop`.

**ClipSeekbar:** loop ticks — a positioned `<div class="tick">` per mark inside the seekbar section (`left: {(mark / duration) * 100}%`). Dragging while playing: allowed; `onUp` seeks the video (`get(videoEl)!.currentTime = $clipT`) when `$playing`.

**App.svelte:** `renderSync()` gains a guard: `if (get(playing)) return;` (the canvas owns the overlay during playback; on `playing` → false the existing `syncActivityT`/pause path re-requests the full-res still — add a `playing` subscription that calls `renderSync()` on false). Space key: `<svelte:window on:keydown={onKey}/>` in App — `if (e.code === "Space" && get(syncMode) && get(videoAvailable) && !isEditable(e.target)) { e.preventDefault(); playing.update(p => !p); }` where `isEditable` checks `tagName` INPUT/TEXTAREA/SELECT or `isContentEditable`.

**Steps:** implement → `npm run check` 0 errors (fix any new a11y warnings) → `npx vitest run` 50 → `npm run build` → `cargo build -p cycling-overlay-gui` → boot check `cargo tauri dev` if available (kill after the window opens) → commit `feat(gui): sync playback transport — play/pause, mute, A–B loop, canvas overlay` (+ trailer).

---

### Task 7: Docs + manual checklist

**Files:** `gui/README.md`, `docs/plans/2026-08-31-sync-playback-design.md`

- README Layout: add `overlay-stream.ts`, `sync-player.ts` to lib; `stream` to backend modules. Checklist item 11:
```markdown
11. **Sync playback** — in Sync mode with a `video`-capable clip, press *Play* (or Space). The clip plays with audio (mute toggle works) and the overlay updates live (~20 fps) on top; the clip seekbar follows. Set *A* and *B*, enable *loop* — playback cycles the segment. Nudge the offset while playing: the overlay shifts instantly, no stall. The `buffered Ns` readout stays above ~8 s. Pause → the sharp full-res still returns. Restart the app → loop marks and mute state are restored.
```
- Design doc Status → `implemented (feature/sync-playback)`; correct anything the implementation changed (list deviations honestly).
- Commit `docs(gui): sync playback — README checklist + design status` (+ trailer).

---

### Task 8: Final verification

1. `cargo fmt --all -- --check`; `cargo clippy -p cycling-overlay-gui --all-targets` (no new warnings); `cargo test --workspace`; from `gui/`: `npm run format:check`, `npm run check`, `npx vitest run`, `npm run build`, then `git checkout -- gui/build/.gitkeep` from the worktree root.
2. Launch `cargo tauri dev` for the user's manual walk of checklist item 11 (the human drives it; report ready).
3. Use superpowers:finishing-a-development-branch — note the branch stacks on PR #3: push and open a PR **based on `feature/gui-sync-offset`**, not `main`.

---

## Deviations

- **Task 5 — planner livelock fix.** The plan's `plan()` sketch was blind to the in-flight stream: after `start_overlay_stream` resolved but before any frame decoded, coverage was still 0, so the next rAF tick re-planned and cancelled its own stream — repeating at display rate on every cold start/seek/loop wrap. Fixed by tracking the live stream (`{ id, from, to, done }`, `done` set on the DONE/ERROR marker) and moving the decision into a pure `shouldRequest(t, dur, live, buffer, opts)` in `overlay-stream.ts` (unit-tested): never re-request while a healthy stream still covers the playhead; request when the stream finished (and coverage is low) or the playhead escaped its range. Stream errors also latch a 2 s re-request backoff (`ERROR_RETRY_MS`).
