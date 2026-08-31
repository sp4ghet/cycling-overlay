<script lang="ts">
  import { get } from "svelte/store";
  import {
    syncClip,
    clipT,
    clipDisplayMode,
    clipDragging,
    playing,
    loopA,
    loopB,
    videoEl,
  } from "../lib/sync-stores";
  import { requestClipFrame } from "../lib/clip-frame-dispatcher";
  import { formatTimeSpec } from "../lib/time";

  $: duration = $syncClip?.duration_seconds ?? 0;

  let dragging = false;
  const THROTTLE_MS = 100;
  let lastTick = 0;
  /** Newest thumb position seen during a drag; committed on release. */
  let latest: number | null = null;

  // Seeking the playing video happens only on commit (release / keyboard),
  // never per drag tick — the video keeps playing under the drag and jumps
  // once. While playing, `clipT` alone doesn't seek (PreviewPane's follow
  // block is gated on !playing), so the seek is explicit here.
  function seekVideoIfPlaying(v: number) {
    if (!get(playing)) return;
    const el = get(videoEl);
    if (el) el.currentTime = v;
  }

  // `clipT` drives `syncActivityT` -> an overlay render per change, plus a
  // still extract in stills mode, so while dragging it's committed at most
  // every THROTTLE_MS (same discipline as Seekbar.svelte). Non-drag input
  // (keyboard) commits immediately.
  function onInput(e: Event) {
    const v = Number((e.target as HTMLInputElement).value);
    if (!dragging) {
      // Keyboard / programmatic input: commit immediately and refresh the still.
      clipT.set(v);
      seekVideoIfPlaying(v);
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
    seekVideoIfPlaying($clipT);
    if ($clipDisplayMode === "stills") requestClipFrame($clipT, false);
  }
</script>

<!-- Window-level release: a mouseup/touchend outside the thumb (or a cancelled
     touch) must still end the drag; onUp's `dragging` guard makes stray
     events no-ops. -->
<svelte:window on:mouseup={onUp} on:touchend={onUp} on:touchcancel={onUp} />

<section class="seekbar">
  <div class="track">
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
    <!-- Marks beyond the clip (stale/hand-edited session) get no tick rather
         than an overflowing one. -->
    {#if duration > 0}
      {#if $loopA != null && $loopA <= duration}
        <div class="tick" style="left: {($loopA / duration) * 100}%" title="Loop A"></div>
      {/if}
      {#if $loopB != null && $loopB <= duration}
        <div class="tick" style="left: {($loopB / duration) * 100}%" title="Loop B"></div>
      {/if}
    {/if}
  </div>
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
  .track {
    position: relative;
  }
  .seekbar input {
    width: 100%;
  }
  .tick {
    position: absolute;
    top: 0;
    bottom: 0;
    width: 2px;
    background: #6cf;
    pointer-events: none;
  }
  .labels {
    display: flex;
    justify-content: space-between;
    font-size: 0.85rem;
    color: #aaa;
    margin-top: 0.25rem;
  }
</style>
