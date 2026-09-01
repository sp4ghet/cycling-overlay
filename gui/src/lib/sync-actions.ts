import { get } from "svelte/store";
import { probeClip } from "./tauri";
import { session, activityInfo, layoutInfo, previewT } from "./stores";
import {
  syncMode,
  syncClip,
  syncClipPath,
  syncActivityT,
  clipT,
  clipDragging,
  clipDisplayMode,
  clipFrameImage,
  videoAvailable,
  syncError,
} from "./sync-stores";
import { requestClipFrame, invalidateClipFrames } from "./clip-frame-dispatcher";
import { requestPreview, DRAG_WIDTH } from "./preview-dispatcher";

export interface LoadSyncClipOptions {
  /** Extract the first still right away (default). Restore passes false so
   *  startup isn't blocked on a 4K extract; the still is fetched lazily when
   *  Sync is first turned on. */
  fetchFrame?: boolean;
}

/**
 * Load (or reload) a clip for Sync mode: probe it, reset the clip time, and
 * (optionally) fetch the first still. Shared by the SyncStrip picker and
 * session restore.
 *
 * Must run before the clip's `<video>` src is used: `probe_clip` also grants
 * the asset-protocol scope for the path, so a cached `ClipInfo` is never
 * enough on its own - restore re-probes.
 *
 * On failure `syncError` is set and the runtime clip state is cleared; the
 * persisted `session.sync_clip_path` is left for the caller to decide about.
 */
export async function loadSyncClip(path: string, opts: LoadSyncClipOptions = {}): Promise<void> {
  const fetchFrame = opts.fetchFrame ?? true;
  syncError.set(null);
  // From here on the previous clip's stills are unwanted: an extract still in
  // flight must not land as (or error over) the new clip's frame.
  invalidateClipFrames();
  try {
    const info = await probeClip(path, get(session).ffmpeg_path_override);
    // Unpublish the previous clip first: `syncActivityT` derives from
    // `syncClip` + `clipT`, so with a clip still set the `clipT` reset below
    // would emit a finite time at the *old* clip and render a wasted overlay
    // frame. With `syncClip` null it's NaN throughout the resets (NaN -> NaN
    // dedupes; App's renderSync bails on null), and exactly one finite
    // emission follows when the new clip is published.
    syncClip.set(null);
    clipT.set(0);
    clipDisplayMode.set("stills");
    clipFrameImage.set(null);
    videoAvailable.set(false);
    syncClipPath.set(path);
    syncClip.set(info);
    session.update((s) => ({ ...s, sync_clip_path: path }));
    if (fetchFrame) await requestClipFrame(0, false);
  } catch (e) {
    syncError.set(e instanceof Error ? e.message : String(e));
    syncClip.set(null);
    syncClipPath.set(null);
    clipFrameImage.set(null);
    videoAvailable.set(false);
  }
}

/** True when Sync drives the preview: mode on, clip loaded, mapping finite. */
export function syncOverlayActive(): boolean {
  return get(syncMode) && get(syncClip) !== null && Number.isFinite(get(syncActivityT));
}

/**
 * Render the overlay at the activity time implied by (clip, clipT, offset).
 * Out-of-range times still render (the renderer clamps; PreviewPane hides
 * the overlay) so the frame is fresh once back in range. Downscaled while
 * the clip seekbar is dragged. No-op unless Sync is active and an activity +
 * layout are loaded.
 */
export function renderSyncOverlay(): void {
  if (!syncOverlayActive() || !get(activityInfo) || !get(layoutInfo)) return;
  const t = get(syncActivityT);
  previewT.set(t);
  requestPreview(t, get(clipDragging) ? DRAG_WIDTH : undefined);
}
