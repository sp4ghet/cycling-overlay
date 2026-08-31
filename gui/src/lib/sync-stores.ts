import { writable, derived, type Writable, type Readable } from "svelte/store";
import type { ClipInfo } from "./types";
import { session, activityInfo } from "./stores";
import { activityTimeFor } from "./sync";

export const syncMode: Writable<boolean> = writable(false);
/** Probed info for the loaded clip; null until a clip is picked successfully. */
export const syncClip: Writable<ClipInfo | null> = writable(null);
/**
 * Runtime truth: the clip that probed successfully this session (nulled on
 * probe failure). `session.sync_clip_path` is the persisted last choice.
 */
export const syncClipPath: Writable<string | null> = writable(null);
/** Seconds into the clip. */
export const clipT: Writable<number> = writable(0);
export type ClipDisplayMode = "video" | "stills";
export const clipDisplayMode: Writable<ClipDisplayMode> = writable("stills");
export const clipFrameImage: Writable<string | null> = writable(null);
export const clipFrameBusy: Writable<boolean> = writable(false);
/** True while the clip seekbar thumb is held; overlay renders downscaled meanwhile. */
export const clipDragging: Writable<boolean> = writable(false);
/** True once the <video> element reported metadata for the current clip (badge toggle enabled). */
export const videoAvailable: Writable<boolean> = writable(false);
export const syncError: Writable<string | null> = writable(null);

/** Activity-relative time implied by (clip, clipT, offset); NaN when no clip/activity. */
export const syncActivityT: Readable<number> = derived(
  [syncClip, clipT, session, activityInfo],
  ([$clip, $t, $session, $act]) =>
    $clip && $act
      ? activityTimeFor(
          $clip.creation_time_utc,
          $t,
          $session.clock_offset_seconds,
          $act.start_time_utc,
        )
      : NaN,
);

/** True while sync playback is running (video playing + overlay canvas live). */
export const playing: Writable<boolean> = writable(false);
/** A–B loop marks in clip seconds; null = unset. */
export const loopA: Writable<number | null> = writable(null);
export const loopB: Writable<number | null> = writable(null);
export const loopOn: Writable<boolean> = writable(false);
/** Seconds of overlay frames buffered ahead of the playhead. */
export const bufferedAhead: Writable<number> = writable(0);
/**
 * The mounted sync `<video>` element (registered by PreviewPane's
 * `use:registerVideo` action), null while unmounted. Lets SyncStrip and
 * ClipSeekbar read/seek the playhead without prop-drilling.
 */
export const videoEl: Writable<HTMLVideoElement | null> = writable(null);
/** Minimum gap (s) between the A-B marks for looping to be enabled: a
 *  tighter pair would jump every few frames and pin the playhead. */
export const LOOP_MIN_GAP = 0.05;
