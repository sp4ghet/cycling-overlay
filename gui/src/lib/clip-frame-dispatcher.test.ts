import { describe, it, expect, vi, beforeEach } from "vitest";
import { get } from "svelte/store";

vi.mock("./tauri", () => ({
  clipFrame: vi.fn(),
}));

vi.mock("./stores", async () => {
  const { writable } = await import("svelte/store");
  return {
    session: writable({ ffmpeg_path_override: null }),
    layoutInfo: writable(null),
    activityInfo: writable(null),
  };
});

import { requestClipFrame, invalidateClipFrames } from "./clip-frame-dispatcher";
import { clipFrame } from "./tauri";
import { session, layoutInfo } from "./stores";
import { syncClip, syncClipPath, clipFrameImage, clipFrameBusy, syncError } from "./sync-stores";

const mockClipFrame = clipFrame as unknown as ReturnType<typeof vi.fn>;

describe("clip-frame-dispatcher", () => {
  beforeEach(() => {
    mockClipFrame.mockReset();
    session.set({ ffmpeg_path_override: null } as any);
    layoutInfo.set(null);
    syncClip.set(null);
    syncClipPath.set("C:/clips/a.mp4");
    clipFrameImage.set(null);
    clipFrameBusy.set(false);
    syncError.set(null);
  });

  it("uses the drag width while dragging and applies the frame", async () => {
    mockClipFrame.mockResolvedValueOnce("data:image/jpeg;base64,AAA");
    session.set({ ffmpeg_path_override: "/opt/ffmpeg" } as any);
    await requestClipFrame(1.5, true);
    expect(mockClipFrame).toHaveBeenCalledWith("C:/clips/a.mp4", 1.5, 800, "/opt/ffmpeg");
    expect(get(clipFrameImage)).toBe("data:image/jpeg;base64,AAA");
    expect(get(syncError)).toBeNull();
    expect(get(clipFrameBusy)).toBe(false);
  });

  it("uses the layout width on release", async () => {
    mockClipFrame.mockResolvedValueOnce("url");
    layoutInfo.set({ width: 1280 } as any);
    await requestClipFrame(2, false);
    expect(mockClipFrame.mock.calls[0][2]).toBe(1280);
  });

  it("falls back to 1920 on release when no layout is loaded", async () => {
    mockClipFrame.mockResolvedValueOnce("url");
    await requestClipFrame(2, false);
    expect(mockClipFrame.mock.calls[0][2]).toBe(1920);
  });

  it("does nothing when no clip path is loaded", async () => {
    syncClipPath.set(null);
    await requestClipFrame(2, false);
    expect(mockClipFrame).not.toHaveBeenCalled();
    expect(get(syncError)).toBeNull();
    expect(get(clipFrameImage)).toBeNull();
  });

  it("surfaces a backend rejection string as syncError", async () => {
    mockClipFrame.mockRejectedValueOnce("boom");
    await requestClipFrame(2, false);
    expect(get(syncError)).toBe("boom");
    expect(get(clipFrameImage)).toBeNull();
    expect(get(clipFrameBusy)).toBe(false);
  });

  it("clears syncError after a subsequent success", async () => {
    mockClipFrame.mockRejectedValueOnce(new Error("boom")).mockResolvedValueOnce("ok");
    await requestClipFrame(2, false);
    expect(get(syncError)).toBe("boom");
    await requestClipFrame(3, false);
    expect(get(syncError)).toBeNull();
    expect(get(clipFrameImage)).toBe("ok");
  });

  it("clamps a request at t == duration just inside the end of the clip", async () => {
    mockClipFrame.mockResolvedValueOnce("url");
    syncClip.set({ duration_seconds: 30 } as any);
    await requestClipFrame(30, false);
    expect(mockClipFrame.mock.calls[0][1]).toBeCloseTo(29.9, 5);
  });

  it("does not clamp below zero for a sub-epsilon clip", async () => {
    mockClipFrame.mockResolvedValueOnce("url");
    syncClip.set({ duration_seconds: 0.05 } as any);
    await requestClipFrame(0.05, false);
    expect(mockClipFrame.mock.calls[0][1]).toBe(0);
  });

  it("drops an in-flight frame's result after invalidateClipFrames (clip switch)", async () => {
    let resolveA!: (v: string) => void;
    mockClipFrame.mockImplementationOnce(
      () =>
        new Promise<string>((r) => {
          resolveA = r;
        }),
    );
    const p = requestClipFrame(5, false);
    invalidateClipFrames();
    clipFrameImage.set(null); // what loadSyncClip does on switch
    resolveA("data:old-clip");
    await p;
    expect(get(clipFrameImage)).toBeNull();
  });

  it("suppresses an in-flight frame's error after invalidateClipFrames", async () => {
    let rejectA!: (e: unknown) => void;
    mockClipFrame.mockImplementationOnce(
      () =>
        new Promise<string>((_r, rej) => {
          rejectA = rej;
        }),
    );
    const p = requestClipFrame(5, false);
    invalidateClipFrames();
    rejectA(new Error("old clip unreadable"));
    await p;
    expect(get(syncError)).toBeNull();
  });

  it("skips a queued request that was issued before a clip switch", async () => {
    let resolveA!: (v: string) => void;
    mockClipFrame
      .mockImplementationOnce(
        () =>
          new Promise<string>((r) => {
            resolveA = r;
          }),
      )
      .mockResolvedValue("data:should-not-run");
    const p1 = requestClipFrame(5, false); // in flight
    const p2 = requestClipFrame(6, false); // queued with the old epoch
    invalidateClipFrames();
    resolveA("data:old");
    await Promise.all([p1, p2]);
    // The queued old-epoch args ran their guard and fetched nothing.
    expect(mockClipFrame).toHaveBeenCalledTimes(1);
    expect(get(clipFrameImage)).toBeNull();
  });
});
