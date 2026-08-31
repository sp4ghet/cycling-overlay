import { describe, it, expect } from "vitest";
import { FrameBuffer, planRequest, shouldRequest, decodeFrameMsg } from "./overlay-stream";

function buf(fps = 20): FrameBuffer<string> {
  return new FrameBuffer<string>(fps, 40); // 40 s cap = 800 frames at 20fps
}

describe("FrameBuffer", () => {
  it("stores and retrieves by nearest activity time", () => {
    const b = buf();
    b.insert(100, "A"); // key 100 = t 5.0s
    expect(b.frameFor(5.0)).toBe("A");
    expect(b.frameFor(5.02)).toBe("A"); // nearest
    expect(b.frameFor(7.0)).toBeNull(); // too far (> 1 frame period)
  });

  it("evicts furthest-from-playhead beyond the cap", () => {
    const b = new FrameBuffer<string>(1, 3); // 1 fps, 3 frame cap
    const evicted: string[] = [];
    b.onEvict = (v) => evicted.push(v);
    b.insert(0, "t0");
    b.insert(1, "t1");
    b.insert(2, "t2");
    b.insert(10, "t10"); // playhead near 10 -> t0 is furthest
    b.evictAround(10);
    expect(b.size).toBe(3);
    expect(evicted).toEqual(["t0"]);
    expect(b.frameFor(10)).toBe("t10");
  });

  it("coverage reports contiguous seconds ahead", () => {
    const b = buf(2); // 2 fps
    for (const k of [10, 11, 12, 13]) b.insert(k, "x"); // t 5.0..6.5
    expect(b.coverageAhead(5.0)).toBeCloseTo(2.0, 5); // through 13/2 + period
    expect(b.coverageAhead(6.5)).toBeCloseTo(0.5, 5);
    expect(b.coverageAhead(8.0)).toBe(0);
  });

  it("replacing a key fires onEvict for the old frame", () => {
    const b = buf();
    const evicted: string[] = [];
    b.onEvict = (v) => evicted.push(v);
    b.insert(100, "old");
    b.insert(100, "new");
    expect(evicted).toEqual(["old"]);
    expect(b.frameFor(5.0)).toBe("new");
    expect(b.size).toBe(1);
  });

  it("clear() evicts every stored frame", () => {
    const b = buf();
    const evicted: string[] = [];
    b.onEvict = (v) => evicted.push(v);
    b.insert(100, "A");
    b.insert(101, "B");
    b.clear();
    expect(evicted.sort()).toEqual(["A", "B"]);
    expect(b.size).toBe(0);
    expect(b.frameFor(5.0)).toBeNull();
  });

  it("coverageAhead with a fractional playhead measures to the frame edge", () => {
    const b = buf(); // 20 fps
    b.insert(100, "A"); // t 5.0s, frame period through 5.05s
    expect(b.coverageAhead(5.02)).toBeCloseTo(0.03, 5);
  });
});

describe("planRequest", () => {
  const opts = { aheadSeconds: 30, minAheadSeconds: 8 };
  it("cold start requests a full window from the playhead", () => {
    const b = buf();
    expect(planRequest(100, b, opts)).toEqual({ from: 100, to: 130 });
  });
  it("returns null while coverage is sufficient", () => {
    const b = buf();
    for (let k = 2000; k < 2000 + 20 * 20; k++) b.insert(k, "x"); // 100..120s
    expect(planRequest(100, b, opts)).toBeNull(); // 20s ahead > minAhead
  });
  it("extends from the end of coverage, not the playhead", () => {
    const b = buf();
    for (let k = 2000; k < 2000 + 6 * 20; k++) b.insert(k, "x"); // 100..106s
    expect(planRequest(100, b, opts)).toEqual({ from: 106, to: 130 });
  });
  it("a big seek starts a fresh window", () => {
    const b = buf();
    for (let k = 2000; k < 2000 + 20 * 20; k++) b.insert(k, "x"); // 100..120s
    expect(planRequest(500, b, opts)).toEqual({ from: 500, to: 530 });
  });
});

describe("decodeFrameMsg", () => {
  it("splits header and png on a normal frame", () => {
    const bytes = new Uint8Array([7, 0, 0, 0, 44, 1, 0, 0, 0x89, 0x50]);
    const m = decodeFrameMsg(bytes.buffer);
    expect(m).toEqual({
      streamId: 7,
      frameIndex: 300,
      png: expect.anything(),
      done: false,
      error: null,
    });
    expect(new Uint8Array(m.png!)).toEqual(new Uint8Array([0x89, 0x50]));
  });

  it("flags the DONE marker", () => {
    const m = decodeFrameMsg(new Uint8Array([7, 0, 0, 0, 255, 255, 255, 255]).buffer);
    expect(m.done).toBe(true);
    expect(m.png).toBeNull();
    expect(m.error).toBeNull();
  });

  it("decodes the ERROR marker payload as a UTF-8 message", () => {
    const msg = new TextEncoder().encode("boom");
    const bytes = new Uint8Array(8 + msg.length);
    bytes.set([7, 0, 0, 0, 254, 255, 255, 255]);
    bytes.set(msg, 8);
    const m = decodeFrameMsg(bytes.buffer);
    expect(m.done).toBe(true);
    expect(m.png).toBeNull();
    expect(m.error).toBe("boom");
  });

  it("falls back to a generic message on an empty ERROR payload", () => {
    const m = decodeFrameMsg(new Uint8Array([7, 0, 0, 0, 254, 255, 255, 255]).buffer);
    expect(m.done).toBe(true);
    expect(m.png).toBeNull();
    expect(m.error).toBe("stream failed");
  });

  it("treats a short message (< 8 bytes) as a terminal error", () => {
    const m = decodeFrameMsg(new Uint8Array([1, 2, 3]).buffer);
    expect(m).toEqual({
      streamId: 0,
      frameIndex: 0,
      png: null,
      done: true,
      error: "short message",
    });
  });
});

describe("shouldRequest", () => {
  const opts = { aheadSeconds: 30, minAheadSeconds: 8 };
  const dur = 1000;

  it("cold start with no live stream requests a full window", () => {
    expect(shouldRequest(100, dur, null, buf(), opts)).toEqual({ from: 100, to: 130 });
  });

  it("waits on a live unfinished stream covering the playhead", () => {
    const live = { id: 1, from: 100, to: 130, done: false };
    expect(shouldRequest(100, dur, live, buf(), opts)).toBeNull();
    // Lookahead extends past live.to, but the stream is still rendering: wait.
    expect(shouldRequest(129, dur, live, buf(), opts)).toBeNull();
  });

  it("extends past a finished stream when coverage runs low", () => {
    const b = buf();
    for (let k = 2000; k < 2000 + 6 * 20; k++) b.insert(k, "x"); // 100..106s buffered
    const live = { id: 1, from: 100, to: 106, done: true };
    expect(shouldRequest(100, dur, live, b, opts)).toEqual({ from: 106, to: 130 });
  });

  it("waits on an unfinished extension stream contiguous with coverage", () => {
    // Steady state: coverage runs [122, 130), the extension stream starts at
    // its end (130). The playhead is behind live.from, but the stream is
    // rendering exactly what comes next — must NOT be cancelled.
    const b = buf();
    for (let k = 122 * 20; k < 130 * 20; k++) b.insert(k, "x");
    const live = { id: 1, from: 130, to: 152, done: false };
    expect(shouldRequest(122.5, dur, live, b, opts)).toBeNull();
  });

  it("re-requests when the playhead escapes the live range", () => {
    const live = { id: 1, from: 100, to: 130, done: false };
    expect(shouldRequest(500, dur, live, buf(), opts)).toEqual({ from: 500, to: 530 }); // seek fwd
    expect(shouldRequest(50, dur, live, buf(), opts)).toEqual({ from: 50, to: 80 }); // seek back
  });

  it("clamps to the activity end and skips past it", () => {
    expect(shouldRequest(990, dur, null, buf(), opts)).toEqual({ from: 990, to: 1000 });
    expect(shouldRequest(1000, dur, null, buf(), opts)).toBeNull();
  });
});
