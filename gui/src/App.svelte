<script lang="ts">
  import { onMount, onDestroy } from "svelte";
  import { get } from "svelte/store";
  import { open } from "@tauri-apps/plugin-dialog";
  import type { UnlistenFn } from "@tauri-apps/api/event";
  import PreviewPane from "./components/PreviewPane.svelte";
  import Seekbar from "./components/Seekbar.svelte";
  import SyncStrip from "./components/SyncStrip.svelte";
  import ClipSeekbar from "./components/ClipSeekbar.svelte";
  import Sidebar from "./components/Sidebar.svelte";
  import ExportFooter from "./components/ExportFooter.svelte";
  import StartupBanner from "./components/StartupBanner.svelte";
  import {
    sessionLoad,
    probeFfmpeg,
    probeCli,
    loadActivity,
    loadLayout,
    watchLayout,
    previewFrame,
    onLayoutReloaded,
    onLayoutError,
  } from "./lib/tauri";
  import { requestPreview, DRAG_WIDTH } from "./lib/preview-dispatcher";
  import { session, previewT, previewImage, activityInfo, layoutInfo } from "./lib/stores";
  import { ffmpegMissing, cliMissing, loadError } from "./lib/runtime-stores";
  import {
    syncMode,
    syncClip,
    syncActivityT,
    syncError,
    clipT,
    clipDragging,
    clipDisplayMode,
    clipFrameImage,
    videoAvailable,
    playing,
    loopA,
    loopB,
  } from "./lib/sync-stores";
  import { loadSyncClip } from "./lib/sync-actions";
  import { requestClipFrame } from "./lib/clip-frame-dispatcher";

  let layoutError: string | null = null;
  // Tauri event unlisteners and store unsubscribers, all released on destroy.
  const unlistens: UnlistenFn[] = [];

  onMount(async () => {
    let s;
    try {
      s = await sessionLoad();
      // Migrate legacy codec IDs: an earlier build stored `prores_4444`,
      // but clap actually accepts `prores4444`. Rewrite the field so the
      // dropdown + argv stay consistent.
      if (s.codec === "prores_4444") {
        s = { ...s, codec: "prores4444" };
      }
      session.set(s);
    } catch (e) {
      console.error("session_load failed:", e);
      return;
    }

    probeFfmpeg(s.ffmpeg_path_override ?? undefined)
      .then(() => ffmpegMissing.set(false))
      .catch(() => ffmpegMissing.set(true));
    probeCli(s.cli_path_override ?? undefined)
      .then(() => cliMissing.set(false))
      .catch(() => cliMissing.set(true));

    // Session-restore: re-hydrate the backend AppState from the persisted
    // paths. Without this, the sidebar shows the old paths but the backend
    // has no activity/layout loaded — so preview, watcher, and export are
    // all broken until the user re-picks the files manually.
    const restoreErrors: string[] = [];
    if (s.input_path) {
      try {
        const info = await loadActivity(s.input_path);
        activityInfo.set(info);
      } catch (e) {
        restoreErrors.push(`activity ${s.input_path} (${e})`);
        // The clip is meaningless without the activity it maps onto.
        session.update((cur) => ({ ...cur, input_path: null, sync_clip_path: null }));
      }
    }
    if (s.layout_path) {
      try {
        const info = await loadLayout(s.layout_path);
        layoutInfo.set(info);
        await watchLayout(s.layout_path);
      } catch (e) {
        restoreErrors.push(`layout ${s.layout_path} (${e})`);
        session.update((cur) => ({ ...cur, layout_path: null }));
      }
    }
    // The clip is re-probed rather than reused: `probe_clip` is also what
    // grants asset-protocol scope for its path. Sync mode stays off; ticking
    // it shows the restored clip and offset (the first still is fetched then,
    // not here - no 4K extract on the startup path).
    if (s.sync_clip_path && get(activityInfo)) {
      await loadSyncClip(s.sync_clip_path, { fetchFrame: false });
      const err = get(syncError);
      if (err) {
        restoreErrors.push(`sync clip ${s.sync_clip_path} (${err})`);
        session.update((cur) => ({ ...cur, sync_clip_path: null }));
      }
    }
    // Hydrate A–B loop marks — after the clip restore, because `loadSyncClip`
    // resets marks (they're per-clip, and it also nulls `session.sync_loop`,
    // so a successful restore writes them back). Marks without their clip are
    // dropped. `loopOn` is never auto-enabled — a hand-edited session file
    // with degenerate marks (b <= a + gap) must not pin the playhead;
    // SyncStrip's guard keeps such a pair disabled.
    const marks = s.sync_loop;
    if (marks && get(syncClip)) {
      loopA.set(marks.a);
      loopB.set(marks.b);
      session.update((cur) => ({ ...cur, sync_loop: marks }));
    }
    if (restoreErrors.length > 0) {
      loadError.set(`Could not restore previous session: ${restoreErrors.join("; ")}`);
    }

    // Render an initial preview if both are loaded.
    if (get(activityInfo) && get(layoutInfo)) {
      const t0 = s.from_seconds ?? 0;
      previewT.set(t0);
      try {
        const url = await previewFrame(t0);
        previewImage.set(url);
      } catch (e) {
        console.debug("initial preview after restore failed:", e);
      }
    }

    const u1 = await onLayoutReloaded(async () => {
      layoutError = null;
      const t = get(previewT);
      try {
        await requestPreview(t);
      } catch (e) {
        console.error("preview after layout-reloaded failed:", e);
      }
    });
    const u2 = await onLayoutError((msg) => {
      layoutError = msg;
    });

    // Sync mode: the overlay follows the activity time implied by
    // (clip, clipT, offset). Out-of-range times still render (the renderer
    // clamps; PreviewPane hides the overlay) so the frame is fresh once back
    // in range. Downscaled while the clip seekbar is dragged.
    const canPreview = () => get(activityInfo) !== null && get(layoutInfo) !== null;
    function renderSync() {
      // During playback the canvas owns the overlay; `clipT` ticks at ~10 Hz
      // and must not trigger a still render per tick. The `playing`
      // subscription below restores the sharp still once playback ends.
      if (get(playing)) return;
      if (!get(syncMode) || !get(syncClip) || !canPreview()) return;
      const t = get(syncActivityT);
      if (!Number.isFinite(t)) return;
      previewT.set(t);
      requestPreview(t, get(clipDragging) ? DRAG_WIDTH : undefined);
    }
    const unsubSyncT = syncActivityT.subscribe(() => renderSync());
    // Release: re-request full-res at the final position.
    const unsubDrag = clipDragging.subscribe((dragging) => {
      if (!dragging) renderSync();
    });
    // `derived` dedupes equal numbers, so a layout (re)load doesn't re-emit
    // `syncActivityT`; re-render explicitly.
    const unsubLayout = layoutInfo.subscribe(() => renderSync());
    // `syncActivityT` doesn't depend on `syncMode`, so toggling needs its own
    // hook: on -> jump to the sync time; off -> back where the user was.
    // Svelte invokes the subscriber immediately; that initial call is skipped
    // since the restore block above already rendered the first frame.
    let syncModeInitial = true;
    let preSyncT = get(session).from_seconds ?? 0;
    const unsubSyncMode = syncMode.subscribe((on) => {
      if (syncModeInitial) {
        syncModeInitial = false;
        return;
      }
      if (on) {
        preSyncT = get(previewT);
        // First still is fetched lazily (restore skips it).
        if (get(syncClip) && get(clipDisplayMode) === "stills" && get(clipFrameImage) === null) {
          requestClipFrame(get(clipT), false);
        }
        renderSync();
      } else if (canPreview()) {
        const t = Number.isFinite(preSyncT) ? preSyncT : (get(session).from_seconds ?? 0);
        previewT.set(t);
        requestPreview(t);
      }
    });
    // Playback end: the canvas layer goes away; re-request the sharp
    // full-res still at wherever the playhead stopped.
    const unsubPlaying = playing.subscribe((p) => {
      if (!p) renderSync();
    });
    unlistens.push(u1, u2, unsubSyncT, unsubDrag, unsubLayout, unsubSyncMode, unsubPlaying);
  });

  onDestroy(() => {
    unlistens.forEach((u) => u());
  });

  async function setCliPath() {
    const path = await open({ multiple: false });
    if (typeof path !== "string") return;
    session.update((s) => ({ ...s, cli_path_override: path }));
    probeCli(path)
      .then(() => cliMissing.set(false))
      .catch(() => cliMissing.set(true));
  }

  async function setFfmpegPath() {
    const path = await open({ multiple: false });
    if (typeof path !== "string") return;
    session.update((s) => ({ ...s, ffmpeg_path_override: path }));
    probeFfmpeg(path)
      .then(() => ffmpegMissing.set(false))
      .catch(() => ffmpegMissing.set(true));
  }

  // Space toggles sync playback (mirroring the transport's Play button), but
  // never while typing in a field, and only when the transport is shown
  // (sync mode, decodable video, video display mode).
  function isEditable(t: EventTarget | null): boolean {
    if (!(t instanceof HTMLElement)) return false;
    // Range inputs (the seekbars) don't take Space — exempt them so Space
    // still toggles playback right after a seekbar drag left one focused.
    if (t instanceof HTMLInputElement) return t.type !== "range";
    return ["TEXTAREA", "SELECT"].includes(t.tagName) || t.isContentEditable;
  }
  function onKey(e: KeyboardEvent) {
    if (e.code !== "Space" || e.repeat) return;
    if (!get(syncMode) || !get(videoAvailable) || get(clipDisplayMode) !== "video") return;
    if (isEditable(e.target)) return;
    // Also swallows the browser's space-activation of a focused button, so a
    // click on Play followed by Space doesn't double-toggle.
    e.preventDefault();
    playing.update((p) => !p);
  }
</script>

<svelte:window on:keydown={onKey} />

<div class="root">
  {#if $ffmpegMissing}
    <StartupBanner kind="ffmpeg" onSetPath={setFfmpegPath} />
  {/if}
  {#if $cliMissing}
    <StartupBanner kind="cli" onSetPath={setCliPath} />
  {/if}
  {#if $loadError}
    <div class="load-error" role="alert">
      <span>{$loadError}</span>
      <button class="dismiss" on:click={() => loadError.set(null)} aria-label="Dismiss">×</button>
    </div>
  {/if}
  {#if layoutError}
    <div class="layout-error" role="alert">
      <span>Layout parse error: {layoutError}</span>
    </div>
  {/if}

  <div class="app">
    <main class="main">
      <PreviewPane />
      {#if $syncMode}
        <SyncStrip />
        <ClipSeekbar />
      {:else}
        <Seekbar />
      {/if}
    </main>
    <Sidebar />
    <ExportFooter />
  </div>
</div>

<style>
  .root {
    display: flex;
    flex-direction: column;
    height: 100vh;
    width: 100vw;
  }
  .app {
    flex: 1 1 auto;
    display: grid;
    grid-template-columns: 1fr 320px;
    grid-template-rows: 1fr auto;
    grid-template-areas:
      "main sidebar"
      "footer footer";
    min-height: 0;
  }
  .main {
    grid-area: main;
    display: flex;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
  }
  :global(.sidebar) {
    grid-area: sidebar;
    overflow-y: auto;
  }
  :global(.footer) {
    grid-area: footer;
  }
  .layout-error {
    background: #844;
    color: #ffeeee;
    padding: 0.4rem 1rem;
    font-size: 0.85rem;
  }
  .load-error {
    background: #a33;
    color: white;
    padding: 0.5rem 1rem;
    font-size: 0.9rem;
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 1rem;
  }
  .load-error .dismiss {
    background: transparent;
    border: 0;
    color: white;
    font-size: 1.3rem;
    line-height: 1;
    cursor: pointer;
    padding: 0 0.3rem;
  }
  .load-error .dismiss:hover {
    color: #eee;
  }
</style>
