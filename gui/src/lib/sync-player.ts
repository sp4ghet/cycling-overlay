import { get } from "svelte/store";
import { Channel } from "@tauri-apps/api/core";
import { session, activityInfo } from "./stores";
import { syncClip, syncError, bufferedAhead } from "./sync-stores";
import { activityTimeFor } from "./sync";
import { FrameBuffer, shouldRequest, decodeFrameMsg, type LiveStream } from "./overlay-stream";
import { startOverlayStream, stopOverlayStream } from "./tauri";

export const STREAM_FPS = 20;
export const STREAM_WIDTH = 960;
const PLAN_OPTS = { aheadSeconds: 30, minAheadSeconds: 8 };
/** After a stream error, wait this long before requesting again. */
export const ERROR_RETRY_MS = 2000;

/**
 * Streams overlay frames for the playing video and paints them on a canvas.
 * One long-lived instance; call `start(video, canvas)` at the beginning of
 * each playback session and `stop()` when it ends. A repeated `start()`
 * supersedes the previous loop.
 */
export class OverlayPlayer {
  private buffer = new FrameBuffer<ImageBitmap>(STREAM_FPS, 40);
  private raf = 0;
  /** Id of the live stream; -1 = none. Messages from any other id are stale. */
  private streamId = -1;
  /** The stream the backend is rendering right now (null between streams). */
  private live: LiveStream | null = null;
  private requesting = false;
  /** Bumped by stop() and each request; invalidates in-flight resolutions. */
  private epoch = 0;
  /** Raw messages held while the current request's handle is unresolved. */
  private pending: ArrayBuffer[] | null = null;
  /** performance.now() of the last stream error; gates re-requests. */
  private lastErrorAt = -Infinity;
  private lastBufferedRounded = 0;
  private video!: HTMLVideoElement;
  private ctx!: CanvasRenderingContext2D;

  constructor() {
    this.buffer.onEvict = (b) => b.close();
  }

  start(video: HTMLVideoElement, canvas: HTMLCanvasElement): void {
    if (this.raf) cancelAnimationFrame(this.raf); // supersede a running loop
    this.raf = 0;
    this.video = video;
    const ctx = canvas.getContext("2d");
    if (!ctx) {
      syncError.set("canvas 2d context unavailable");
      return;
    }
    this.ctx = ctx;
    const tick = () => {
      this.paint();
      this.plan();
      this.raf = requestAnimationFrame(tick);
    };
    this.raf = requestAnimationFrame(tick);
  }

  stop(): void {
    cancelAnimationFrame(this.raf);
    this.raf = 0;
    this.epoch++; // any in-flight request resolution is now stale
    this.requesting = false;
    if (this.pending) this.pending.length = 0;
    this.pending = null;
    this.live = null;
    const id = this.streamId;
    this.streamId = -1;
    if (id >= 0) stopOverlayStream(id).catch(() => {});
    this.lastErrorAt = -Infinity; // clear the error backoff latch
    // Deliberate cold-resume trade-off: the buffer is discarded on every
    // stop, so resuming re-streams from scratch (a brief "rendering…") in
    // exchange for a simple lifecycle and bounded bitmap memory.
    this.buffer.clear();
    this.lastBufferedRounded = 0;
    bufferedAhead.set(0);
  }

  private activityT(): number {
    const clip = get(syncClip);
    const act = get(activityInfo);
    if (!clip || !act) return NaN;
    return activityTimeFor(
      clip.creation_time_utc,
      this.video.currentTime,
      get(session).clock_offset_seconds,
      act.start_time_utc,
    );
  }

  private paint(): void {
    const t = this.activityT();
    if (!Number.isFinite(t)) return;
    const frame = this.buffer.frameFor(t);
    const { canvas } = this.ctx;
    if (frame) {
      if (canvas.width !== frame.width || canvas.height !== frame.height) {
        canvas.width = frame.width;
        canvas.height = frame.height;
      }
      this.ctx.clearRect(0, 0, canvas.width, canvas.height);
      this.ctx.drawImage(frame, 0, 0);
    }
    const rounded = Math.round(this.buffer.coverageAhead(t));
    if (rounded !== this.lastBufferedRounded) {
      this.lastBufferedRounded = rounded;
      bufferedAhead.set(rounded);
    }
    this.buffer.evictAround(t);
  }

  private plan(): void {
    if (this.requesting) return;
    if (performance.now() - this.lastErrorAt < ERROR_RETRY_MS) return;
    const t = this.activityT();
    if (!Number.isFinite(t)) return;
    const dur = get(activityInfo)?.duration_seconds ?? 0;
    const req = shouldRequest(t, dur, this.live, this.buffer, PLAN_OPTS);
    if (!req) return;
    this.requesting = true;
    this.live = null; // the backend cancels the old stream when this one starts
    const epoch = ++this.epoch;
    const queue: ArrayBuffer[] = [];
    this.pending = queue;
    // The backend keys frames off the *clamped* from_seconds in the handle,
    // but messages can arrive before the invoke resolves — hold them until it
    // does, then drain in arrival order (the stream itself is ordered).
    let from: number | null = null;
    const channel = new Channel<ArrayBuffer>();
    channel.onmessage = (data) => {
      if (epoch !== this.epoch) return; // superseded by stop()/newer request
      if (from === null) queue.push(data);
      else this.onMessage(data, from);
    };
    startOverlayStream(channel, req.from, req.to, STREAM_FPS, STREAM_WIDTH)
      .then((handle) => {
        if (epoch !== this.epoch) {
          // stop() ran mid-flight: the backend stream is live but unwanted.
          stopOverlayStream(handle.id).catch(() => {});
          return;
        }
        this.streamId = handle.id;
        this.live = {
          id: handle.id,
          from: handle.from_seconds,
          to: handle.to_seconds,
          done: false,
        };
        from = handle.from_seconds;
        for (const data of queue.splice(0)) this.onMessage(data, from);
        this.pending = null;
      })
      .catch((e) => {
        if (epoch === this.epoch) syncError.set(String(e));
      })
      .finally(() => {
        this.requesting = false;
      });
  }

  private onMessage(data: ArrayBuffer, from: number): void {
    const msg = decodeFrameMsg(data);
    if (msg.streamId !== this.streamId) return; // stale stream (or stopped)
    if (msg.done) {
      // DONE or ERROR marker: the stream is over; let the planner extend.
      if (this.live && this.live.id === msg.streamId) this.live.done = true;
      if (msg.error) {
        this.lastErrorAt = performance.now();
        if (get(syncError) !== msg.error) syncError.set(msg.error);
      }
      return;
    }
    if (!msg.png) return;
    const key = this.buffer.keyFor(from + msg.frameIndex / STREAM_FPS);
    const streamId = msg.streamId;
    createImageBitmap(new Blob([msg.png], { type: "image/png" }))
      .then((bmp) => {
        if (this.streamId !== streamId) {
          bmp.close(); // stopped/superseded while decoding
          return;
        }
        this.buffer.insert(key, bmp);
      })
      // One undecodable frame must not kill playback. Worst case (every
      // frame of a done stream fails to decode) coverage never builds and
      // the planner re-requests once the stream is done — throttled
      // naturally by the request round-trip; accepted.
      .catch(() => {});
  }
}
