import { describe, it, expect, vi, beforeEach } from "vitest";
import { get } from "svelte/store";

vi.mock("./tauri", () => ({
  probeClip: vi.fn(),
  clipFrame: vi.fn(),
  sessionSave: vi.fn().mockResolvedValue(undefined),
}));

import { loadSyncClip } from "./sync-actions";
import { probeClip, clipFrame } from "./tauri";
import { session } from "./stores";
import {
  syncClip,
  syncClipPath,
  clipT,
  clipDisplayMode,
  clipFrameImage,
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

describe("loadSyncClip", () => {
  beforeEach(() => {
    mockProbe.mockReset();
    mockFrame.mockReset();
    session.update((s) => ({ ...s, sync_clip_path: null, ffmpeg_path_override: null }));
    syncClip.set(null);
    syncClipPath.set(null);
    syncError.set(null);
    // Stale state from a "previous clip" - must be reset before the new clip
    // is published, so nothing renders at the old clip's time.
    clipT.set(42);
    clipDisplayMode.set("video");
    clipFrameImage.set("data:old");
  });

  it("resets per-clip state before publishing the clip, then fetches frame 0", async () => {
    mockProbe.mockResolvedValueOnce(INFO);
    mockFrame.mockResolvedValueOnce("data:new");
    const seen: Array<{ t: number; mode: string; img: string | null }> = [];
    const unsub = syncClip.subscribe((c) => {
      if (c) seen.push({ t: get(clipT), mode: get(clipDisplayMode), img: get(clipFrameImage) });
    });
    await loadSyncClip(PATH);
    unsub();

    expect(seen).toEqual([{ t: 0, mode: "stills", img: null }]);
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
