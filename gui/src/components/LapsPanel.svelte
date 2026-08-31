<script lang="ts">
  import { session, activityInfo, lapInfos, lapsError, previewT } from "../lib/stores";
  import { syncLaps, lapLabel } from "../lib/laps";
  import { requestPreview } from "../lib/preview-dispatcher";
  import { formatTimeSpec } from "../lib/time";
  import type { LapInfo } from "../lib/types";

  let draft = "";
  let busy = false;

  // Laps the user defined (session specs). File laps are listed separately
  // as read-only context when no specs are set.
  $: userLaps = $lapInfos.filter((l) => l.kind !== "file");
  $: fileLaps = $lapInfos.filter((l) => l.kind === "file");

  async function commit(next: string[]): Promise<boolean> {
    busy = true;
    try {
      const ok = await syncLaps(next);
      if (ok) {
        session.update((s) => ({ ...s, laps: next }));
        try {
          await requestPreview($previewT);
        } catch (e) {
          console.debug("preview after laps change failed:", e);
        }
      }
      return ok;
    } finally {
      busy = false;
    }
  }

  async function add() {
    const spec = draft.trim();
    if (!spec) return;
    if (await commit([...$session.laps, spec])) draft = "";
  }

  function remove(index: number) {
    commit($session.laps.filter((_, i) => i !== index));
  }

  function useAsRange(info: LapInfo) {
    session.update((s) => ({
      ...s,
      from_seconds: info.start_seconds,
      to_seconds: info.end_seconds,
    }));
  }

  async function seek(info: LapInfo) {
    previewT.set(info.start_seconds);
    try {
      await requestPreview(info.start_seconds);
    } catch (e) {
      console.debug("seek preview failed:", e);
    }
  }

  function onKeydown(e: KeyboardEvent) {
    if (e.key === "Enter") add();
  }

  const range = (l: LapInfo) =>
    `${formatTimeSpec(l.start_seconds)} → ${formatTimeSpec(l.end_seconds)}`;
</script>

<div class="row laps">
  <label for="lap-spec">Laps</label>
  <div class="add-row">
    <input
      id="lap-spec"
      type="text"
      bind:value={draft}
      on:keydown={onKeydown}
      class:invalid={$lapsError != null}
      placeholder="Strava analysis URL or 0:42:00-1:05:30"
      disabled={!$activityInfo || busy}
    />
    <button on:click={add} disabled={!$activityInfo || busy || !draft.trim()}>Add</button>
  </div>
  {#if !$activityInfo}
    <div class="hint">Load an activity to define laps.</div>
  {/if}
  {#if $lapsError}
    <div class="error" role="alert">{$lapsError}</div>
  {/if}

  {#if userLaps.length > 0}
    <ul class="list">
      {#each userLaps as lap, i (lap.spec + i)}
        <li>
          <button class="seek" title="Seek preview to lap start" on:click={() => seek(lap)}>
            <span class="source">{lapLabel(lap)}</span>
            <span class="range">{range(lap)}</span>
          </button>
          <button
            class="small"
            title="Set the export time range to this lap"
            on:click={() => useAsRange(lap)}
          >
            Use as range
          </button>
          <button class="small remove" title="Remove lap" on:click={() => remove(i)} disabled={busy}
            >×</button
          >
        </li>
      {/each}
    </ul>
  {:else if fileLaps.length > 0}
    <div class="hint">
      {fileLaps.length} lap{fileLaps.length === 1 ? "" : "s"} from the file; adding a lap here replaces
      them.
    </div>
  {/if}
</div>

<style>
  .row {
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
    margin-bottom: 1.25rem;
  }
  .row > label {
    font-weight: 600;
    color: #ddd;
  }
  .add-row {
    display: flex;
    gap: 0.4rem;
  }
  .add-row input {
    flex: 1;
    min-width: 0;
    padding: 0.3rem;
    background: #333;
    color: #eee;
    border: 1px solid #444;
    font-family: ui-monospace, "Cascadia Code", Menlo, monospace;
    font-size: 0.8rem;
  }
  .add-row input.invalid {
    border-color: #a33;
  }
  button {
    padding: 0.3rem 0.8rem;
    background: #333;
    color: #eee;
    border: 1px solid #444;
    cursor: pointer;
  }
  button:hover:not(:disabled) {
    background: #3a3a3a;
  }
  button:disabled {
    color: #777;
    cursor: not-allowed;
  }
  .hint {
    font-size: 0.8rem;
    color: #888;
  }
  .error {
    font-size: 0.8rem;
    color: #f88;
    word-break: break-word;
  }
  .list {
    list-style: none;
    margin: 0.25rem 0 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 0.3rem;
  }
  .list li {
    display: flex;
    align-items: stretch;
    gap: 0.3rem;
  }
  .seek {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 0.1rem;
    text-align: left;
    padding: 0.3rem 0.5rem;
  }
  .source {
    font-size: 0.75rem;
    color: #6ac;
  }
  .range {
    font-family: ui-monospace, "Cascadia Code", Menlo, monospace;
    font-size: 0.8rem;
  }
  .small {
    padding: 0.2rem 0.5rem;
    font-size: 0.75rem;
    align-self: center;
  }
  .remove {
    font-size: 1rem;
    line-height: 1;
  }
</style>
