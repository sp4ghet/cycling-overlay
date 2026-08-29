# Batch footage sync — design

**Date:** 2026-08-29
**Status:** implemented (feature/batch-footage-sync)

## Goal

Given a ride (GPX/FIT) and a directory of action-cam clips, render one overlay
per clip whose frame 0 lines up with the clip's frame 0, so each overlay can be
dropped straight onto its clip in an NLE (DaVinci Resolve). This makes long
rides with partial footage coverage practical: no per-clip offset arithmetic.

## Findings that shape the design

- The DJI Osmo Action 4 writes the container-level `creation_time` tag in
  **true UTC** (verified: filename `DJI_20260421141409` = 14:14:09 JST, tag
  `2026-04-21T05:14:11Z` = 14:14:11 JST). No timezone handling is needed.
- Clip duration is in the container. The `timecode` tag is running timecode,
  not time-of-day, and is ignored. The `djmd` data stream carries no GPS on
  this model, so nothing better than `creation_time` exists.
- Camera clock accuracy is second-level (filename and tag already differ by
  2 s), so a single signed `--clock-offset` fine-tune is still required.
- `Activity` already carries `start_time: DateTime<Utc>`
  (`crates/activity/src/sample.rs`); nothing currently exposes it.

## Approach

`batch` subcommand that wraps the existing `render` path: probe each clip
with `ffprobe`, map its UTC range onto activity offsets, and call
`run::render` once per clip with a synthesized `RenderArgs`. The frame
pipeline is untouched.

Rejected: (B) ISO `--from/--to` + a user-maintained shell script — puts the
clipping/offset logic in a script; (C) single-process multi-range pipeline —
refactors the render loop for negligible benefit (activity parsing is
milliseconds). C remains an option later if unified batch progress matters
for the GUI.

## CLI surface

```
cycling-overlay batch \
    --input ride.gpx --layout layout.json \
    --clips <dir | clip...> \
    [--output-dir <dir>]        # default: directory of the clips
    [--clock-offset <secs>]     # signed float added to every creation_time; default 0
    [--suffix <str>]            # default "_overlay"
    [--codec/--crf/--qscale/--chromakey/--fps/--size/--threads]   # same as render
    [--dry-run]                 # probe + print the plan, render nothing
    [--progress-json]
```

- `--clips`: a directory (non-recursive; `.mp4`/`.mov`, case-insensitive) or
  explicit clip paths (for re-rendering one clip after adjusting the offset).
- Output name: clip stem + suffix + codec extension (`.mov` for prores4444,
  `.mp4` otherwise), e.g. `DJI_20260421141409_0004_D_overlay.mov`.
- Existing outputs are overwritten; `--dry-run` is the preview.
- Shared flags live in a `CommonRenderOpts` clap struct flattened into both
  `RenderArgs` and `BatchArgs`.
- Exit codes follow the existing convention (0 ok / 1 usage / 2 parse /
  3 ffmpeg). A failing clip does not abort the batch; the process exits
  non-zero at the end with a failure summary.

## Probing

`crates/cli/src/probe.rs` runs

```
ffprobe -v error -print_format json \
    -show_entries format=duration:format_tags=creation_time <clip>
```

and parses `{ duration: f64, creation_time: DateTime<Utc> }`. Container-level
`creation_time` is used (present and identical across streams on the Osmo
Action 4; more universal than per-stream tags). `parse_ffprobe_json` is
separate from the process spawn so it is unit-testable.

Distinct errors: ffprobe missing from PATH; no `creation_time` tag;
unparseable timestamp.

## Time mapping

Per clip:

```
clip_start = creation_time + clock_offset
from       = clip_start - activity.start_time     (may be negative)
to         = from + duration
```

intersected with `[0, activity_end]` ("clip the overlay"):

| Case                                 | Action                                                     |
| ------------------------------------ | ---------------------------------------------------------- |
| `to <= 0` or `from >= activity_end`  | Skip, print reason                                         |
| `from < 0`                           | Render `[0, to]`; report `in_clip_offset = -from`          |
| `to > activity_end`                  | Render `[from, activity_end]`; overlay shorter than clip   |
| fully inside                         | Render `[from, to]`; `in_clip_offset = 0`                  |

`in_clip_offset` is where the overlay must be placed on the clip in the NLE.

Activities without timestamps (GPX lacking `<time>`) are a hard error before
planning.

## Plan output and manifest

Printed before rendering (and as the entire output of `--dry-run`):

```
activity: 2026-04-21T05:13:02Z -> 2026-04-21T07:44:55Z (02:31:53)
clip                           utc start             from          to            in-clip offset  status
DJI_20260421141409_0004_D.MP4  2026-04-21T05:14:11Z  00:01:09      00:15:47      00:00:00        render
DJI_20260828064723_0123_D.MP4  2026-08-27T21:47:24Z  -             -             -               skip: outside activity
```

A clip whose probe failed shows `-` in the utc start column and
`error: <message>` as its status.

The same rows, plus final `status: rendered | skipped | failed` and any error
message, are written to `<output-dir>/batch-manifest.json` after the loop.

## Render loop

Sequential over planned clips (rayon already saturates cores within one
render). Per clip: print `[i/n] <clip> → <output>`, call `run::render`,
record the outcome. With `--progress-json`, emit the existing per-frame
events (including each render's `{"type":"done"}`) plus a
`{"type":"clip","index":i,"total":n,"clip":"…"}` line before each clip, and a
final `{"type":"batch_done","rendered":N,"skipped":N,"failed":N,"manifest":"…"}`
line after the manifest is written.

`run::load_and_validate` is split so `load_activity(path)` can be called once
for planning; the per-clip render still goes through the existing path.

## Module layout

- `crates/cli/src/args.rs` — `Command::Batch(BatchArgs)`, `CommonRenderOpts`.
- `crates/cli/src/probe.rs` — ffprobe wrapper + JSON parser.
- `crates/cli/src/batch.rs` — `plan()` (pure) and `run()` (orchestration).
- `crates/cli/src/run.rs` — extract `load_activity`.

## Testing

- Unit: `parse_ffprobe_json` on captured Osmo Action 4 output; missing-tag and
  bad-timestamp cases.
- Unit: `plan()` against a synthetic 1-hour activity — fully inside,
  straddling start (negative `from`), straddling end, entirely outside, clock
  offset applied, empty clip list.
- Unit: output-name derivation per codec and suffix.
- Integration (`#[ignore]`, like the existing ffmpeg test): generate two tiny
  clips with `ffmpeg -f lavfi … -metadata creation_time=…`, run `batch`
  against `examples/short.gpx`, assert outputs exist with the planned
  durations.

## Out of scope (YAGNI)

- ISO-timestamp `--from/--to` on `render`.
- Anchor-point calibration (`--anchor clip:t=utc`); `--clock-offset` suffices.
- GUI integration; parallel clip rendering; recursive directory scan.
