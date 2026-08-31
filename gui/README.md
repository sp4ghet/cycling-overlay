# cycling-overlay GUI

Desktop wrapper (Tauri 2 + Svelte + TypeScript) around the `cycling-overlay` CLI.

## Development

Prerequisites:

- Rust toolchain (workspace root has one)
- Node 20+ and `npm`
- `cargo-tauri` CLI: `cargo install tauri-cli --version '^2.0' --locked`
- `ffmpeg` on `PATH` (for actual exports; startup banner warns if missing)
- `ffprobe` (ships with ffmpeg, expected next to it) — needed for the preview's Sync mode

To run the dev server + Tauri window:

```sh
cd gui
npm install              # first time only
cargo tauri dev
```

The backend lives at `gui/src-tauri/`; the frontend at `gui/src/`. Vite serves on port 5173; Tauri opens a native window that loads from that URL. `beforeDevCommand` auto-starts Vite.

## Build

```sh
cd gui
npm run build            # compiles the Svelte bundle to gui/build/
cargo tauri build        # bundles the native app; outputs to target/release/bundle/
```

## Layout

- `src/App.svelte` — window shell
- `src/components/` — PreviewPane, Seekbar, Sidebar, CodecSelect, ExportFooter, StartupBanner, SyncStrip, ClipSeekbar
- `src/lib/types.ts` — TS interfaces mirroring backend serde types
- `src/lib/tauri.ts` — typed wrappers for `invoke` and event listeners
- `src/lib/stores.ts` — Svelte writables (session, preview, export)
- `src/lib/preview-dispatcher.ts` — monotonic-id preview request dispatcher (latest-wins)
- `src/lib/sync.ts` — pure Sync-mode mapping helpers (clip time → activity time, offset formatting)
- `src/lib/sync-stores.ts` — Sync-mode stores (clip info, clip time, display mode, derived activity time)
- `src/lib/sync-actions.ts` — `loadSyncClip` (probe + first still; shared by the picker and session restore)
- `src/lib/latest-wins.ts` — generic latest-wins wrapper (concurrent or serial)
- `src/lib/clip-frame-dispatcher.ts` — serial latest-wins dispatcher for ffmpeg clip stills
- `src/lib/overlay-stream.ts` — pure sync-playback stream logic (frame buffer, live-stream-aware planner, wire-message decode)
- `src/lib/sync-player.ts` — `OverlayPlayer`: requests overlay streams and paints buffered frames onto the playback canvas
- `src-tauri/src/` — backend modules: session, binary, progress, state, preview, watcher, export, clip, stream

## Manual test checklist

Run before releasing:

1. **Cold start, no session file** — app opens with empty input/layout/output fields; no banners unless ffmpeg/CLI are missing.
2. **Load activity** — picking a `.fit` or `.gpx` file renders a preview at t=0 and auto-fills `from=0` / `to=duration`.
3. **Scrub seekbar** — dragging updates the preview smoothly (downscaled during drag). Releasing produces a full-resolution frame identical to a real export frame at that time.
4. **Edit layout in external editor** — save a change to the loaded JSON; preview refreshes within ~200ms. Introduce a parse error (e.g. delete a comma); red banner appears and the previous preview remains.
5. **Export a short clip** — pick a 10-second range, click Export; progress bar reaches 100%; resulting file plays in a video player.
6. **Cancel mid-export** — click Cancel; UI returns to idle within ~1s; partial output file remains on disk.
7. **Kill ffmpeg externally during export** — open Task Manager / `pkill ffmpeg`; error event appears in the log pane with the CLI's non-zero exit.
8. **Missing ffmpeg on launch** — rename `ffmpeg` off `PATH`, launch; red banner visible; Export button disabled.
9. **Session persistence** — set all fields, close the app, reopen; fields repopulate. Session file lives in the OS app-config dir (`%APPDATA%\com.cycling-overlay.app\session.json` on Windows).
10. **Sync mode** — with an activity + layout loaded, tick _Sync_ under the preview, then _Browse clip…_ to a DJI clip. The strip shows the clip's UTC start (e.g. `starts 2026-08-29T21:22:05.000Z`) and a badge reading `stills` (or `video` when WebView2 can decode the codec); the clip frame appears under the overlay. If the badge reads `video`, clicking it switches to `stills` (and back). Drag the clip seekbar — the frame updates (downscaled while dragging, sharp on release) and the overlay follows. Nudge the offset with the ± buttons or type a value — only the overlay re-renders; the code box shows `--clock-offset <n>` and _Copy_ puts it on the clipboard. Type an absurd offset (e.g. `-99999`) → "clip time is outside the activity" hint, overlay hidden; restore it. Untick _Sync_ → normal seekbar and preview return; the seekbar returns to where it was before. Restart the app → Sync is off, but ticking it shows the previous clip and offset.
11. **Sync playback** — in Sync mode with a `video`-badged clip, press _Play_ (or Space). The clip plays with audio (mute toggle persists) and the overlay updates live (~20 fps) on top; the clip seekbar follows the playhead. Set _A_ and _B_ (must be ≥0.05 s apart) and enable _loop_ — playback cycles the segment; marks persist per clip. Nudge the offset while playing — the overlay shifts instantly with no stall. The `buffered Ns` readout stays above ~8 s after the first seconds. Pause → the sharp full-res still returns without a stale flash. Dragging the clip seekbar while playing seeks without fighting the thumb. Restart the app → loop marks and mute state are restored with the clip.

## Architecture

See `docs/plans/2026-04-23-tauri-gui-design.md` for the design doc, and `docs/plans/2026-04-23-tauri-gui-impl.md` for the implementation plan that produced this. Sync mode (clip layer + clock-offset nudger) is designed in `docs/plans/2026-08-31-gui-sync-offset-design.md`; sync playback (live overlay streaming over the playing clip) in `docs/plans/2026-08-31-sync-playback-design.md`.
