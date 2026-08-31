/**
 * Wrap an async fetch so only the newest request's result is applied.
 *
 * Concurrent mode (default): every call starts a fetch immediately; a slower,
 * older response is dropped when a newer one has already been applied. Same
 * idea as `preview-dispatcher.ts`, generalised.
 *
 * Serial mode (`serial: true`): at most one fetch is in flight; calls made
 * while busy are coalesced so that only the newest arguments run afterwards.
 * Use this for expensive external processes (ffmpeg) that must not fan out.
 */
export interface LatestWinsOptions {
  serial?: boolean;
  setBusy?: (busy: boolean) => void;
  onError?: (e: unknown) => void;
}

export function createLatestWins<A extends unknown[], R>(
  fetch: (...args: A) => Promise<R>,
  apply: (result: R) => void,
  opts: LatestWinsOptions = {},
): (...args: A) => Promise<void> {
  const onError = opts.onError ?? ((e) => console.error("latest-wins fetch failed:", e));
  let nextId = 0;
  let lastApplied = -1;

  async function runOne(args: A): Promise<void> {
    const id = nextId++;
    try {
      const r = await fetch(...args);
      if (id > lastApplied) {
        lastApplied = id;
        apply(r);
      }
    } catch (e) {
      onError(e);
    }
  }

  if (!opts.serial) {
    return async (...args: A) => {
      opts.setBusy?.(true);
      try {
        await runOne(args);
      } finally {
        opts.setBusy?.(false);
      }
    };
  }

  // Serial: one in flight, newest pending args replace older pending ones.
  let inFlight: Promise<void> | null = null;
  let pending: A | null = null;
  let drained: Promise<void> = Promise.resolve();

  async function drain(): Promise<void> {
    while (pending) {
      const args = pending;
      pending = null;
      await runOne(args);
    }
  }

  return (...args: A) => {
    pending = args;
    if (!inFlight) {
      opts.setBusy?.(true);
      inFlight = drain().finally(() => {
        inFlight = null;
        opts.setBusy?.(false);
      });
      drained = inFlight;
    }
    return drained;
  };
}
