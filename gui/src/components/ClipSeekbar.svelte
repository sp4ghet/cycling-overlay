<script lang="ts">
  import { syncClip, clipT, clipDisplayMode } from "../lib/sync-stores";
  import { requestClipFrame } from "../lib/clip-frame-dispatcher";
  import { formatTimeSpec } from "../lib/time";

  $: duration = $syncClip?.duration_seconds ?? 0;

  let dragging = false;
  const THROTTLE_MS = 100;
  let lastTick = 0;

  function onInput(e: Event) {
    const v = Number((e.target as HTMLInputElement).value);
    clipT.set(v);
    if ($clipDisplayMode !== "stills" || !dragging) return;
    const now = performance.now();
    if (now - lastTick < THROTTLE_MS) return;
    lastTick = now;
    requestClipFrame(v, true);
  }
  function onDown() {
    dragging = true;
  }
  function onUp() {
    if (!dragging) return;
    dragging = false;
    if ($clipDisplayMode === "stills") requestClipFrame($clipT, false);
  }
</script>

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
    on:mouseup={onUp}
    on:touchstart={onDown}
    on:touchend={onUp}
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
