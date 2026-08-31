import { get } from "svelte/store";
import { Channel } from "@tauri-apps/api/core";
import { session, activityInfo } from "./stores";
import { syncClip, syncError, bufferedAhead } from "./sync-stores";
import { activityTimeFor } from "./sync";
import { FrameBuffer, planRequest, decodeFrameMsg } from "./overlay-stream";
import { startOverlayStream, stopOverlayStream } from "./tauri";

export const STREAM_FPS = 20;
export const STREAM_WIDTH = 960;
const PLAN_OPTS = { aheadSeconds: 30, minAheadSeconds: 8 };

/**
 * Streams overlay frames for the playing video and paints them on a canvas.
 * One instance per playback session; `start(video, canvas)` ... `stop()`.
 */
export class OverlayPlayer {
  private buffer = new FrameBuffer<ImageBitmap>(STREAM_FPS, 40);
  private raf = 0;
  /** Id of the live stream; -1 = none. Messages from any other id are stale. */
  private streamId = -1;
  private requesting = false;
  /** Bumped by stop() and each request; invalidates in-flight resolutions. */
  private epoch = 0;
  /** Raw messages held while the current request's handle is unresolved. */
  private pending: ArrayBuffer[] | null = null;
  private video!: HTMLVideoElement;
  private ctx!: CanvasRenderingContext2D;

  constructor() {
    this.buffer.onEvict = (b) => b.close();
  }

  start(video: HTMLVideoElement, canvas: HTMLCanvasElement): void {
    this.video = video;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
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
    this.epoch++; // any in-flight request resolution is now stale
    if (this.pending) this.pending.length = 0;
    this.pending = null;
    const id = this.streamId;
    this.streamId = -1;
    if (id >= 0) stopOverlayStream(id).catch(() => {});
    this.buffer.clear();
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
    bufferedAhead.set(this.buffer.coverageAhead(t));
    this.buffer.evictAround(t);
  }

  private plan(): void {
    if (this.requesting) return;
    const t = this.activityT();
    if (!Number.isFinite(t)) return;
    const dur = get(activityInfo)?.duration_seconds ?? 0;
    const req = planRequest(t, this.buffer, PLAN_OPTS);
    if (!req || req.from >= dur) return; // coverage simply ends at the activity end
    req.to = Math.min(req.to, dur);
    this.requesting = true;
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
        from = handle.from_seconds;
        for (const data of queue.splice(0)) this.onMessage(data, from);
        this.pending = null;
      })
      .catch((e) => syncError.set(String(e)))
      .finally(() => {
        this.requesting = false;
      });
  }

  private onMessage(data: ArrayBuffer, from: number): void {
    const msg = decodeFrameMsg(data);
    if (msg.streamId !== this.streamId) return; // stale stream (or stopped)
    if (msg.error) {
      syncError.set(msg.error);
      return;
    }
    if (msg.done || !msg.png) return; // planner requests more when needed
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
      .catch(() => {}); // one undecodable frame must not kill playback
  }
}
