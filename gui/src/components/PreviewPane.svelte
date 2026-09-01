<script lang="ts">
  import { onDestroy } from "svelte";
  import { get } from "svelte/store";
  import { convertFileSrc } from "@tauri-apps/api/core";
  import { previewImage, previewBusy, layoutInfo, activityInfo, session } from "../lib/stores";
  import {
    syncMode,
    syncClip,
    syncClipPath,
    clipT,
    clipDisplayMode,
    clipFrameImage,
    videoAvailable,
    syncActivityT,
    syncError,
    playing,
    loopA,
    loopB,
    loopOn,
    bufferedAhead,
    videoEl,
    clipDragging,
    LOOP_MIN_GAP,
  } from "../lib/sync-stores";
  import { inRange } from "../lib/sync";
  import { requestClipFrame } from "../lib/clip-frame-dispatcher";
  import { ffmpegMissing } from "../lib/runtime-stores";
  import { OverlayPlayer } from "../lib/sync-player";

  // The inner `.canvas` wrapper is sized to the layout's aspect ratio so
  // the outlined box shows the actual render surface, not the whole pane.
  // The checkerboard lives inside the canvas only — transparent regions
  // inside the rect show the board; area outside the rect is solid dark.
  $: aspect = $layoutInfo ? `${$layoutInfo.width} / ${$layoutInfo.height}` : "16 / 9";

  // In sync mode the overlay is hidden while the clip maps outside the
  // activity; `requestPreview` still runs (the renderer clamps) so the frame
  // is fresh once back in range.
  $: overlayVisible =
    !$syncMode ||
    !$syncClip ||
    ($activityInfo !== null && inRange($syncActivityT, $activityInfo.duration_seconds));

  // Only after a successful probe: `probe_clip` is what grants asset-protocol
  // scope for the path, so a bare path is not enough to mount the video.
  $: videoSrc = $syncClip && $syncClipPath ? convertFileSrc($syncClipPath) : null;

  let video: HTMLVideoElement | undefined;

  // Try HTML5 playback; WebView2 often lacks HEVC, in which case the element
  // errors (or never reports metadata) and we stay in stills mode. Stills is
  // the default, so a video that never fires `loadedmetadata` needs no state
  // change - it just stays hidden. The timeout only makes sure a very late
  // `loadedmetadata` doesn't flip the mode after the user has settled in.
  //
  // The timer is tied to the element's lifecycle (a `use:` action), not to
  // `videoSrc`: the element only exists while Sync is on, so a src-driven
  // timer would expire with nothing mounted (e.g. session restore) and then
  // wrongly veto the real `loadedmetadata` once the user ticks Sync.
  const VIDEO_META_TIMEOUT_MS = 3000;
  let metaTimer: ReturnType<typeof setTimeout> | undefined;
  let videoTimedOut = false;

  function metadataTimeout(_el: HTMLVideoElement) {
    clearTimeout(metaTimer);
    videoTimedOut = false;
    metaTimer = setTimeout(() => {
      videoTimedOut = true;
    }, VIDEO_META_TIMEOUT_MS);
    return {
      destroy() {
        clearTimeout(metaTimer);
      },
    };
  }

  // Publishes the mounted <video> so SyncStrip (A/B set) and ClipSeekbar
  // (seek-while-playing) can reach the playhead. Unmount — clip remount via
  // `{#key}`, Sync off — also ends any running playback.
  function registerVideo(el: HTMLVideoElement) {
    videoEl.set(el);
    return {
      destroy() {
        videoEl.set(null);
        playing.set(false);
      },
    };
  }

  function onVideoMeta() {
    clearTimeout(metaTimer);
    if (videoTimedOut || !video || video.videoWidth === 0) return;
    video.currentTime = $clipT;
    // First successful load for this clip: prefer video. A remount of the
    // same clip (Sync off/on) keeps whatever mode the user picked via the
    // badge toggle in SyncStrip.
    if (!$videoAvailable) {
      videoAvailable.set(true);
      clipDisplayMode.set("video");
    }
  }
  function onVideoError() {
    clearTimeout(metaTimer);
    videoAvailable.set(false);
    const wasVideo = $clipDisplayMode === "video";
    clipDisplayMode.set("stills");
    // Falling back from video: fetch the still for where the user already is.
    // In stills mode already, the current still stays valid.
    if (wasVideo) requestClipFrame($clipT, false);
  }
  // Keep the (paused) video on the clip time chosen via the seekbar. During
  // playback the video drives `clipT` (see onTimeUpdate), not the reverse.
  $: if (
    video &&
    !$playing &&
    $clipDisplayMode === "video" &&
    Math.abs(video.currentTime - $clipT) > 0.05
  ) {
    video.currentTime = $clipT;
  }

  // ---- Sync playback ------------------------------------------------------
  // One long-lived player; `playing` is the single source of truth. Any path
  // that clears it (Pause button, Space, the video element firing `pause` or
  // `ended` on its own, video unmount) lands in the reactive block below,
  // which pauses the element and stops the canvas player.
  const player = new OverlayPlayer();
  let canvasEl: HTMLCanvasElement | undefined;

  $: if ($playing && video && canvasEl) {
    // On the tick where `playing` flips true the canvas isn't mounted yet;
    // its `bind:this` re-runs this block, so start happens one flush later.
    player.start(video, canvasEl);
    video
      .play()
      .then(() => {
        // A successful (re)start supersedes any stale playback error.
        if (get(syncError)?.startsWith("playback failed")) syncError.set(null);
      })
      .catch((e) => {
        // Benign play/pause race: pausing while the play() promise is still
        // pending (e.g. during a loop-wrap seek) rejects with AbortError.
        // That pause already set `playing` false — nothing to surface or undo.
        if (e?.name === "AbortError") return;
        syncError.set(`playback failed: ${e}`);
        playing.set(false);
      });
  } else if (!$playing) {
    video?.pause();
    player.stop();
  }

  function onVideoPause() {
    // Commit the playhead before flipping `playing`: `clipT` lags the video
    // by up to ~100 ms (throttle below), and the !playing follow block would
    // otherwise rewind the video to that stale position.
    if (video) clipT.set(video.currentTime);
    playing.set(false);
  }

  // Stale-overlay flash on pause: the fresh full-res still takes ~100 ms to
  // land, and `$previewImage` still holds the pre-play frame — swapping the
  // canvas for the <img> at once would flash that stale overlay. `lingering`
  // keeps the canvas (its last painted frame, i.e. the current playhead)
  // mounted and the overlay <img> hidden until a still arrives *after* the
  // pause; both flip in the same flush, so the fresh <img> replaces the
  // canvas with no stale frame in between. An emission while `lingering` is
  // necessarily post-pause: renderSync is guarded during playback, so nothing
  // lands mid-play. Both subscriptions live for the component's life
  // (released in onDestroy) — repeated pauses reuse them, no per-pause churn.
  // The timeout is a backstop: if no still ever lands (preview path
  // unavailable, Sync turned off mid-linger), don't hold the stale canvas or
  // hide the still forever.
  const LINGER_MAX_MS = 1000;
  let lingering = false;
  let wasPlaying = false;
  let lingerTimer: ReturnType<typeof setTimeout> | undefined;
  function clearLinger() {
    clearTimeout(lingerTimer);
    lingering = false;
  }
  const unsubLinger = playing.subscribe((p) => {
    if (p) clearLinger();
    else if (wasPlaying && get(syncClip)) {
      clearTimeout(lingerTimer);
      lingering = true;
      lingerTimer = setTimeout(() => (lingering = false), LINGER_MAX_MS);
    }
    wasPlaying = p;
  });
  const unsubStillArrived = previewImage.subscribe(() => {
    if (lingering) clearLinger();
  });

  // While playing the video drives `clipT` so the seekbar follows, throttled
  // to ~10 Hz. Each set re-derives `syncActivityT`, but App's subscriber is a
  // no-op during playback (renderSync guards on `playing`) — the canvas owns
  // the overlay; no per-tick still renders. The A→B jump only fires for a
  // valid pair (b > a + 0.05) so degenerate marks can't pin the playhead.
  const TIMEUPDATE_THROTTLE_MS = 100;
  let lastClipTPush = 0;
  function onTimeUpdate() {
    if (!video || !$playing) return;
    // While the seekbar thumb is held the user is choosing a position: skip
    // both the follow (no thumb fight) and the loop jump.
    if (get(clipDragging)) return;
    const a = get(loopA);
    const b = get(loopB);
    if (get(loopOn) && a != null && b != null && b > a + LOOP_MIN_GAP && video.currentTime >= b) {
      // The wrap seek can stall ~100-300 ms on 4K HEVC while the decoder
      // rebuffers at A; accepted for v1.
      video.currentTime = a;
      clipT.set(a);
      lastClipTPush = performance.now();
      return;
    }
    const now = performance.now();
    if (now - lastClipTPush < TIMEUPDATE_THROTTLE_MS) return;
    lastClipTPush = now;
    clipT.set(video.currentTime);
  }

  onDestroy(() => {
    playing.set(false);
    player.stop();
    clearTimeout(lingerTimer);
    unsubLinger();
    unsubStillArrived();
  });
</script>

<section class="preview" class:busy={$previewBusy}>
  {#if $layoutInfo}
    <div class="canvas" style="aspect-ratio: {aspect};">
      <!-- In-flow, zero-height sizing element: every visible layer is
           absolutely positioned, so this is what gives the aspect-ratio box
           its width (capped by the pane) regardless of which layers exist. -->
      <div class="spacer" style="width: {$layoutInfo.width}px;"></div>
      {#if $syncMode && $syncClip}
        {#if videoSrc}
          <!-- Keyed on the probed info object (fresh per `loadSyncClip`), so
               re-picking the same path remounts the element and re-runs the
               metadata probe instead of staying in stills. -->
          {#key $syncClip}
            <!-- svelte-ignore a11y-media-has-caption -->
            <video
              bind:this={video}
              use:metadataTimeout
              use:registerVideo
              class="clip"
              class:hidden={$clipDisplayMode !== "video"}
              src={videoSrc}
              preload={$videoAvailable ? "auto" : "metadata"}
              muted={$playing ? $session.sync_muted : true}
              playsinline
              on:loadedmetadata={onVideoMeta}
              on:error={onVideoError}
              on:timeupdate={onTimeUpdate}
              on:pause={onVideoPause}
              on:ended={onVideoPause}
            />
          {/key}
        {/if}
        {#if $clipDisplayMode === "stills" && $clipFrameImage}
          <img class="clip" src={$clipFrameImage} alt="Clip frame" />
        {/if}
        {#if $playing || lingering}
          <!-- Live overlay during playback: above the video layer, replacing
               the full-res still <img> below while it runs. Lingers after a
               pause until the fresh still arrives (see `lingering`). -->
          <canvas class="clip-canvas" bind:this={canvasEl}></canvas>
        {/if}
      {/if}
      {#if $previewImage && overlayVisible && !$playing && !lingering}
        <img class="overlay" src={$previewImage} alt="Preview frame" />
      {/if}
      {#if $syncMode && $syncClip && !overlayVisible}
        <div class="hint">clip time is outside the activity</div>
      {/if}
      {#if $playing && $bufferedAhead === 0 && overlayVisible}
        <div class="hint">rendering…</div>
      {/if}
    </div>
    <div class="caption">
      <span>{$layoutInfo.width} × {$layoutInfo.height}</span>
      <label
        class="toggle"
        title={$ffmpegMissing
          ? "ffmpeg/ffprobe required"
          : !$activityInfo
            ? "Load an activity first"
            : "Compare against a clip"}
      >
        <input
          type="checkbox"
          bind:checked={$syncMode}
          disabled={!$activityInfo || $ffmpegMissing}
        />
        Sync
      </label>
    </div>
  {:else}
    <div class="empty">Load an activity and layout to see a preview.</div>
  {/if}
</section>

<style>
  .preview {
    flex: 1 1 auto;
    min-height: 0;
    display: flex;
    flex-direction: column;
    justify-content: center;
    align-items: center;
    gap: 0.35rem;
    padding: 1rem;
    background: #111;
  }
  .canvas {
    position: relative;
    max-width: 100%;
    max-height: 100%;
    display: flex;
    outline: 1px solid #555;
    background-color: #333;
    background-image:
      linear-gradient(45deg, #444 25%, transparent 25%),
      linear-gradient(-45deg, #444 25%, transparent 25%),
      linear-gradient(45deg, transparent 75%, #444 75%),
      linear-gradient(-45deg, transparent 75%, #444 75%);
    background-size: 20px 20px;
    background-position:
      0 0,
      0 10px,
      10px -10px,
      -10px 0;
  }
  .spacer {
    max-width: 100%;
    height: 0;
  }
  .canvas .clip,
  .canvas .clip-canvas,
  .canvas .overlay {
    width: 100%;
    height: 100%;
    object-fit: contain;
    display: block;
  }
  .overlay,
  .clip,
  .clip-canvas {
    position: absolute;
    inset: 0;
  }
  .hidden {
    display: none;
  }
  .hint {
    position: absolute;
    inset: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    color: #f99;
    background: rgba(0, 0, 0, 0.4);
    font-size: 0.9rem;
  }
  .caption {
    display: flex;
    gap: 1rem;
    align-items: center;
    font-size: 0.75rem;
    color: #666;
    font-family: ui-monospace, "Cascadia Code", Menlo, monospace;
  }
  .toggle {
    display: flex;
    gap: 0.3rem;
    align-items: center;
    cursor: pointer;
    color: #aaa;
  }
  .empty {
    color: #888;
    font-size: 0.95rem;
  }
  .busy {
    opacity: 0.85;
  }
</style>
