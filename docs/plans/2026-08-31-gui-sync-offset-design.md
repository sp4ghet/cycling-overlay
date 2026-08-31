# GUI sync mode — design

**Date:** 2026-08-31
**Status:** approved, not yet implemented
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
  gains `start_time_utc`.

## Approach

"Sync mode" inside the existing preview pane. The clip is a layer under the
existing overlay PNG; the overlay is composited via CSS (both 16:9,
`object-fit: contain`). Nudging the offset re-renders only the overlay through
the existing `preview_frame` command and latest-wins dispatcher; the clip frame
stays frozen.

Rejected: backend compositing (kills the `<video>` path, doubles ffmpeg work per
nudge); a standalone window (duplicated plumbing).

## UI

- `Sync` toggle in the preview caption row (enabled once an activity is loaded
  and ffmpeg/ffprobe are available).
- Clip strip: **Browse clip…**, filename, probed UTC start, display-mode badge
  (`video` / `stills`), inline error text.
- Composite view: clip layer (`<video>` or `<img>` still) with the overlay
  `<img>` absolutely positioned on top; checkerboard underneath.
- Clip seekbar (0 → clip duration) replaces the activity seekbar while in sync
  mode.
- Offset row:
  `[-10s] [-1s] [-0.1s] [ -1.5 ] s [+0.1s] [+1s] [+10s]   --clock-offset -1.5 [Copy]`
  The number input is editable; nudges step it.
- Edge states: activity time outside the activity → overlay hidden, hint
  "clip time outside activity"; clip without `creation_time` → rejected with
  inline error.

## Mapping

```
activity_t = (clip_creation_time_utc − activity_start_utc) + clip_t + clock_offset
```

Computed in the frontend (`gui/src/lib/sync.ts`, pure). A derived store feeds
`requestPreview(activity_t)`, so clip seeks, nudges, and typed offsets share
one path.

## Backend (`gui/src-tauri/src/clip.rs`)

- `probe_clip(path) -> ClipInfo { duration_seconds, creation_time_utc, video_codec, pix_fmt }`
  via `ffprobe -v error -print_format json -show_entries format=duration:format_tags=creation_time:stream=codec_name,pix_fmt`.
  ffprobe is resolved like ffmpeg (override dir → sibling of exe → PATH).
- `clip_frame(path, t_seconds, downscale_width?) -> data:image/png;base64,…`
  via `ffmpeg -ss T -i clip -frames:v 1 -vf scale=W:-2 -f image2pipe -c:v png -`.
  Fast (pre-`-i`) seek while dragging; accurate (post-`-i`) seek on release.
- `ActivityInfo.start_time_utc: String` (RFC3339) added to `load_activity`.

## Video vs stills

After probing, the frontend mounts `<video preload="metadata">` with
`convertFileSrc(path)` (requires enabling Tauri `assetProtocol`, scope `**`,
plus the matching capability). On element `error` or a rejected
`canPlayType`, it switches to stills: clip-seekbar changes call `clip_frame`
through a second latest-wins dispatcher (downscaled while dragging, full-res
on release). In video mode the element stays paused; `seeked`/`pause` events
drive the overlay re-render. No per-frame playback tracking.

## Session

`sync_clip_path: string | null` and `clock_offset_seconds: number` (default
0), serde-defaulted for backwards compatibility. On restore the clip is
re-probed; failure clears it via the existing `loadError` banner.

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
- Stores: `syncMode`, `syncClip`, `clipT`, `clipDisplayMode`, `clipFrameImage`,
  `clockOffset`; derived `activityT`.

## Testing

- Vitest: `sync.ts` (`activityT` incl. negative and day-crossing cases,
  `formatOffsetArg` for 0 / −1.5 / 2, `inRange`).
- Rust: ffprobe JSON parser in `clip.rs` (captured Osmo output; missing tag).
- Manual checklist (added to `gui/README.md`): load a DJI clip → badge shows
  `stills` (or `video` when the HEVC extension is installed); scrub; nudge;
  copy; paste into `batch.ps1`; restart → clip and offset restored.

## Out of scope

Batch export from the GUI; playback-synchronised overlay animation; audio;
multiple clips at once.
