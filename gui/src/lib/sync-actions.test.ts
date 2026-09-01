import { describe, it, expect, vi, beforeEach } from "vitest";
import { get } from "svelte/store";

vi.mock("./tauri", () => ({
  probeClip: vi.fn(),
  clipFrame: vi.fn(),
  previewFrame: vi.fn(),
  sessionSave: vi.fn().mockResolvedValue(undefined),
}));

import { loadSyncClip } from "./sync-actions";
import { probeClip, clipFrame } from "./tauri";
import { session, activityInfo } from "./stores";
import {
  syncClip,
  syncClipPath,
  clipT,
  clipDisplayMode,
  clipFrameImage,
  videoAvailable,
  syncActivityT,
  syncError,
} from "./sync-stores";

const mockProbe = probeClip as unknown as ReturnType<typeof vi.fn>;
const mockFrame = clipFrame as unknown as ReturnType<typeof vi.fn>;

const INFO = {
  duration_seconds: 12.5,
  creation_time_utc: "2026-08-29T21:22:05.000Z",
  video_codec: "hevc",
  pix_fmt: "yuv420p10le",
};
const PATH = "C:/clips/DJI_0001.MP4";
/** A previously loaded clip, so a re-pick has an "old" time to leak. */
const OLD_INFO = { ...INFO, creation_time_utc: "2026-08-29T20:00:00.000Z" };

describe("loadSyncClip", () => {
  beforeEach(() => {
    mockProbe.mockReset();
    mockFrame.mockReset();
    session.update((s) => ({
      ...s,
      sync_clip_path: null,
      ffmpeg_path_override: null,
      clock_offset_seconds: 0,
    }));
    activityInfo.set({
      duration_seconds: 7200,
      start_time_utc: "2026-08-29T19:00:00.000Z",
      sample_count: 1,
      metrics_present: [],
    });
    syncError.set(null);
    // Stale state from a "previous clip" - must be reset before the new clip
    // is published, so nothing renders at the old clip's time.
    syncClip.set(OLD_INFO);
    syncClipPath.set("C:/clips/OLD.MP4");
    clipT.set(42);
    clipDisplayMode.set("video");
    clipFrameImage.set("data:old");
    videoAvailable.set(true);
  });

  it("resets per-clip state before publishing the clip, then fetches frame 0", async () => {
    mockProbe.mockResolvedValueOnce(INFO);
    mockFrame.mockResolvedValueOnce("data:new");
    // Svelte invokes subscribers immediately; skip that initial call (it
    // would just observe the OLD_INFO state from beforeEach).
    const seen: Array<{ t: number; mode: string; img: string | null }> = [];
    let initialClip = true;
    const unsub = syncClip.subscribe((c) => {
      if (initialClip) {
        initialClip = false;
        return;
      }
      if (c) seen.push({ t: get(clipT), mode: get(clipDisplayMode), img: get(clipFrameImage) });
    });
    // Every finite `syncActivityT` emission triggers an overlay render in App;
    // a re-pick must produce exactly one, for the new clip - never one at the
    // old clip's time from the intermediate resets.
    const finiteAt: unknown[] = [];
    let initial = true;
    const unsubT = syncActivityT.subscribe((t) => {
      if (initial) {
        initial = false;
        return;
      }
      if (Number.isFinite(t)) finiteAt.push(get(syncClip));
    });
    await loadSyncClip(PATH);
    unsub();
    unsubT();

    expect(seen).toEqual([{ t: 0, mode: "stills", img: null }]);
    expect(finiteAt).toEqual([INFO]);
    expect(get(videoAvailable)).toBe(false);
    expect(get(syncClip)).toEqual(INFO);
    expect(get(syncClipPath)).toBe(PATH);
    expect(get(session).sync_clip_path).toBe(PATH);
    expect(get(syncError)).toBeNull();
    expect(mockFrame).toHaveBeenCalledOnce();
    expect(mockFrame.mock.calls[0][0]).toBe(PATH);
    expect(mockFrame.mock.calls[0][1]).toBe(0);
    expect(get(clipFrameImage)).toBe("data:new");
  });

  it("fetchFrame: false probes and publishes the clip without extracting a still", async () => {
    mockProbe.mockResolvedValueOnce(INFO);
    await loadSyncClip(PATH, { fetchFrame: false });
    expect(get(syncClip)).toEqual(INFO);
    expect(get(syncClipPath)).toBe(PATH);
    expect(mockFrame).not.toHaveBeenCalled();
    expect(get(clipFrameImage)).toBeNull();
  });

  it("on probe failure clears runtime clip state and reports the error", async () => {
    mockProbe.mockRejectedValueOnce(new Error("no creation_time tag"));
    await loadSyncClip(PATH);
    expect(get(syncClip)).toBeNull();
    expect(get(syncClipPath)).toBeNull();
    expect(get(clipFrameImage)).toBeNull();
    expect(get(syncError)).toBe("no creation_time tag");
    expect(mockFrame).not.toHaveBeenCalled();
    // Persisted choice is the caller's call (restore clears it; picker leaves it).
    expect(get(session).sync_clip_path).toBeNull();
  });
});
