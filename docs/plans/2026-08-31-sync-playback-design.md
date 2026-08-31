# Sync-mode real-time playback — design

**Date:** 2026-08-31
**Status:** approved, not yet implemented
**Builds on:** `2026-08-31-gui-sync-offset-design.md` (Sync mode, PR #3).

## Goal

Judging the clock offset from stills is hard; motion makes it obvious. Play
the clip in Sync mode with audio while the overlay re-renders live, loop an
A–B segment (e.g. a stop-and-go), and nudge the offset during playback with
instant response.

## Constraints and measurements

- The user's WebView2 decodes the DJI HEVC (`video` badge confirmed), so the
  clip plays natively with audio; the overlay is the constraint.
- Overlay render throughput (1080p, layout-cycling): ~31 ms/frame on one
  thread; ~110 fps through the CLI's parallel rayon pipeline.
- Tauri 2.10 `Channel` carries `InvokeResponseBody::Raw(Vec<u8>)` — binary
  frames without base64.
- Rejected: per-frame `preview_frame` at ~10 fps (user declined); pre-rendered
  alpha-WebM second video (5–15 s latency per window, two-video drift, and
  re-render on large nudges — worse for the iterate-on-offset loop).

## Approach: frame streaming ahead of the playhead

The backend renders frames ahead of the playhead through the shared parallel
pipeline at 20 fps, downscaled to ~960 px, and streams them (PNG, binary
channel) keyed by **activity time**. The frontend buffers them and paints the
frame matching `clip_time + offset` onto a canvas over the playing video on
every animation frame. A nudge shifts the lookup instantly; only newly
uncovered slivers are re-requested.

## UX (transport row in the Sync strip, `video` mode only)

```
[Play/Pause] [mute]  A:[set] <t>  B:[set] <t>  [loop on/off] [clear]   buffering ▮▮▮▯
```

- Space toggles play/pause (when no input focused). Audio unmuted while
  playing; mute toggle persisted.
- Clip seekbar follows the playhead (~10 Hz); dragging seeks and continues.
- A–B loop: capture marks at current clip time (swap if B < A), ticks on the
  seekbar, jump to A when `currentTime >= B`; marks + mute persist in session
  (`sync_loop: {a,b}|null`, `sync_muted`).
- Overlay during playback = `<canvas>` (20 fps cadence); on pause the existing
  full-res `preview_frame` still replaces it.
- Buffer indicator; "rendering…" hint when the playhead outruns the buffer
  (refill typically < 300 ms).
- Out of scope: slow-motion, frame-step keys, playback in stills mode.

## Backend

- Move `FrameScheduler` + `ReorderBuffer` from `crates/cli/src/pipeline.rs`
  to `crates/render/src/pipeline.rs` (public, tests move too); CLI re-imports;
  `rayon` becomes a `render` dependency.
- New `gui/src-tauri/src/stream.rs`:
  - `start_overlay_stream(channel, from_seconds, to_seconds, fps, width) -> stream_id`
  - `stop_overlay_stream(stream_id)`
  - `start` clones layout + activity (immune to mid-stream reloads), bumps a
    generation counter, spawns a thread running the parallel pipeline:
    render → downscale to `width` → PNG → reorder buffer → channel, in order.
  - Message = 8-byte header (`u32 stream_id`, `u32 frame_index`) + PNG bytes;
    `activity_t = from + frame_index / fps`; zero-length message = done.
  - Cancellation via `AtomicBool` checked per frame; newer `start` cancels the
    old stream. One active stream at a time.
  - Validation: clamp to activity range; reject `fps > 60`,
    `width > canvas width`.
- Budget: ~30–80 KB/frame at 960 px → 1–2 MB/s at 20 fps; render outruns
  playback ~5×, so a 30 s window fills in ~6 s while 20 fps consumes it.
- `preview_frame` unchanged (pause path).

## Frontend

- `overlay-stream.ts` (pure, unit-tested): `FrameBuffer` — `Map` keyed by
  `round(activity_t * fps)` holding `ImageBitmap`s, capped ~40 s (evict
  furthest from playhead); `frameFor(activityT)` nearest key;
  `planRequest(playheadT, buffer, {ahead: 30, minAhead: 8})` → next `[from,to]`
  to request, skipping covered ranges (small nudge → sliver back-fill; big
  seek → fresh window).
- `sync-player.ts` `OverlayPlayer`: owns the `Channel`
  (`createImageBitmap(new Blob([png]))` per message → buffer), rAF loop while
  playing: `video.currentTime` → `activityTimeFor` → `frameFor` →
  `ctx.drawImage`; calls `planRequest` per tick and
  `startOverlayStream`/`stop` as needed. Offset changes need no special
  handling — the loop reads `session.clock_offset_seconds` live.
- Stores: `playing`, `loopA`, `loopB`, `loopOn`, buffered-seconds.
- `PreviewPane`: canvas layer swapped for the overlay `<img>` while playing.

## Error handling

Channel/stream failure → `syncError` inline; canvas keeps last frame; video
keeps playing. Leaving Sync mode / switching clip / unmount → stop stream,
`close()` bitmaps, clear buffer. `createImageBitmap` failure skips that key.

## Testing

- Rust: pipeline tests move with the code; `stream` unit test renders 5
  frames of `examples/short.gpx` through the pipeline into a Vec sink,
  asserts ordering + PNG magic.
- Vitest: `FrameBuffer` eviction + `frameFor`; `planRequest` cold start /
  steady state / small nudge / big seek / loop wrap.
- Manual checklist item 11: play with audio, A–B loop a stop-and-go, nudge
  while playing (instant), pause → sharp still.
