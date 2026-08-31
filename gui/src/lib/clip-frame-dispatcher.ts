import { get } from "svelte/store";
import { clipFrame } from "./tauri";
import { session, layoutInfo } from "./stores";
import { clipFrameImage, clipFrameBusy, syncClipPath, syncError } from "./sync-stores";
import { createLatestWins } from "./latest-wins";
/** Width used while dragging: cheap to decode/encode, good enough to see motion. */
import { DRAG_WIDTH } from "./preview-dispatcher";

const run = createLatestWins(
  (path: string, t: number, downscaleWidth: number | null) =>
    clipFrame(path, t, downscaleWidth, get(session).ffmpeg_path_override),
  (url) => {
    clipFrameImage.set(url);
    syncError.set(null);
  },
  {
    serial: true,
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
  const releaseWidth = get(layoutInfo)?.width ?? 1920;
  return run(path, t, dragging ? DRAG_WIDTH : releaseWidth);
}
