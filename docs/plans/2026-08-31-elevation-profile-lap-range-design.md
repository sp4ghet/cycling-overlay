# Elevation profile: lap range

Date: 2026-08-31

## Goal

Let the `elevation_profile` widget show only the current lap's profile
instead of the whole ride, so a climb fills the rect rather than being a
blip on a 200 km trace. Laps come from FIT files or from the command line.

## Findings

- FIT files carry `Lap` messages; `fitparser` exposes them and the parser
  currently ignores them. `example/Zwift_The_Gorby.fit` has 12 contiguous
  manual laps; the Kawagoe and Greenline FITs each have one whole-ride lap.
- GPX has no lap concept. Strava exports use a single `<trkseg>`.
- `total_elapsed_time` (wall clock) differs from `total_timer_time` (pauses
  removed). Sample `t` is wall clock, so laps must use elapsed time.

## Model

- `Activity.laps: Vec<Lap>`, `Lap { start: Duration, end: Duration }`,
  half-open `[start, end)` in sample time, sorted by `start`.
- `Activity::lap_at(t) -> Option<&Lap>`.
- Nothing else in the pipeline reads laps.

## Sources

- FIT: for each `Lap` message, `start = start_time - activity.start_time`,
  `end = start + total_elapsed_time`. Laps outside the ride are dropped;
  partial overlap is clamped. A single whole-ride lap is kept (harmless).
- GPX: none.
- CLI: repeatable `--lap FROM-TO` on `render` and `batch`, using the
  existing time-spec parser (`0:42:00-1:05:30`, `42:00-65:30`, seconds).
  Any `--lap` replaces the file's laps. Validation: `FROM < TO`, both within
  the ride, no overlaps. `--dry-run` prints the resolved laps.

## Widget

- `elevation_profile.range: "full" | "lap"`, default `"full"`.
- `"lap"`: if `lap_at(t)` is `Some`, build the profile from samples with
  `lap.start <= t < lap.end`; x spans the lap's distance, y rescales to the
  lap's altitude range, marker clamps within the lap. Otherwise draw the
  full ride exactly as today. Composes with `show_altitude`/`show_gradient`.
- Implementation: extract `profile_points(activity, range) -> Vec<(f64, f32)>`
  as a pure function; `frame.rs` passes the field. `render_frame`'s
  signature is unchanged.

## Tests

- activity: `lap_at` on empty/single/multiple laps and boundaries; FIT parse
  of `Zwift_The_Gorby.fit` yields 12 contiguous laps (skipped if the
  untracked file is absent).
- cli: `--lap` parsing, replace semantics, overlap/out-of-range rejection,
  dry-run summary.
- render: `profile_points` full vs lap vs fallback; new golden with a lap
  over the second half of the triangle ride. Existing goldens unchanged.
- End-to-end: render inside a Zwift lap and inspect a frame.

## Docs

`docs/layouts.md` (`range`), README (`--lap`).

## Deferred

Lap names, a laps sidecar file, GUI support, lap range on other widgets.
