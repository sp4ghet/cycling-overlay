# Laps from Strava analysis URLs, and a GUI laps panel

Date: 2026-08-31

## Finding

Selecting a range on Strava's analysis page changes the URL to
`/activities/<id>/analysis/<start>/<end>`. The two numbers are **row
indices into the activity's stream**, not seconds: on `Greenline.gpx`,
`trkpt[11727]` / `trkpt[17151]` are exactly the first/last points of the
Sauce-exported selection (`example/Greenline_[selection_11727-17151].gpx`),
spanning 4:18:36 -> 6:51:21 elapsed. Both the Strava GPX export and the
device FIT load to the same 35 401 samples, so indices map onto
`activity.samples` for either file of the same activity.

## Lap specs (`activity::laps`)

- `LapSpec::Time(Lap)` from `FROM-TO`, or `LapSpec::SampleRange{start,end}`
  from a Strava analysis URL (any scheme/host; query, fragment and trailing
  slash ignored). `start < end` required.
- `LapSpec::resolve(&Activity)`: `SampleRange` -> `[samples[start].t,
  samples[end+1].t)` (ride end for the last row) so the last selected row
  is inside the lap. Out-of-range indices are an error naming the index
  and the sample count.
- `apply_lap_specs(&mut Activity, &[LapSpec])`: resolve, then the existing
  rules (empty list keeps file laps; otherwise replace; within ride; no
  overlaps). Lives in `activity` so the GUI backend and CLI share it;
  `parse_time_spec` and an `hms` formatter move there too.
- CLI `--lap` is `value_parser = LapSpec::parse`. Dry-run prints resolved
  laps with the source: `04:18:36-06:51:22 [strava 11727-17151]`.

## GUI

- `SessionState.laps: Vec<String>` (raw specs, `serde(default)`).
- Command `set_laps(specs) -> Vec<LapInfo{spec, kind, start_seconds,
  end_seconds}>`: parse + resolve against `AppState`'s activity, apply to it
  (preview honours `"range": "lap"`), return resolved times. Any bad spec
  fails the whole call and leaves the activity untouched. Called on lap
  list changes and after activity load. `ExportArgs.laps` -> `--lap` each.
- `LapsPanel.svelte`: input + Add (disabled without an activity; error text
  on failure); rows show source label + `H:MM:SS -> H:MM:SS`, with
  "Use as range" (sets from/to), click-to-seek preview, and remove.
- Command box: read-only `cycling-overlay render ...` built by a pure
  `buildCommand(session, cliPath)` (`lib/command.ts`), with Copy.

## Tests

- activity: URL parsing forms and errors; index resolution incl. last row
  and out of range; apply rules; Greenline fixture (skipped if absent).
- cli: dry-run lists a URL-spec lap on `examples/short.gpx`.
- gui: `set_laps` unit tests; `command.test.ts` (quoting, laps 0/1/n).

## Deferred

In-place lap editing, lap names, a graphical range picker.
