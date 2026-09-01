# GUI sync mode — design

**Date:** 2026-08-31
**Status:** implemented (feature/gui-sync-offset)
**Builds on:** `2026-08-29-batch-footage-sync-design.md` (the `batch` subcommand and its `--clock-offset`).

## Goal

Find the camera-clock offset for `batch --clock-offset` interactively: show a
clip in the GUI, freeze a recognisable moment, and nudge the offset until the
overlay preview composited on top agrees with what the footage shows. The GUI
then presents the value to copy into `batch.ps1` / the CLI.

## Constraints and findings

- DJI Osmo Action 4 clips are 10-bit HEVC (`hvc1`, `yuv420p10le`). Tauri's
  WebView2 often cannot decode HEVC; an HTML5 `<video>` may render black.
  ffmpeg-extracted stills always work. Both paths are supported with automatic
  fallback to stills.
- The `cycling-overlay` CLI crate is binary-only, so its `probe` module cannot
  be imported by the GUI backend. The GUI gets its own small ffprobe call.
- `Activity.start_time` is not exposed to the frontend today; `ActivityInfo`
  gains `start_time_utc`. All timestamps crossing IPC are RFC 3339 UTC with
  milliseconds (`…T00:00:00.000Z`) so `Date.parse` handles them uniformly.

## Approach

"Sync mode" inside the existing preview pane. The clip is a layer under the
existing overlay PNG; the overlay is composited via CSS (both 16:9,
`object-fit: contain`). Nudging the offset re-renders only the overlay through
the existing `preview_frame` command and latest-wins dispatcher; the clip frame
stays frozen.

Rejected: backend compositing (kills the `<video>` path, doubles ffmpeg work per
nudge); a standalone window (duplicated plumbing).

## UI

- `Sync` toggle in the preview caption row (enabled once an activity and layout
  are loaded and ffmpeg is available; a missing ffprobe surfaces as an inline
  probe error on Browse).
- Clip strip: **Browse clip…**, filename, probed UTC start, display-mode badge
  (`video` / `stills`), inline error text. The badge is a click toggle
  `video` ⇄ `stills`, enabled once the `<video>` has loaded metadata — an
  escape hatch for HEVC that "decodes" to black.
- Composite view: clip layer (`<video>` or `<img>` still) with the overlay
  `<img>` absolutely positioned on top; checkerboard underneath.
- Clip seekbar (0 → clip duration) replaces the activity seekbar while in sync
  mode.
- Offset row:
  `[-10s] [-1s] [-0.1s] [ -1.5 ] s [+0.1s] [+1s] [+10s]   --clock-offset -1.5 [Copy]`
  The number input is editable; nudges step it.
- Edge states: activity time outside the activity → overlay hidden, hint
  "clip time is outside the activity"; clip without `creation_time` →
  rejected with inline error.

## Mapping

```
activity_t = (clip_creation_time_utc − activity_start_utc) + clip_t + clock_offset
```

Computed in the frontend (`gui/src/lib/sync.ts`, pure). A derived store feeds
`requestPreview(activity_t)`, so clip seeks, nudges, and typed offsets share
one path.

## Backend (`gui/src-tauri/src/clip.rs`)

- `probe_clip(app, path, ffmpeg_path_override) -> ClipInfo { duration_seconds, creation_time_utc, video_codec, pix_fmt }`
  via `ffprobe -v error -print_format json -show_entries format=duration:format_tags=creation_time:stream=codec_name,codec_type,pix_fmt:stream_disposition=attached_pic`
  (the real video stream is the non-cover-art `video` stream; DJI clips carry
  a trailing mjpeg thumbnail). ffprobe is resolved like ffmpeg (override dir →
  sibling of exe → PATH). It also grants asset-protocol scope for `path`
  (`app.asset_protocol_scope().allow_file`), which is why session restore
  re-probes instead of reusing cached `ClipInfo`.
- `clip_frame(path, t_seconds, downscale_width?, ffmpeg_path_override) -> data:image/jpeg;base64,…`
  via `ffmpeg -ss T -i clip -frames:v 1 -vf scale=W:-2 -pix_fmt yuvj420p -f image2pipe -c:v mjpeg -q:v 3 -`.
  A single input-side `-ss` is frame-accurate on modern ffmpeg (keyframe seek
  + decode forward); the fast/accurate seek pair was dropped after measuring
  1.7 s at 1920 px on 4K HEVC. Async command (ffmpeg runs on a blocking
  thread). `downscale_width` is 800 while dragging and the layout width on
  release.
- `ActivityInfo.start_time_utc: String` (RFC 3339, `.000Z`) added to
  `load_activity`; shares `clip::fmt_utc` with `ClipInfo.creation_time_utc`.
- `binary::quiet_command` builds a `Command` with no console window on
  Windows; `binary::tool_name` adds `.exe` there.

## Video vs stills

After probing, the frontend mounts `<video preload="metadata">` with
`convertFileSrc(path)`. Tauri `assetProtocol` is enabled with an empty static
scope; `probe_clip` grants per-file access, so only clips the user picked (or
restored and re-probed) are reachable. Stills is the default mode: the
element is promoted to `video` only on `loadedmetadata` with a non-zero
`videoWidth`, and a 3 s timeout (armed when the element mounts; the element
is `{#key}`-remounted per probe) vetoes late metadata. On element `error` it
falls back to stills and fetches the current frame. Clip-seekbar changes call
`clip_frame` through a serial latest-wins dispatcher — one ffmpeg in flight,
newest pending request wins (downscaled while dragging, layout width on
release). In video mode the element stays paused and `currentTime` follows
the seekbar. No per-frame playback tracking. Clip scrubbing commits `clipT`
at most every 100 ms and renders the overlay downscaled (800 px) while the
thumb is held, full-res on release (`clipDragging`).

## Session

`sync_clip_path: string | null` and `clock_offset_seconds: number` (default
0), serde-defaulted for backwards compatibility. On restore the clip is
re-probed; failure clears it via the existing `loadError` banner. Restore
only probes — the first still is fetched lazily when Sync is ticked, so no
4K extract runs on the startup path. Turning Sync off returns the seekbar to
its pre-Sync position.

## Error handling

- ffmpeg/ffprobe missing → Sync toggle disabled (existing `ffmpegMissing`).
- No `creation_time` → inline error, clip not accepted.
- `clip_frame` failure → previous frame kept, inline error; overlay still renders.
- Video element error → silent fallback to stills, badge updates.
- Offset input must be finite; range is enforced by the CLI (±366 days).

## Components

- `SyncStrip.svelte` — clip picker, badge, offset row, copy button.
- `ClipSeekbar.svelte` — seekbar over clip duration.
- `PreviewPane.svelte` — gains the clip layer beneath the overlay image.
- `App.svelte` — session restore of clip + offset; toggle wiring.
- Stores (`sync-stores.ts`): `syncMode`, `syncClip`, `syncClipPath`, `clipT`,
  `clipDisplayMode`, `clipFrameImage`, `clipFrameBusy`, `clipDragging`,
  `videoAvailable`, `syncError`; derived `syncActivityT`. The offset lives in `session.clock_offset_seconds`.
  `sync-actions.ts` holds `loadSyncClip` (probe + first still), shared by the
  picker and session restore.

## Testing

- Vitest: `sync.ts` (`activityT` incl. negative and day-crossing cases,
  `formatOffsetArg` for 0 / −1.5 / 2, `inRange`).
- Rust: ffprobe JSON parser in `clip.rs` (captured Osmo output; cover-art
  ordering; missing tag), ffmpeg argv builder, and an `#[ignore]`d real-ffmpeg
  smoke test.
- Manual checklist (added to `gui/README.md`): load a DJI clip → badge shows
  `stills` (or `video` when the HEVC extension is installed); scrub; nudge;
  copy; paste into `batch.ps1`; restart → clip and offset restored.

## Out of scope

Batch export from the GUI; playback-synchronised overlay animation; audio;
multiple clips at once.
