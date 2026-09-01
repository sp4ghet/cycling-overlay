/**
 * Wrap an async fetch so at most one is in flight and only the newest
 * request's result is applied: calls made while busy are coalesced so that
 * only the newest arguments run once the current fetch settles. Use this for
 * expensive external work (an ffmpeg extract, a full overlay render) that
 * must not fan out into parallel processes.
 */
export interface LatestWinsOptions {
  setBusy?: (busy: boolean) => void;
  onError?: (e: unknown) => void;
}

export function createLatestWins<A extends unknown[], R>(
  fetch: (...args: A) => Promise<R>,
  apply: (result: R) => void,
  opts: LatestWinsOptions = {},
): (...args: A) => Promise<void> {
  const onError = opts.onError ?? ((e) => console.error("latest-wins fetch failed:", e));

  async function runOne(args: A): Promise<void> {
    try {
      apply(await fetch(...args));
    } catch (e) {
      onError(e);
    }
  }

  // One in flight, newest pending args replace older pending ones.
  // `inFlight` is cleared inside `drain`'s own `finally` so it happens in the
  // same tick as the final `pending` check - no window where a new call sees a
  // stale `inFlight` and is silently dropped.
  let inFlight: Promise<void> | null = null;
  let pending: A | null = null;

  async function drain(): Promise<void> {
    try {
      while (pending) {
        const args = pending;
        pending = null;
        await runOne(args);
      }
    } finally {
      inFlight = null;
      opts.setBusy?.(false);
    }
  }

  return (...args: A) => {
    pending = args;
    if (!inFlight) {
      // Assign `inFlight` before signalling busy: a subscriber reacting to
      // busy=true may re-enter synchronously, and must see the drain as
      // already running so its args are queued rather than starting a second
      // drain that swallows them. `drain` runs synchronously up to its first
      // await, so the first `pending` is consumed before `setBusy` is called.
      inFlight = drain();
      opts.setBusy?.(true);
    }
    return inFlight;
  };
}
