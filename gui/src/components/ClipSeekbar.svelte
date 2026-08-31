<script lang="ts">
  import { syncClip, clipT, clipDisplayMode, clipDragging } from "../lib/sync-stores";
  import { requestClipFrame } from "../lib/clip-frame-dispatcher";
  import { formatTimeSpec } from "../lib/time";

  $: duration = $syncClip?.duration_seconds ?? 0;

  let dragging = false;
  const THROTTLE_MS = 100;
  let lastTick = 0;
  /** Newest thumb position seen during a drag; committed on release. */
  let latest: number | null = null;

  // `clipT` drives `syncActivityT` -> an overlay render per change, plus a
  // still extract in stills mode, so while dragging it's committed at most
  // every THROTTLE_MS (same discipline as Seekbar.svelte). Non-drag input
  // (keyboard) commits immediately.
  function onInput(e: Event) {
    const v = Number((e.target as HTMLInputElement).value);
    if (!dragging) {
      // Keyboard / programmatic input: commit immediately and refresh the still.
      clipT.set(v);
      if ($clipDisplayMode === "stills") requestClipFrame(v, false);
      return;
    }
    latest = v;
    const now = performance.now();
    if (now - lastTick < THROTTLE_MS) return;
    lastTick = now;
    clipT.set(v);
    if ($clipDisplayMode === "stills") requestClipFrame(v, true);
  }
  function onDown() {
    dragging = true;
    latest = null;
    clipDragging.set(true);
  }
  function onUp() {
    if (!dragging) return;
    dragging = false;
    if (latest !== null) clipT.set(latest);
    // Cleared after the final clipT so App re-requests the overlay full-res.
    clipDragging.set(false);
    if ($clipDisplayMode === "stills") requestClipFrame($clipT, false);
  }
</script>

<!-- Window-level release: a mouseup/touchend outside the thumb (or a cancelled
     touch) must still end the drag; onUp's `dragging` guard makes stray
     events no-ops. -->
<svelte:window on:mouseup={onUp} on:touchend={onUp} on:touchcancel={onUp} />

<section class="seekbar">
  <input
    type="range"
    min="0"
    max={duration}
    step="0.1"
    value={$clipT}
    aria-label="Clip time"
    on:input={onInput}
    on:mousedown={onDown}
    on:touchstart={onDown}
    disabled={!$syncClip}
  />
  <div class="labels">
    <span>clip {formatTimeSpec($clipT)}</span>
    <span>{formatTimeSpec(duration)}</span>
  </div>
</section>

<style>
  .seekbar {
    padding: 0.5rem 1rem;
    background: #1a1a1a;
  }
  .seekbar input {
    width: 100%;
  }
  .labels {
    display: flex;
    justify-content: space-between;
    font-size: 0.85rem;
    color: #aaa;
    margin-top: 0.25rem;
  }
</style>
