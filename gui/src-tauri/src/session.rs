use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use tauri::Manager;

/// A–B loop marks on the sync clip, in clip seconds.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct LoopMarks {
    pub a: f64,
    pub b: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SessionState {
    pub input_path: Option<PathBuf>,
    pub layout_path: Option<PathBuf>,
    pub output_path: Option<PathBuf>,
    pub codec: String,
    pub quality: u32,
    pub chromakey: String,
    pub from_seconds: f64,
    pub to_seconds: Option<f64>,
    pub cli_path_override: Option<PathBuf>,
    pub ffmpeg_path_override: Option<PathBuf>,
    /// Clip loaded in the preview's Sync mode (persisted so the comparison
    /// survives restarts).
    pub sync_clip_path: Option<PathBuf>,
    /// Camera clock offset in seconds, i.e. the value for `batch --clock-offset`.
    pub clock_offset_seconds: f64,
    /// A–B loop marks for sync playback (clip-relative seconds).
    pub sync_loop: Option<LoopMarks>,
    /// Whether sync playback audio is muted.
    pub sync_muted: bool,
}

impl Default for SessionState {
    fn default() -> Self {
        Self {
            input_path: None,
            layout_path: None,
            output_path: None,
            codec: "prores4444".into(),
            quality: 20,
            chromakey: "#00ff00".into(),
            from_seconds: 0.0,
            to_seconds: None,
            cli_path_override: None,
            ffmpeg_path_override: None,
            sync_clip_path: None,
            clock_offset_seconds: 0.0,
            sync_loop: None,
            sync_muted: false,
        }
    }
}

pub fn load_from_str(s: &str) -> anyhow::Result<SessionState> {
    Ok(serde_json::from_str(s)?)
}

pub fn to_string(s: &SessionState) -> anyhow::Result<String> {
    Ok(serde_json::to_string_pretty(s)?)
}

pub fn session_path(app: &tauri::AppHandle) -> anyhow::Result<PathBuf> {
    let dir = app
        .path()
        .app_config_dir()
        .map_err(|e| anyhow::anyhow!("no app_config_dir: {}", e))?;
    fs::create_dir_all(&dir)?;
    Ok(dir.join("session.json"))
}

#[tauri::command]
pub fn session_load(app: tauri::AppHandle) -> Result<SessionState, String> {
    let path = session_path(&app).map_err(|e| e.to_string())?;
    if !path.exists() {
        return Ok(SessionState::default());
    }
    let s = fs::read_to_string(&path).map_err(|e| e.to_string())?;
    load_from_str(&s).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn session_save(app: tauri::AppHandle, state: SessionState) -> Result<(), String> {
    let path = session_path(&app).map_err(|e| e.to_string())?;
    let s = to_string(&state).map_err(|e| e.to_string())?;
    fs::write(&path, s).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_serializes_and_parses() {
        let s = SessionState::default();
        let json = to_string(&s).unwrap();
        let back: SessionState = load_from_str(&json).unwrap();
        assert_eq!(s, back);
    }

    #[test]
    fn parses_partial_json_fills_defaults() {
        let s = load_from_str(r#"{"codec":"h264_nvenc"}"#).unwrap();
        assert_eq!(s.codec, "h264_nvenc");
        assert_eq!(s.quality, 20);
    }

    #[test]
    fn unknown_fields_ignored() {
        let s = load_from_str(r#"{"codec":"prores4444","future_field":42}"#);
        assert!(s.is_ok());
    }

    #[test]
    fn sync_fields_default_and_round_trip() {
        let d = SessionState::default();
        assert_eq!(d.sync_clip_path, None);
        assert_eq!(d.clock_offset_seconds, 0.0);
        let s =
            load_from_str(r#"{"sync_clip_path":"C:/x.mp4","clock_offset_seconds":-1.5}"#).unwrap();
        assert_eq!(s.sync_clip_path, Some(PathBuf::from("C:/x.mp4")));
        assert_eq!(s.clock_offset_seconds, -1.5);
        let back = load_from_str(&to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn playback_fields_default_and_round_trip() {
        let d = SessionState::default();
        assert_eq!(d.sync_loop, None);
        assert!(!d.sync_muted);
        let s = load_from_str(r#"{"sync_loop":{"a":12.5,"b":25.0},"sync_muted":true}"#).unwrap();
        assert_eq!(s.sync_loop, Some(LoopMarks { a: 12.5, b: 25.0 }));
        assert!(s.sync_muted);
        let back = load_from_str(&to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
    }
}
