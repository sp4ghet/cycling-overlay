/** Frames keyed by round(activityT * fps). Generic so tests can store strings. */
export class FrameBuffer<T> {
  private map = new Map<number, T>();
  onEvict: (v: T) => void = () => {};
  constructor(
    readonly fps: number,
    readonly capSeconds: number,
  ) {}
  get size(): number {
    return this.map.size;
  }
  keyFor(activityT: number): number {
    return Math.round(activityT * this.fps);
  }
  insert(key: number, v: T): void {
    const old = this.map.get(key);
    if (old !== undefined) this.onEvict(old);
    this.map.set(key, v);
  }
  /** Nearest stored frame within one frame period, else null. */
  frameFor(activityT: number): T | null {
    const k = this.keyFor(activityT);
    for (const cand of [k, k - 1, k + 1]) {
      const v = this.map.get(cand);
      if (v !== undefined) return v;
    }
    return null;
  }
  /** Contiguous seconds buffered forward of `activityT` (inclusive frame periods). */
  coverageAhead(activityT: number): number {
    let k = this.keyFor(activityT);
    if (!this.map.has(k)) return 0;
    while (this.map.has(k + 1)) k++;
    return (k + 1) / this.fps - activityT;
  }
  /** Drop frames beyond the cap, furthest from `playheadT` first. */
  evictAround(playheadT: number): void {
    const cap = Math.max(1, Math.round(this.capSeconds * this.fps));
    if (this.map.size <= cap) return;
    const center = this.keyFor(playheadT);
    const keys = [...this.map.keys()].sort((a, b) => Math.abs(b - center) - Math.abs(a - center));
    for (const k of keys) {
      if (this.map.size <= cap) break;
      const v = this.map.get(k)!;
      this.map.delete(k);
      this.onEvict(v);
    }
  }
  clear(): void {
    for (const v of this.map.values()) this.onEvict(v);
    this.map.clear();
  }
}

export interface PlanOpts {
  aheadSeconds: number;
  minAheadSeconds: number;
}

/** Next [from, to] to request, or null when coverage suffices. */
export function planRequest<T>(
  playheadT: number,
  buffer: FrameBuffer<T>,
  opts: PlanOpts,
): { from: number; to: number } | null {
  const covered = buffer.coverageAhead(playheadT);
  if (covered >= opts.minAheadSeconds) return null;
  const from = covered > 0 ? playheadT + covered : playheadT;
  return { from, to: playheadT + opts.aheadSeconds };
}

/** The stream the player believes the backend is (or was) rendering. */
export interface LiveStream {
  id: number;
  from: number;
  to: number;
  /** True once the DONE or ERROR marker arrived. */
  done: boolean;
}

/**
 * Planner that is aware of the in-flight stream: never cancel a healthy
 * stream that is already rendering what we need; do request when the stream
 * ended (and coverage is low), or the playhead escaped its range.
 * Returns the clamped [from, to] to request, or null.
 */
export function shouldRequest<T>(
  playheadT: number,
  activityDuration: number,
  live: LiveStream | null,
  buffer: FrameBuffer<T>,
  opts: PlanOpts,
): { from: number; to: number } | null {
  if (live && !live.done && playheadT <= live.to) {
    // Still rendering: wait when the playhead is inside its range, OR when
    // the stream is an extension starting right where buffered coverage ends
    // (steady state: requests fire from playheadT + covered, ahead of the
    // playhead). Either way it is rendering what we need next — don't cancel,
    // even if the wanted lookahead extends past live.to (extend on done).
    const eps = 1 / buffer.fps;
    const coveredTo = playheadT + buffer.coverageAhead(playheadT);
    if (playheadT >= live.from - eps || live.from <= coveredTo + eps) return null;
    // Playhead escaped (seek/offset nudge): plan a fresh request.
  }
  const req = planRequest(playheadT, buffer, opts);
  if (!req || req.from >= activityDuration) return null;
  return { from: req.from, to: Math.min(req.to, activityDuration) };
}

/** `frameIndex` of the end-of-stream marker (empty payload). */
export const DONE_INDEX = 0xffffffff;
/** `frameIndex` of the stream-error marker (payload = UTF-8 message). */
export const ERROR_INDEX = 0xfffffffe;

export interface FrameMsg {
  streamId: number;
  frameIndex: number;
  png: ArrayBuffer | null;
  done: boolean;
  error: string | null;
}

/**
 * Parse one channel message: 8-byte LE header (streamId, frameIndex) + payload.
 * `frameIndex` DONE_INDEX ends the stream cleanly; ERROR_INDEX ends it with a
 * UTF-8 error message as the payload; anything else is a PNG frame.
 */
export function decodeFrameMsg(data: ArrayBuffer): FrameMsg {
  if (data.byteLength < 8) {
    return { streamId: 0, frameIndex: 0, png: null, done: true, error: "short message" };
  }
  const dv = new DataView(data);
  const streamId = dv.getUint32(0, true);
  const frameIndex = dv.getUint32(4, true);
  if (frameIndex === DONE_INDEX) {
    return { streamId, frameIndex, png: null, done: true, error: null };
  }
  if (frameIndex === ERROR_INDEX) {
    const error = data.byteLength > 8 ? new TextDecoder().decode(data.slice(8)) : "stream failed";
    return { streamId, frameIndex, png: null, done: true, error };
  }
  return { streamId, frameIndex, png: data.slice(8), done: false, error: null };
}
