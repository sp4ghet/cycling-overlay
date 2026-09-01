import { get } from "svelte/store";
import { clipFrame } from "./tauri";
import { session, layoutInfo } from "./stores";
import { clipFrameImage, clipFrameBusy, syncClip, syncClipPath, syncError } from "./sync-stores";
import { createLatestWins } from "./latest-wins";
/** Width used while dragging: cheap to decode/encode, good enough to see motion. */
import { DRAG_WIDTH } from "./preview-dispatcher";

/**
 * Bumped when the loaded clip changes (`loadSyncClip`). A frame requested
 * before the bump - whether still queued or already inside ffmpeg - belongs
 * to the previous clip and must not be applied (or surface its error) after
 * the switch, or the old clip's image would show under the new clip's name.
 */
let epoch = 0;
export function invalidateClipFrames(): void {
  epoch += 1;
}

/** ffmpeg emits no frame at t == duration; requests are clamped this far inside the end. */
const END_EPSILON = 0.1;

const run = createLatestWins(
  async (path: string, t: number, downscaleWidth: number | null, requestEpoch: number) => {
    if (requestEpoch !== epoch) return null; // was queued behind a clip switch
    try {
      const url = await clipFrame(path, t, downscaleWidth, get(session).ffmpeg_path_override);
      return requestEpoch === epoch ? url : null;
    } catch (e) {
      if (requestEpoch === epoch) throw e;
      return null; // failure of a frame nobody wants anymore
    }
  },
  (url) => {
    if (url === null) return;
    clipFrameImage.set(url);
    syncError.set(null);
  },
  {
    setBusy: (b) => clipFrameBusy.set(b),
    onError: (e) => syncError.set(e instanceof Error ? e.message : String(e)),
  },
);

/**
 * Fetch the clip still at `t`. Downscaled while dragging; on release, scaled
 * to the layout canvas width (the overlay is composited at that size anyway,
 * and a full 4K JPEG would be wasted pixels + IPC bytes).
 */
export function requestClipFrame(t: number, dragging: boolean): Promise<void> {
  const path = get(syncClipPath);
  // No clip loaded is a caller bug, not a user-facing error: stay quiet.
  if (!path) return Promise.resolve();
  // The seekbar reaches t == duration, where ffmpeg decodes nothing and
  // errors; keep the extract just inside the end instead.
  const duration = get(syncClip)?.duration_seconds;
  const tSafe = duration != null ? Math.min(t, Math.max(0, duration - END_EPSILON)) : t;
  const releaseWidth = get(layoutInfo)?.width ?? 1920;
  return run(path, tSafe, dragging ? DRAG_WIDTH : releaseWidth, epoch);
}
