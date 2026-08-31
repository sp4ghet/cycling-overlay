#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod binary;
mod clip;
mod export;
mod preview;
mod progress;
mod session;
mod state;
mod stream;
mod watcher;

#[tauri::command]
fn hello_from_rust() -> String {
    "Hello from Rust".into()
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(state::AppState::default())
        .manage(preview::TextState::default())
        .manage(watcher::WatcherHandle::default())
        .manage(export::ExportHandle::default())
        .manage(stream::StreamState::default())
        .invoke_handler(tauri::generate_handler![
            hello_from_rust,
            session::session_load,
            session::session_save,
            binary::probe_ffmpeg,
            binary::probe_cli,
            clip::probe_clip,
            clip::clip_frame,
            state::load_activity,
            state::load_layout,
            stream::start_overlay_stream,
            stream::stop_overlay_stream,
            preview::preview_frame,
            watcher::watch_layout,
            watcher::unwatch_layout,
            export::start_export,
            export::cancel_export,
        ])
        .setup(|_app| Ok(()))
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
