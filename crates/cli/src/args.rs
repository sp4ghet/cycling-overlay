use clap::{Parser, Subcommand, ValueEnum};
use std::path::PathBuf;
use std::time::Duration;

/// Output codec.
///
/// `Prores4444` preserves the alpha channel (drop onto NLE timeline directly).
/// The other variants drop alpha and expect the user to chromakey the fill
/// color out of the overlay in their editor — much smaller files, much faster
/// encoding, especially with NVENC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
#[clap(rename_all = "snake_case")]
pub enum Codec {
    /// ProRes 4444 with alpha, .mov. Largest files, moderate encode speed.
    Prores4444,
    /// H.264 + chromakey, CPU-encoded via libx264. Small files, fast.
    H264,
    /// H.264 + chromakey, NVENC. Small files, very fast if you have an
    /// NVIDIA GPU.
    H264Nvenc,
    /// HEVC + chromakey, NVENC. Smallest files, very fast.
    HevcNvenc,
}

impl Codec {
    /// True for codecs that carry no alpha; render needs a solid fill.
    pub fn needs_chromakey(self) -> bool {
        !matches!(self, Codec::Prores4444)
    }
}

#[derive(Parser, Debug)]
#[command(
    name = "cycling-overlay",
    version,
    about = "Render a transparent video overlay from GPX or FIT data"
)]
pub struct Args {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Render an overlay video for the given time range.
    Render(RenderArgs),
    /// Render one overlay per video clip, aligned by each clip's UTC
    /// creation_time (read with ffprobe).
    Batch(BatchArgs),
}

/// Flags shared by `render` and `batch`: everything about *how* to render,
/// as opposed to *what time range* / *where to write*.
#[derive(clap::Args, Debug, Clone)]
pub struct CommonRenderOpts {
    /// Input activity file (GPX or FIT).
    #[arg(short, long)]
    pub input: PathBuf,

    /// Layout JSON file.
    #[arg(short, long)]
    pub layout: PathBuf,

    /// Frames per second. Overrides the layout's canvas.fps.
    #[arg(long)]
    pub fps: Option<u32>,

    /// Canvas size, e.g. 1920x1080. Overrides the layout's canvas.width/height.
    #[arg(long, value_parser = parse_size)]
    pub size: Option<(u32, u32)>,

    /// Number of render threads. Defaults to num_cpus::get().
    #[arg(long)]
    pub threads: Option<usize>,

    /// ProRes qscale (0 = lossless, 13 = aggressive). Default 11. Only
    /// applies to --codec prores4444.
    #[arg(long, default_value_t = 11)]
    pub qscale: u32,

    /// H.264/HEVC quality — CRF for libx264, CQ for NVENC. Lower = higher
    /// quality. Default 20. Only applies when codec is not prores4444.
    #[arg(long, default_value_t = 20)]
    pub crf: u32,

    /// Output codec. Non-ProRes codecs drop alpha and use a chromakey fill.
    #[arg(long, value_enum, default_value_t = Codec::Prores4444)]
    pub codec: Codec,

    /// Chromakey fill color (hex #rrggbb) used for non-alpha codecs.
    /// Defaults to magenta (#ff00ff), which almost never appears in real UI.
    #[arg(long, default_value = "#ff00ff")]
    pub chromakey: String,

    /// Parse + validate only; don't render.
    #[arg(long)]
    pub dry_run: bool,

    /// Emit one JSON line per progress event to stderr instead of a
    /// drawn progress bar. Used by the GUI to stream progress.
    #[arg(long, default_value_t = false)]
    pub progress_json: bool,

    /// Define a lap: FROM-TO as offsets from activity start (HH:MM:SS,
    /// MM:SS, or seconds), e.g. `--lap 0:42:00-1:05:30`, or a Strava
    /// analysis URL (`.../activities/<id>/analysis/<start>/<end>`, as shown
    /// after selecting a range on Strava). Repeatable. Used by widgets with
    /// `"range": "lap"`. Any --lap replaces the laps recorded in the file.
    #[arg(long = "lap", value_name = "FROM-TO", value_parser = parse_lap_spec)]
    pub laps: Vec<activity::LapSpec>,
}

#[derive(clap::Args, Debug, Clone)]
pub struct RenderArgs {
    #[command(flatten)]
    pub common: CommonRenderOpts,

    /// Output video path (should end in .mov for ProRes 4444).
    #[arg(short, long)]
    pub output: PathBuf,

    /// Start time offset from activity start: HH:MM:SS, MM:SS, or seconds.
    #[arg(long, value_parser = parse_time_spec_cli)]
    pub from: Option<Duration>,

    /// End time offset from activity start. Defaults to activity end.
    #[arg(long, value_parser = parse_time_spec_cli)]
    pub to: Option<Duration>,
}

#[derive(clap::Args, Debug, Clone)]
pub struct BatchArgs {
    #[command(flatten)]
    pub common: CommonRenderOpts,

    /// Clip directory (scanned non-recursively for .mp4/.mov) and/or
    /// explicit clip files. Repeatable.
    #[arg(long, required = true, num_args = 1..)]
    pub clips: Vec<PathBuf>,

    /// Where to write overlays. Defaults to the directory of each clip.
    #[arg(long)]
    pub output_dir: Option<PathBuf>,

    /// Seconds added to every clip's creation_time to correct camera clock
    /// drift. Negative if the camera runs fast. Default 0.
    #[arg(long, default_value_t = 0.0, allow_hyphen_values = true, value_parser = parse_clock_offset)]
    pub clock_offset: f64,

    /// Appended to the clip's file stem to form the overlay name.
    #[arg(long, default_value = "_overlay")]
    pub suffix: String,
}

/// Clock offsets beyond ±1 year are certainly a typo; also keeps the later
/// chrono arithmetic far from overflow.
pub fn parse_clock_offset(s: &str) -> Result<f64, String> {
    const MAX: f64 = 366.0 * 86_400.0;
    let v: f64 = s.parse().map_err(|e| format!("invalid seconds: {}", e))?;
    if !v.is_finite() || v.abs() > MAX {
        return Err(format!("clock offset out of range (±{} s): {}", MAX, s));
    }
    Ok(v)
}

/// Parse `--lap`: `FROM-TO` or a Strava analysis URL (see `activity::LapSpec`).
pub fn parse_lap_spec(s: &str) -> Result<activity::LapSpec, String> {
    activity::LapSpec::parse(s).map_err(|e| e.to_string())
}

pub use activity::parse_time_spec;

fn parse_time_spec_cli(s: &str) -> Result<Duration, String> {
    parse_time_spec(s)
}

pub fn parse_size(s: &str) -> Result<(u32, u32), String> {
    let parts: Vec<&str> = s.split('x').collect();
    if parts.len() != 2 {
        return Err(format!("expected WxH, got '{}'", s));
    }
    let w: u32 = parts[0]
        .parse()
        .map_err(|e: std::num::ParseIntError| e.to_string())?;
    let h: u32 = parts[1]
        .parse()
        .map_err(|e: std::num::ParseIntError| e.to_string())?;
    if w == 0 || h == 0 {
        return Err("width and height must be positive".into());
    }
    Ok((w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_spec_hms() {
        assert_eq!(
            parse_time_spec("01:23:45").unwrap(),
            Duration::from_secs(5025)
        );
    }

    #[test]
    fn time_spec_ms() {
        assert_eq!(parse_time_spec("02:30").unwrap(), Duration::from_secs(150));
    }

    #[test]
    fn time_spec_secs() {
        assert_eq!(parse_time_spec("90").unwrap(), Duration::from_secs(90));
    }

    #[test]
    fn time_spec_invalid_format() {
        assert!(parse_time_spec("abc").is_err());
        assert!(parse_time_spec("1:2:3:4").is_err());
        assert!(parse_time_spec("1:90").is_err()); // seconds out of range
    }

    #[test]
    fn time_spec_fractional_seconds() {
        assert_eq!(
            parse_time_spec("90.5").unwrap(),
            Duration::from_secs_f64(90.5)
        );
        assert_eq!(
            parse_time_spec("1:30.250").unwrap(),
            Duration::from_secs_f64(90.25)
        );
        assert_eq!(
            parse_time_spec("1:02:03.5").unwrap(),
            Duration::from_secs_f64(3723.5)
        );
    }

    #[test]
    fn size_parses_1920x1080() {
        assert_eq!(parse_size("1920x1080").unwrap(), (1920, 1080));
    }

    #[test]
    fn size_rejects_bad_input() {
        assert!(parse_size("1920").is_err());
        assert!(parse_size("1920x0").is_err());
        assert!(parse_size("x1080").is_err());
    }

    #[test]
    fn clock_offset_accepts_negative_fraction() {
        assert_eq!(parse_clock_offset("-2.5").unwrap(), -2.5);
    }

    #[test]
    fn clock_offset_rejects_nan_and_huge() {
        assert!(parse_clock_offset("nan").is_err());
        assert!(parse_clock_offset("1e300").is_err());
    }

    fn lap(start: u64, end: u64) -> activity::Lap {
        activity::Lap {
            start: Duration::from_secs(start),
            end: Duration::from_secs(end),
        }
    }

    #[test]
    fn lap_spec_accepts_every_time_spec_form() {
        assert_eq!(
            parse_lap_spec("0:42:00-1:05:30").unwrap(),
            activity::LapSpec::Time(lap(2520, 3930))
        );
        assert_eq!(
            parse_lap_spec("42:00-65:30").unwrap(),
            activity::LapSpec::Time(lap(2520, 3930))
        );
        assert_eq!(
            parse_lap_spec("10-20").unwrap(),
            activity::LapSpec::Time(lap(10, 20))
        );
        assert_eq!(
            parse_lap_spec("10-1:00").unwrap(),
            activity::LapSpec::Time(lap(10, 60))
        );
    }

    #[test]
    fn lap_spec_rejects_empty_reversed_and_malformed() {
        assert!(parse_lap_spec("20-10").is_err());
        assert!(parse_lap_spec("10-10").is_err());
        assert!(parse_lap_spec("10").is_err());
        assert!(parse_lap_spec("-10").is_err());
        assert!(parse_lap_spec("10-").is_err());
        assert!(parse_lap_spec("a-b").is_err());
        assert!(parse_lap_spec("").is_err());
    }
}
