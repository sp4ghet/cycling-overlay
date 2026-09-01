<script lang="ts">
  import { convertFileSrc } from "@tauri-apps/api/core";
  import { previewImage, previewBusy, layoutInfo, activityInfo } from "../lib/stores";
  import {
    syncMode,
    syncClip,
    syncClipPath,
    clipT,
    clipDisplayMode,
    clipFrameImage,
    videoAvailable,
    syncActivityT,
  } from "../lib/sync-stores";
  import { inRange } from "../lib/sync";
  import { requestClipFrame } from "../lib/clip-frame-dispatcher";
  import { ffmpegMissing } from "../lib/runtime-stores";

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

  function onVideoMeta() {
    clearTimeout(metaTimer);
    if (!video || video.videoWidth === 0) return;
    video.currentTime = $clipT;
    // First successful load for this clip: prefer video. A remount of the
    // same clip (Sync off/on) keeps whatever mode the user picked via the
    // badge toggle in SyncStrip. Metadata that arrives after the timeout
    // still enables the badge - it just no longer auto-switches, so the
    // user isn't yanked out of stills they've settled into.
    if (!$videoAvailable) {
      videoAvailable.set(true);
      if (!videoTimedOut) clipDisplayMode.set("video");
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
  // Keep the (paused) video on the clip time chosen via the seekbar.
  $: if (video && $clipDisplayMode === "video" && Math.abs(video.currentTime - $clipT) > 0.05) {
    video.currentTime = $clipT;
  }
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
              class="clip"
              class:hidden={$clipDisplayMode !== "video"}
              src={videoSrc}
              preload="metadata"
              muted
              playsinline
              on:loadedmetadata={onVideoMeta}
              on:error={onVideoError}
            />
          {/key}
        {/if}
        {#if $clipDisplayMode === "stills" && $clipFrameImage}
          <img class="clip" src={$clipFrameImage} alt="Clip frame" />
        {/if}
      {/if}
      {#if $previewImage && overlayVisible}
        <img class="overlay" src={$previewImage} alt="Preview frame" />
      {/if}
      {#if $syncMode && $syncClip && !overlayVisible}
        <div class="hint">clip time is outside the activity</div>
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
  .canvas .overlay {
    width: 100%;
    height: 100%;
    object-fit: contain;
    display: block;
  }
  .overlay,
  .clip {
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
