import { get } from "svelte/store";
import { clipFrame } from "./tauri";
import { session, layoutInfo } from "./stores";
import { clipFrameImage, clipFrameBusy, syncClipPath, syncError } from "./sync-stores";
import { createLatestWins } from "./latest-wins";

/** Width used while dragging: cheap to decode/encode, good enough to see motion. */
const DRAG_WIDTH = 800;

const run = createLatestWins(
  (t: number, downscaleWidth: number | null) => {
    const path = get(syncClipPath);
    if (!path) return Promise.reject(new Error("no clip loaded"));
    return clipFrame(path, t, downscaleWidth, get(session).ffmpeg_path_override);
  },
  (url) => {
    clipFrameImage.set(url);
    syncError.set(null);
  },
  { serial: true, setBusy: (b) => clipFrameBusy.set(b), onError: (e) => syncError.set(String(e)) },
);

/**
 * Fetch the clip still at `t`. Downscaled while dragging; on release, scaled
 * to the layout canvas width (the overlay is composited at that size anyway,
 * and a full 4K JPEG would be wasted pixels + IPC bytes).
 */
export function requestClipFrame(t: number, dragging: boolean): Promise<void> {
  const releaseWidth = get(layoutInfo)?.width ?? 1920;
  return run(t, dragging ? DRAG_WIDTH : releaseWidth);
}
