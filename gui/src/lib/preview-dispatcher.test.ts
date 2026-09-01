import { describe, it, expect, vi, beforeEach } from "vitest";

const { setImage, setBusy } = vi.hoisted(() => ({
  setImage: vi.fn(),
  setBusy: vi.fn(),
}));

vi.mock("./tauri", () => ({
  previewFrame: vi.fn(),
}));

vi.mock("./stores", () => ({
  previewImage: { set: setImage },
  previewBusy: { set: setBusy },
}));

import { requestPreview, __reset } from "./preview-dispatcher";
import { previewFrame } from "./tauri";

describe("preview-dispatcher serial latest-wins", () => {
  beforeEach(() => {
    __reset();
    setImage.mockClear();
    setBusy.mockClear();
    (previewFrame as any).mockReset();
  });

  it("applies responses in order when requests are sequential", async () => {
    (previewFrame as any).mockResolvedValueOnce("A").mockResolvedValueOnce("B");
    await requestPreview(1);
    await requestPreview(2);
    const calls = setImage.mock.calls.map((c) => c[0]);
    expect(calls).toEqual(["A", "B"]);
  });

  it("coalesces requests issued while one is in flight to the newest position", async () => {
    let resolveA!: (v: string) => void;
    (previewFrame as any)
      .mockImplementationOnce(
        () =>
          new Promise<string>((r) => {
            resolveA = r;
          }),
      )
      .mockResolvedValue("C");
    const pa = requestPreview(1);
    const pb = requestPreview(2); // queued
    const pc = requestPreview(3); // replaces 2
    expect(previewFrame).toHaveBeenCalledTimes(1);
    resolveA("A");
    await Promise.all([pa, pb, pc]);
    // Position 2 never rendered; only the in-flight and the newest ran.
    expect((previewFrame as any).mock.calls.map((c: any) => c[0])).toEqual([1, 3]);
    expect(setImage.mock.calls.map((c) => c[0])).toEqual(["A", "C"]);
  });

  it("holds busy across a queued request instead of flickering", async () => {
    let resolveA!: (v: string) => void;
    (previewFrame as any)
      .mockImplementationOnce(
        () =>
          new Promise<string>((r) => {
            resolveA = r;
          }),
      )
      .mockResolvedValue("B");
    const pa = requestPreview(1);
    const pb = requestPreview(2);
    resolveA("A");
    await Promise.all([pa, pb]);
    expect(setBusy.mock.calls.map((c) => c[0])).toEqual([true, false]);
  });

  it("passes the downscale width through", async () => {
    (previewFrame as any).mockResolvedValueOnce("X");
    await requestPreview(1, 800);
    expect(previewFrame).toHaveBeenCalledWith(1, 800);
  });
});
