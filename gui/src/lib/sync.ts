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
