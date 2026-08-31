//! Overlay frame streaming for sync playback: renders a time range through
//! the parallel pipeline and pushes ordered PNG frames to the frontend.
//!
//! # Wire contract
//!
//! Each channel message is an 8-byte little-endian header followed by a
//! payload: `stream_id: u32 | frame_index: u32 | payload`.
//!
//! - Frame message: `frame_index` counts from 0 within the stream and the
//!   payload is a PNG. The frame's activity time is
//!   `from_seconds + frame_index / fps`, with `from_seconds` the *clamped*
//!   value returned by `start_overlay_stream`.
//! - Done marker: `frame_index == DONE_INDEX` (`u32::MAX`), empty payload —
//!   the stream finished.
//! - Error marker: `frame_index == ERROR_INDEX` (`u32::MAX - 1`), payload is
//!   a UTF-8 error message — the stream failed mid-render.
//!
//! Cancelled streams just stop: no marker is sent after cancellation.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc::sync_channel, Arc, Mutex};
use std::thread;
use std::time::Duration;

use activity::Activity;
use layout::Layout;
use rayon::iter::{ParallelBridge, ParallelIterator};
use render::pipeline::{FrameScheduler, ReorderBuffer};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::State;
use tiny_skia::{Color, Pixmap};

use crate::state::AppState;

/// Hard limits: the frontend asks for 20 fps / ~960 px; anything wildly
/// beyond that is a bug, not a preference.
const MAX_FPS: u32 = 60;

/// Longest span one stream request may cover, in seconds.
const MAX_SPAN_SECONDS: f64 = 120.0;

/// `frame_index` of the end-of-stream marker message (empty payload).
pub const DONE_INDEX: u32 = u32::MAX;
/// `frame_index` of the stream-error marker message (payload = UTF-8 message).
pub const ERROR_INDEX: u32 = u32::MAX - 1;

/// One message = 8-byte little-endian header (stream_id, frame_index) + PNG.
pub fn encode_frame_msg(stream_id: u32, frame_index: u32, png: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(8 + png.len());
    v.extend_from_slice(&stream_id.to_le_bytes());
    v.extend_from_slice(&frame_index.to_le_bytes());
    v.extend_from_slice(png);
    v
}

pub struct StreamParams {
    pub from_seconds: f64,
    pub to_seconds: f64,
    pub fps: u32,
    pub width: u32,
}

/// Validate + clamp a stream request against the activity/layout.
/// Returns (from, to, fps, width) or a user-facing error.
pub fn validate(
    p: &StreamParams,
    activity_duration: f64,
    canvas_width: u32,
) -> Result<(f64, f64, u32, u32), String> {
    if !(p.from_seconds.is_finite() && p.to_seconds.is_finite()) {
        return Err("stream range must be finite".into());
    }
    if p.fps == 0 || p.fps > MAX_FPS {
        return Err(format!("fps out of range (1..={}): {}", MAX_FPS, p.fps));
    }
    if p.width == 0 || p.width > canvas_width {
        return Err(format!(
            "width out of range (1..={}): {}",
            canvas_width, p.width
        ));
    }
    let from = p.from_seconds.max(0.0);
    let to = p.to_seconds.min(activity_duration);
    if to <= from {
        return Err("stream range is empty after clamping".into());
    }
    if to - from > MAX_SPAN_SECONDS {
        return Err(format!("stream span too long (max {} s)", MAX_SPAN_SECONDS));
    }
    Ok((from, to, p.fps, p.width))
}

/// Render `[from, to]` at `fps`, downscaled to `width`, calling `sink`
/// with (frame_index, png_bytes) IN ORDER. Checks `cancel` per frame.
#[allow(clippy::too_many_arguments)]
pub fn render_range(
    layout: &Layout,
    activity: &Activity,
    from: f64,
    to: f64,
    fps: u32,
    width: u32,
    cancel: &Arc<AtomicBool>,
    sink: &mut dyn FnMut(u32, Vec<u8>),
) -> Result<(), String> {
    let (src_w, src_h) = (layout.canvas.width, layout.canvas.height);
    let scale = (width as f32 / src_w as f32).min(1.0);
    let (dw, dh) = (
        (src_w as f32 * scale).round().max(1.0) as u32,
        (src_h as f32 * scale).round().max(1.0) as u32,
    );

    let sch = FrameScheduler::new(
        Duration::from_secs_f64(from),
        Duration::from_secs_f64(to),
        fps,
    );
    let total = sch.total_frames();
    const BUFFER_CAP: usize = 64;
    let (tx, rx) = sync_channel::<(u64, Vec<u8>)>(BUFFER_CAP);

    // Per-worker text scratch reused across frames (glyph caches are the
    // expensive part of `TextCtx::new`); the `Pixmap` stays per-frame.
    thread_local! {
        static TEXT: RefCell<render::TextCtx> = RefCell::new(render::TextCtx::new());
    }

    // Workers render in parallel; this thread drains the reorder buffer so
    // the sink sees frames in order.
    thread::scope(|s| {
        let worker_cancel = Arc::clone(cancel);
        let worker = s.spawn(move || -> Result<(), String> {
            sch.par_bridge().try_for_each_init(
                || tx.clone(),
                |sender, (idx, t)| -> Result<(), String> {
                    if worker_cancel.load(Ordering::Relaxed) {
                        return Err("cancelled".into());
                    }
                    let mut full = Pixmap::new(src_w, src_h).ok_or("pixmap alloc failed")?;
                    TEXT.with(|text| {
                        render::render_frame(
                            layout,
                            activity,
                            t,
                            &mut text.borrow_mut(),
                            &mut full,
                            Color::TRANSPARENT,
                        )
                    })
                    .map_err(|e| e.to_string())?;
                    let png = if scale < 1.0 {
                        let mut small = Pixmap::new(dw, dh).ok_or("downscale alloc failed")?;
                        small.draw_pixmap(
                            0,
                            0,
                            full.as_ref(),
                            &tiny_skia::PixmapPaint::default(),
                            tiny_skia::Transform::from_scale(scale, scale),
                            None,
                        );
                        small.encode_png()
                    } else {
                        full.encode_png()
                    }
                    .map_err(|e| e.to_string())?;
                    sender.send((idx, png)).map_err(|e| e.to_string())?;
                    Ok(())
                },
            )
        });
        // Drain in order on this thread. Stop sinking the moment `cancel`
        // is set (the sink itself may set it).
        let mut buf = ReorderBuffer::new(BUFFER_CAP);
        let mut emitted: u64 = 0;
        while emitted < total && !cancel.load(Ordering::Relaxed) {
            match rx.recv() {
                Ok((idx, png)) => {
                    buf.push(idx, png);
                    for ready in buf.drain_ready() {
                        if cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        sink(emitted as u32, ready);
                        emitted += 1;
                    }
                }
                Err(_) => break, // workers gone (cancel or error)
            }
        }
        // Unblock any worker still parked in `send` so the scope can close.
        drop(rx);
        match worker.join() {
            Ok(Ok(())) => Ok(()),
            // A cancelled stream just stops; a real render error propagates.
            Ok(Err(e)) => {
                if cancel.load(Ordering::Relaxed) {
                    Ok(())
                } else {
                    Err(e)
                }
            }
            Err(_) => Err("render worker panicked".to_string()),
        }
    })
}

#[derive(Default)]
pub struct StreamState {
    /// `(stream_id, cancel flag)` of the active stream.
    inner: Mutex<Option<(u32, Arc<AtomicBool>)>>,
    next_id: AtomicU32,
}

/// What `start_overlay_stream` returns: the stream id plus the *clamped*
/// range actually being rendered (the frontend keys frames off this `from`).
#[derive(serde::Serialize, Clone, Copy)]
pub struct StreamHandle {
    pub id: u32,
    pub from_seconds: f64,
    pub to_seconds: f64,
}

/// Start streaming overlay frames over `channel`.
///
/// Returns the stream id and the clamped `[from, to]` range. Each message is
/// `stream_id: u32 LE | frame_index: u32 LE | payload`; a frame's activity
/// time is `from_seconds + frame_index / fps`. The stream ends with a done
/// marker (`frame_index == DONE_INDEX`, empty payload) or an error marker
/// (`frame_index == ERROR_INDEX`, payload = UTF-8 message); cancelled
/// streams just stop without a marker. Starting a new stream cancels the
/// active one.
#[tauri::command]
pub fn start_overlay_stream(
    app_state: State<AppState>,
    stream_state: State<StreamState>,
    channel: Channel,
    from_seconds: f64,
    to_seconds: f64,
    fps: u32,
    width: u32,
) -> Result<StreamHandle, String> {
    let (layout, activity) = app_state.snapshot().ok_or("no activity/layout loaded")?;
    let (from, to, fps, width) = validate(
        &StreamParams {
            from_seconds,
            to_seconds,
            fps,
            width,
        },
        activity.duration().as_secs_f64(),
        layout.canvas.width,
    )?;

    let cancel = Arc::new(AtomicBool::new(false));
    let id = stream_state.next_id.fetch_add(1, Ordering::Relaxed) + 1;
    {
        let mut g = stream_state.inner.lock().map_err(|e| e.to_string())?;
        if let Some((_, old)) = g.replace((id, Arc::clone(&cancel))) {
            old.store(true, Ordering::Relaxed); // cancel the previous stream
        }
    }

    // Detached on purpose: the thread touches only owned snapshots and the
    // channel, so process exit is safe at any point, and the single-active-
    // stream rule above bounds how many can overlap (an old stream only
    // finishes frames already in flight after its flag is set).
    thread::spawn(move || {
        let c2 = Arc::clone(&cancel);
        let result = render_range(
            &layout,
            &activity,
            from,
            to,
            fps,
            width,
            &c2,
            &mut |idx, png| {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let _ = channel.send(InvokeResponseBody::Raw(encode_frame_msg(id, idx, &png)));
            },
        );
        if !cancel.load(Ordering::Relaxed) {
            let marker = match result {
                Ok(()) => encode_frame_msg(id, DONE_INDEX, &[]),
                Err(e) => encode_frame_msg(id, ERROR_INDEX, e.as_bytes()),
            };
            let _ = channel.send(InvokeResponseBody::Raw(marker));
        }
    });
    Ok(StreamHandle {
        id,
        from_seconds: from,
        to_seconds: to,
    })
}

/// Cancel the stream with `stream_id`. A stale id (not the active stream)
/// is a no-op, so a late stop can't kill a newer stream.
#[tauri::command]
pub fn stop_overlay_stream(stream_state: State<StreamState>, stream_id: u32) -> Result<(), String> {
    let mut g = stream_state.inner.lock().map_err(|e| e.to_string())?;
    if let Some((id, flag)) = g.as_ref() {
        if *id == stream_id {
            flag.store(true, Ordering::Relaxed);
            *g = None;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_msg_layout() {
        let m = encode_frame_msg(7, 300, &[0x89, 0x50]);
        assert_eq!(m.len(), 10);
        assert_eq!(u32::from_le_bytes(m[0..4].try_into().unwrap()), 7);
        assert_eq!(u32::from_le_bytes(m[4..8].try_into().unwrap()), 300);
        assert_eq!(&m[8..], &[0x89, 0x50]);
    }

    #[test]
    fn validate_clamps_and_rejects() {
        let p = |from, to, fps, width| StreamParams {
            from_seconds: from,
            to_seconds: to,
            fps,
            width,
        };
        assert_eq!(
            validate(&p(-5.0, 100.0, 20, 960), 3600.0, 1920).unwrap(),
            (0.0, 100.0, 20, 960)
        );
        assert!(validate(&p(10.0, 10.0, 20, 960), 3600.0, 1920).is_err()); // empty
        assert!(validate(&p(0.0, 200.0, 20, 960), 3600.0, 1920).is_err()); // span > 120 s
        assert!(validate(&p(-5.0, 4000.0, 20, 960), 3600.0, 1920).is_err()); // span after clamping
        assert!(validate(&p(0.0, 10.0, 0, 960), 3600.0, 1920).is_err()); // fps 0
        assert!(validate(&p(0.0, 10.0, 61, 960), 3600.0, 1920).is_err()); // fps cap
        assert!(validate(&p(0.0, 10.0, 20, 4000), 3600.0, 1920).is_err()); // width cap
        assert!(validate(&p(f64::NAN, 10.0, 20, 960), 3600.0, 1920).is_err());
        assert!(validate(&p(3900.0, 4000.0, 20, 960), 3600.0, 1920).is_err()); // fully past end
    }

    #[test]
    fn render_range_yields_ordered_pngs() {
        // 5 frames of the real short.gpx through the real pipeline into a Vec.
        let ws = std::env::current_dir().unwrap();
        let root = ws.parent().unwrap().parent().unwrap(); // gui/src-tauri -> repo root
        let mut activity = activity::load_gpx(&root.join("examples/short.gpx")).unwrap();
        activity.prepare();
        let layout: Layout = serde_json::from_str(
            &std::fs::read_to_string(root.join("examples/layout.json")).unwrap(),
        )
        .unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut got: Vec<(u32, Vec<u8>)> = Vec::new();
        render_range(
            &layout,
            &activity,
            0.0,
            1.0,
            5,
            480,
            &cancel,
            &mut |idx, png| got.push((idx, png)),
        )
        .unwrap();
        assert_eq!(got.len(), 5);
        for (i, (idx, png)) in got.iter().enumerate() {
            assert_eq!(*idx, i as u32, "in order");
            assert_eq!(&png[0..4], &[0x89, 0x50, 0x4E, 0x47], "PNG magic");
        }
        // IHDR: width at bytes 16..20, height at 20..24 (big-endian).
        let png = &got[0].1;
        assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), 480);
        assert_eq!(u32::from_be_bytes(png[20..24].try_into().unwrap()), 270);
    }

    #[test]
    fn frame_msg_markers() {
        let done = encode_frame_msg(3, DONE_INDEX, &[]);
        assert_eq!(done.len(), 8);
        assert_eq!(u32::from_le_bytes(done[4..8].try_into().unwrap()), u32::MAX);
        let err = encode_frame_msg(3, ERROR_INDEX, b"pixmap alloc failed");
        assert_eq!(
            u32::from_le_bytes(err[4..8].try_into().unwrap()),
            u32::MAX - 1
        );
        assert_eq!(&err[8..], b"pixmap alloc failed");
    }

    #[test]
    fn render_range_cancel_mid_stream() {
        let ws = std::env::current_dir().unwrap();
        let root = ws.parent().unwrap().parent().unwrap();
        let mut activity = activity::load_gpx(&root.join("examples/short.gpx")).unwrap();
        activity.prepare();
        let layout: Layout = serde_json::from_str(
            &std::fs::read_to_string(root.join("examples/layout.json")).unwrap(),
        )
        .unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let c2 = Arc::clone(&cancel);
        let mut got = 0usize;
        // Cancelling from inside the sink stops the stream without an error.
        render_range(
            &layout,
            &activity,
            0.0,
            2.0,
            5,
            480,
            &cancel,
            &mut |_, _| {
                got += 1;
                c2.store(true, Ordering::Relaxed);
            },
        )
        .unwrap();
        assert!(got >= 1, "at least the first frame lands");
        assert!(
            got < 10,
            "cancel stops the stream early (total would be 10)"
        );
    }

    #[test]
    fn render_range_honours_cancel() {
        let ws = std::env::current_dir().unwrap();
        let root = ws.parent().unwrap().parent().unwrap();
        let mut activity = activity::load_gpx(&root.join("examples/short.gpx")).unwrap();
        activity.prepare();
        let layout: Layout = serde_json::from_str(
            &std::fs::read_to_string(root.join("examples/layout.json")).unwrap(),
        )
        .unwrap();
        let cancel = Arc::new(AtomicBool::new(true)); // cancelled before start
        let mut n = 0usize;
        render_range(
            &layout,
            &activity,
            0.0,
            2.0,
            5,
            480,
            &cancel,
            &mut |_, _| n += 1,
        )
        .unwrap();
        assert_eq!(n, 0);
    }
}
