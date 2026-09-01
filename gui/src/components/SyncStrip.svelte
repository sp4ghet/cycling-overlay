<script lang="ts">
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
    <div class="row error" role="alert">{$syncError}</div>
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
</style>
