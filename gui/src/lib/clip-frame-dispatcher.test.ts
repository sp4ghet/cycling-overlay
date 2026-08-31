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

import { requestClipFrame } from "./clip-frame-dispatcher";
import { clipFrame } from "./tauri";
import { session, layoutInfo } from "./stores";
import { syncClipPath, clipFrameImage, clipFrameBusy, syncError } from "./sync-stores";

const mockClipFrame = clipFrame as unknown as ReturnType<typeof vi.fn>;

describe("clip-frame-dispatcher", () => {
  beforeEach(() => {
    mockClipFrame.mockReset();
    session.set({ ffmpeg_path_override: null } as any);
    layoutInfo.set(null);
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
});
