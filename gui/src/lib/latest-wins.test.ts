import { describe, it, expect, vi } from "vitest";
import { createLatestWins } from "./latest-wins";

function deferred<T>() {
  let resolve!: (v: T) => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

describe("createLatestWins (concurrent mode)", () => {
  it("applies in-order results", async () => {
    const fetch = vi.fn().mockResolvedValueOnce("A").mockResolvedValueOnce("B");
    const apply = vi.fn();
    const req = createLatestWins<[number], string>(fetch, apply);
    await req(1);
    await req(2);
    expect(apply.mock.calls.map((c) => c[0])).toEqual(["A", "B"]);
  });

  it("drops a stale result that resolves after a newer one", async () => {
    const a = deferred<string>();
    const fetch = vi
      .fn()
      .mockImplementationOnce(() => a.promise)
      .mockResolvedValueOnce("B");
    const apply = vi.fn();
    const req = createLatestWins<[number], string>(fetch, apply);
    const pA = req(1);
    await req(2);
    a.resolve("A");
    await pA;
    expect(apply.mock.calls.map((c) => c[0])).toEqual(["B"]);
  });

  it("reports busy around each request and routes errors to onError", async () => {
    const fetch = vi.fn().mockRejectedValueOnce(new Error("boom"));
    const apply = vi.fn();
    const busy = vi.fn();
    const onError = vi.fn();
    const req = createLatestWins<[number], string>(fetch, apply, { setBusy: busy, onError });
    await req(1);
    expect(apply).not.toHaveBeenCalled();
    expect(onError).toHaveBeenCalledOnce();
    expect(busy.mock.calls.map((c) => c[0])).toEqual([true, false]);
  });
});

describe("createLatestWins (serial mode)", () => {
  it("runs at most one fetch at a time and coalesces to the newest pending args", async () => {
    const a = deferred<string>();
    const fetch = vi
      .fn()
      .mockImplementationOnce(() => a.promise)
      .mockResolvedValue("LAST");
    const apply = vi.fn();
    const req = createLatestWins<[number], string>(fetch, apply, { serial: true });
    const p1 = req(1);
    const p2 = req(2); // queued
    const p3 = req(3); // replaces 2
    expect(fetch).toHaveBeenCalledTimes(1);
    a.resolve("A");
    await Promise.all([p1, p2, p3]);
    expect(fetch).toHaveBeenCalledTimes(2);
    expect(fetch.mock.calls[1][0]).toBe(3);
    expect(apply.mock.calls.map((c) => c[0])).toEqual(["A", "LAST"]);
  });

  it("stays busy until the queue drains", async () => {
    const a = deferred<string>();
    const fetch = vi
      .fn()
      .mockImplementationOnce(() => a.promise)
      .mockResolvedValue("B");
    const busy = vi.fn();
    const req = createLatestWins<[number], string>(fetch, vi.fn(), { serial: true, setBusy: busy });
    const p1 = req(1);
    const p2 = req(2);
    a.resolve("A");
    await Promise.all([p1, p2]);
    expect(busy.mock.calls.map((c) => c[0])).toEqual([true, false]);
  });

  it("keeps serving after a failed fetch", async () => {
    const fetch = vi.fn().mockRejectedValueOnce(new Error("x")).mockResolvedValueOnce("ok");
    const apply = vi.fn();
    const onError = vi.fn();
    const req = createLatestWins<[number], string>(fetch, apply, { serial: true, onError });
    await req(1);
    await req(2);
    expect(onError).toHaveBeenCalledOnce();
    expect(apply).toHaveBeenCalledWith("ok");
  });
});

describe("createLatestWins (serial mode, settle-gap regression)", () => {
  it("a call N microtasks after the previous fetch settles is not lost", async () => {
    for (let ticks = 0; ticks <= 6; ticks++) {
      const a = deferred<string>();
      const fetch = vi
        .fn()
        .mockImplementationOnce(() => a.promise)
        .mockResolvedValue("B");
      const apply = vi.fn();
      const req = createLatestWins<[number], string>(fetch, apply, { serial: true });
      const p1 = req(1);
      a.resolve("A");
      for (let i = 0; i < ticks; i++) await Promise.resolve();
      const p2 = req(2);
      await Promise.all([p1, p2]);
      expect(
        fetch.mock.calls.map((c) => c[0]),
        `ticks=${ticks}`,
      ).toEqual([1, 2]);
      expect(
        apply.mock.calls.map((c) => c[0]),
        `ticks=${ticks}`,
      ).toEqual(["A", "B"]);
    }
  });

  it("a call right after awaiting the fetch promise itself is not lost", async () => {
    const a = deferred<string>();
    const fetch = vi
      .fn()
      .mockImplementationOnce(() => a.promise)
      .mockResolvedValue("B");
    const apply = vi.fn();
    const req = createLatestWins<[number], string>(fetch, apply, { serial: true });
    const p1 = req(1);
    a.resolve("A");
    await a.promise;
    const p2 = req(2);
    await Promise.all([p1, p2]);
    expect(fetch.mock.calls.map((c) => c[0])).toEqual([1, 2]);
    expect(apply.mock.calls.map((c) => c[0])).toEqual(["A", "B"]);
  });
});
