import { previewFrame } from "./tauri";
import { previewImage, previewBusy } from "./stores";
import { createLatestWins } from "./latest-wins";

/** Width used while scrubbing: cheap to render/decode, good enough to see motion. */
export const DRAG_WIDTH = 800;

function make() {
  return createLatestWins(
    (t: number, downscaleWidth?: number) => previewFrame(t, downscaleWidth),
    (url) => previewImage.set(url),
    {
      setBusy: (b) => previewBusy.set(b),
      onError: (e) => console.error("preview_frame failed:", e),
    },
  );
}
let run = make();

/**
 * Request a preview frame at `t` (seconds). At most one backend render is in
 * flight; scrub-tick requests issued meanwhile are coalesced so only the
 * newest position renders next - callers can fire freely during a drag
 * without fanning out parallel full-frame renders.
 */
export function requestPreview(t: number, downscaleWidth?: number): Promise<void> {
  return run(t, downscaleWidth);
}

// Test hook — reset module state between tests.
export function __reset(): void {
  run = make();
}
