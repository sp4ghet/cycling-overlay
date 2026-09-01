<script lang="ts">
  import { get } from "svelte/store";
  import { open } from "@tauri-apps/plugin-dialog";
  import { session } from "../lib/stores";
  import {
    syncClip,
    syncClipPath,
    clipT,
    clipDisplayMode,
    videoAvailable,
    syncError,
    syncActivityT,
    playing,
    loopA,
    loopB,
    loopOn,
    bufferedAhead,
    videoEl,
    LOOP_MIN_GAP,
  } from "../lib/sync-stores";
  import { loadSyncClip } from "../lib/sync-actions";
  import { requestClipFrame } from "../lib/clip-frame-dispatcher";
  import { formatOffsetArg, stepOffset } from "../lib/sync";
  import { formatTimeSpec } from "../lib/time";

  const STEPS = [-10, -1, -0.1, 0.1, 1, 10];
  let copied = false;

  $: offset = $session.clock_offset_seconds;
  $: arg = formatOffsetArg(offset);
  $: fileName = $syncClipPath?.split(/[\\/]/).pop() ?? "";

  async function pickClip() {
    const path = await open({
      multiple: false,
      filters: [{ name: "Video", extensions: ["mp4", "mov", "MP4", "MOV"] }],
    });
    if (typeof path !== "string") return;
    await loadSyncClip(path);
  }

  // The `syncActivityT` derived store reacts to `session.clock_offset_seconds`,
  // so updating the session is all that's needed to re-render the overlay.
  function setOffset(v: number) {
    if (!Number.isFinite(v)) return;
    session.update((s) => ({ ...s, clock_offset_seconds: v }));
  }
  function nudge(step: number) {
    setOffset(stepOffset(offset, step));
  }
  function onOffsetInput(e: Event) {
    const el = e.target as HTMLInputElement;
    const v = el.valueAsNumber;
    if (Number.isFinite(v)) setOffset(v);
    else el.value = String(offset); // NaN (empty/garbage): keep the current offset
  }
  // Escape hatch for a <video> that "loads" but decodes black: flip to stills.
  // Only meaningful once the element reported metadata for this clip.
  function toggleDisplayMode() {
    if (!$videoAvailable) return;
    if ($clipDisplayMode === "video") {
      playing.set(false); // stills can't play; end any running playback first
      clipDisplayMode.set("stills");
      requestClipFrame($clipT, false);
    } else {
      clipDisplayMode.set("video");
    }
  }
  async function copyArg() {
    try {
      await navigator.clipboard.writeText(arg);
      copied = true;
      setTimeout(() => (copied = false), 1200);
    } catch (e) {
      syncError.set(`copy failed: ${e}`);
    }
  }
  function fmtSigned(t: number): string {
    return (t < 0 ? "-" : "") + formatTimeSpec(Math.abs(t));
  }

  // ---- Playback transport -------------------------------------------------
  // The strip only flips stores; PreviewPane owns the elements and reacts to
  // `playing` (play/pause the video, start/stop the canvas player).
  function togglePlay() {
    playing.update((p) => !p);
  }
  function toggleMute() {
    session.update((s) => ({ ...s, sync_muted: !s.sync_muted }));
  }
  /** The live playhead: the mounted video when present, else the seekbar. */
  function currentClipTime(): number {
    return get(videoEl)?.currentTime ?? get(clipT);
  }
  // Marks are always stored (swapped into order if reversed), but a pair too
  // close together (b <= a + LOOP_MIN_GAP) never enables the loop — a jump on
  // such a pair would pin the playhead. Only a valid pair is persisted.
  function storeMarks(a: number | null, b: number | null) {
    if (a != null && b != null && a > b) [a, b] = [b, a];
    loopA.set(a);
    loopB.set(b);
    if (!(a != null && b != null && b > a + LOOP_MIN_GAP)) loopOn.set(false);
    session.update((s) => ({
      ...s,
      sync_loop: a != null && b != null ? { a, b } : null,
    }));
  }
  function setA() {
    storeMarks(currentClipTime(), get(loopB));
  }
  function setB() {
    storeMarks(get(loopA), currentClipTime());
  }
  function clearLoop() {
    loopOn.set(false);
    loopA.set(null);
    loopB.set(null);
    session.update((s) => ({ ...s, sync_loop: null }));
  }
</script>

<section class="strip">
  <div class="row">
    <button on:click={pickClip}>Browse clip…</button>
    {#if $syncClip}
      <span class="name" title={$syncClipPath}>{fileName}</span>
      <span class="meta">starts {$syncClip.creation_time_utc}</span>
      <button
        class="badge"
        disabled={!$videoAvailable}
        title={$videoAvailable
          ? `Switch to ${$clipDisplayMode === "video" ? "stills" : "video"}`
          : "Stills via ffmpeg (video not decodable here)"}
        on:click={toggleDisplayMode}>{$clipDisplayMode}</button
      >
      {#if $syncClip.video_codec}
        <span class="meta"
          >{$syncClip.video_codec}{$syncClip.pix_fmt ? ` / ${$syncClip.pix_fmt}` : ""}</span
        >
      {/if}
    {:else}
      <span class="meta">Pick a clip to compare against the overlay.</span>
    {/if}
  </div>
  {#if $clipDisplayMode === "video" && $videoAvailable}
    <div class="row">
      <button on:click={togglePlay}>{$playing ? "Pause" : "Play"}</button>
      <button on:click={toggleMute} aria-label={$session.sync_muted ? "Unmute" : "Mute"}>
        {$session.sync_muted ? "🔇" : "🔊"}
      </button>
      <span class="label">A</span>
      <button class="nudge" on:click={setA} aria-label="Set loop start">set</button>
      {#if $loopA != null}<span class="mark">{formatTimeSpec($loopA)}</span>{/if}
      <span class="label">B</span>
      <button class="nudge" on:click={setB} aria-label="Set loop end">set</button>
      {#if $loopB != null}<span class="mark">{formatTimeSpec($loopB)}</span>{/if}
      <button
        class="nudge"
        on:click={() => loopOn.update((v) => !v)}
        disabled={$loopA == null || $loopB == null || $loopB <= $loopA + LOOP_MIN_GAP}
        aria-label="Toggle A-B loop"
      >
        loop {$loopOn ? "on" : "off"}
      </button>
      <button
        class="nudge"
        on:click={clearLoop}
        disabled={$loopA == null && $loopB == null}
        aria-label="Clear loop marks"
      >
        clear
      </button>
      {#if $playing}<span class="meta">buffered {$bufferedAhead.toFixed(0)}s</span>{/if}
    </div>
  {/if}
  <div class="row">
    <span class="label">Clock offset</span>
    {#each STEPS.slice(0, 3) as s}
      <button class="nudge" on:click={() => nudge(s)}>{s}s</button>
    {/each}
    <input
      class="offset"
      type="number"
      step="0.1"
      value={offset}
      aria-label="Clock offset in seconds"
      on:change={onOffsetInput}
    />
    <span class="unit">s</span>
    {#each STEPS.slice(3) as s}
      <button class="nudge" on:click={() => nudge(s)}>+{s}s</button>
    {/each}
    <code class="arg">{arg}</code>
    <button on:click={copyArg}>{copied ? "Copied" : "Copy"}</button>
  </div>
  {#if $syncClip && !Number.isNaN($syncActivityT)}
    <div class="row meta">activity time {fmtSigned($syncActivityT)}</div>
  {/if}
  {#if $syncError}
    <div class="row error" role="alert">
      <span>{$syncError}</span>
      <button class="dismiss" on:click={() => syncError.set(null)} aria-label="Dismiss">×</button>
    </div>
  {/if}
</section>

<style>
  .strip {
    background: #1e1e1e;
    border-top: 1px solid #333;
    padding: 0.4rem 1rem;
    display: flex;
    flex-direction: column;
    gap: 0.35rem;
    font-size: 0.85rem;
    color: #ccc;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    flex-wrap: wrap;
  }
  .name {
    font-family: ui-monospace, "Cascadia Code", Menlo, monospace;
    max-width: 24rem;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .meta {
    color: #888;
  }
  .badge {
    background: #345;
    color: #cde;
    border: 0;
    padding: 0 0.4rem;
    border-radius: 3px;
    font: inherit;
    font-size: 0.75rem;
    cursor: pointer;
  }
  .badge:disabled {
    cursor: default;
    opacity: 0.8;
  }
  .label {
    color: #aaa;
    margin-right: 0.25rem;
  }
  .nudge {
    padding: 0.1rem 0.4rem;
    font-family: ui-monospace, "Cascadia Code", Menlo, monospace;
  }
  .mark {
    font-family: ui-monospace, "Cascadia Code", Menlo, monospace;
    color: #9d9;
  }
  .offset {
    width: 5.5rem;
    font-family: ui-monospace, "Cascadia Code", Menlo, monospace;
  }
  .unit {
    color: #888;
  }
  .arg {
    margin-left: auto;
    background: #111;
    padding: 0.15rem 0.5rem;
    border-radius: 3px;
    color: #9d9;
  }
  .error {
    color: #f99;
  }
  .error .dismiss {
    margin-left: auto;
    background: transparent;
    border: 0;
    color: #f99;
    font-size: 1.1rem;
    line-height: 1;
    cursor: pointer;
    padding: 0 0.3rem;
  }
  .error .dismiss:hover {
    color: #fcc;
  }
</style>
