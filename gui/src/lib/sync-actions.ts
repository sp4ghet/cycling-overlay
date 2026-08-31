import { get } from "svelte/store";
import { probeClip } from "./tauri";
import { session } from "./stores";
import {
  syncClip,
  syncClipPath,
  clipT,
  clipDisplayMode,
  clipFrameImage,
  syncError,
} from "./sync-stores";
import { requestClipFrame } from "./clip-frame-dispatcher";

/**
 * Load (or reload) a clip for Sync mode: probe it, reset the clip time, and
 * fetch the first still. Shared by the SyncStrip picker and session restore.
 *
 * Must run before the clip's `<video>` src is used: `probe_clip` also grants
 * the asset-protocol scope for the path, so a cached `ClipInfo` is never
 * enough on its own - restore re-probes.
 *
 * On failure `syncError` is set and the runtime clip state is cleared; the
 * persisted `session.sync_clip_path` is left for the caller to decide about.
 */
export async function loadSyncClip(path: string): Promise<void> {
  syncError.set(null);
  try {
    const info = await probeClip(path, get(session).ffmpeg_path_override);
    syncClipPath.set(path);
    syncClip.set(info);
    clipT.set(0);
    clipDisplayMode.set("stills");
    clipFrameImage.set(null);
    session.update((s) => ({ ...s, sync_clip_path: path }));
    await requestClipFrame(0, false);
  } catch (e) {
    syncError.set(e instanceof Error ? e.message : String(e));
    syncClip.set(null);
    syncClipPath.set(null);
    clipFrameImage.set(null);
  }
}
