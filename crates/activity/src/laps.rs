use crate::{Activity, Lap};
use std::time::Duration;

/// How a lap was specified on the command line or in the GUI.
///
/// Parsing needs no data; resolving a `SampleRange` needs the activity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LapSpec {
    /// `FROM-TO` in sample time.
    Time(Lap),
    /// Row indices from a Strava analysis URL
    /// (`.../activities/<id>/analysis/<start>/<end>`), inclusive.
    SampleRange { start: usize, end: usize },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LapError {
    #[error("{0}")]
    Spec(String),
    #[error("sample index {index} is past the last sample ({last}); is this the same activity as the Strava URL?")]
    IndexOutOfRange { index: usize, last: usize },
    #[error("lap {start}-{end} extends past the end of the activity ({ride})")]
    PastRideEnd {
        start: String,
        end: String,
        ride: String,
    },
    #[error("laps {a_start}-{a_end} and {b_start}-{b_end} overlap")]
    Overlap {
        a_start: String,
        a_end: String,
        b_start: String,
        b_end: String,
    },
}

impl LapSpec {
    /// Parse `FROM-TO` (each side a time spec) or a Strava analysis URL.
    pub fn parse(s: &str) -> Result<LapSpec, LapError> {
        let s = s.trim();
        if let Some(rest) = s.split_once("/analysis").map(|(_, r)| r) {
            return parse_strava_selection(rest);
        }
        if s.contains("strava.com") || s.contains("/activities/") {
            return Err(LapError::Spec(format!(
                "Strava URL has no selection: expected .../analysis/<start>/<end>, got {s:?}"
            )));
        }
        let (from, to) = s.split_once('-').ok_or_else(|| {
            LapError::Spec(format!(
                "expected FROM-TO (e.g. 0:42:00-1:05:30) or a Strava analysis URL, got {s:?}"
            ))
        })?;
        let start = parse_time_spec(from).map_err(|e| LapError::Spec(format!("lap start: {e}")))?;
        let end = parse_time_spec(to).map_err(|e| LapError::Spec(format!("lap end: {e}")))?;
        if start >= end {
            return Err(LapError::Spec(format!(
                "lap start {from:?} must be before its end {to:?}"
            )));
        }
        Ok(LapSpec::Time(Lap { start, end }))
    }

    /// `strava <start>-<end>` for URL-derived laps; `None` for plain times.
    pub fn source_label(&self) -> Option<String> {
        match self {
            LapSpec::Time(_) => None,
            LapSpec::SampleRange { start, end } => Some(format!("strava {start}-{end}")),
        }
    }

    /// Turn the spec into a lap in sample time. A `SampleRange` spans from
    /// row `start` up to the start of the row after `end` (or the ride's
    /// end for the last row), so the last selected row is inside the lap.
    pub fn resolve(&self, activity: &Activity) -> Result<Lap, LapError> {
        match *self {
            LapSpec::Time(lap) => Ok(lap),
            LapSpec::SampleRange { start, end } => {
                let samples = &activity.samples;
                let last = samples.len().saturating_sub(1);
                for index in [start, end] {
                    if index >= samples.len() {
                        return Err(LapError::IndexOutOfRange { index, last });
                    }
                }
                let lap_end = samples
                    .get(end + 1)
                    .map(|s| s.t)
                    .unwrap_or_else(|| activity.duration());
                Ok(Lap {
                    start: samples[start].t,
                    end: lap_end,
                })
            }
        }
    }
}

/// `<start>/<end>` after `/analysis`, ignoring query, fragment and a
/// trailing slash.
fn parse_strava_selection(rest: &str) -> Result<LapSpec, LapError> {
    let bad = |why: &str| {
        LapError::Spec(format!(
            "Strava URL: expected .../analysis/<start>/<end> ({why}), got \"/analysis{rest}\""
        ))
    };
    let path = rest
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .trim_end_matches('/');
    let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let [a, b] = parts.as_slice() else {
        return Err(bad("two numbers"));
    };
    let (start, end) = match (a.parse::<usize>(), b.parse::<usize>()) {
        (Ok(a), Ok(b)) => (a, b),
        _ => return Err(bad("numbers")),
    };
    if start >= end {
        return Err(bad("start before end"));
    }
    Ok(LapSpec::SampleRange { start, end })
}

/// Install laps from `specs` on `activity`, replacing whatever the input
/// file carried. An empty list leaves the file's laps untouched. Laps must
/// lie within the ride and must not overlap (touching is fine). On error
/// the activity is left unchanged.
pub fn apply_lap_specs(activity: &mut Activity, specs: &[LapSpec]) -> Result<(), LapError> {
    if specs.is_empty() {
        return Ok(());
    }
    let laps = specs
        .iter()
        .map(|s| s.resolve(activity))
        .collect::<Result<Vec<Lap>, LapError>>()?;
    let ride = activity.duration();
    if let Some(l) = laps.iter().find(|l| l.end > ride) {
        return Err(LapError::PastRideEnd {
            start: hms(l.start),
            end: hms(l.end),
            ride: hms(ride),
        });
    }
    let mut sorted = laps.clone();
    sorted.sort_by_key(|l| l.start);
    if let Some(w) = sorted.windows(2).find(|w| w[1].start < w[0].end) {
        return Err(LapError::Overlap {
            a_start: hms(w[0].start),
            a_end: hms(w[0].end),
            b_start: hms(w[1].start),
            b_end: hms(w[1].end),
        });
    }
    activity.laps = laps;
    Ok(())
}

/// `HH:MM:SS`, with `.mmm` appended only when there is a fractional part.
pub fn hms(d: Duration) -> String {
    let total_ms = d.as_millis();
    let ms = total_ms % 1000;
    let s = total_ms / 1000;
    let base = format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60);
    if ms == 0 {
        base
    } else {
        format!("{}.{:03}", base, ms)
    }
}

/// Parse time specs like:
///   - "01:23:45" -> 1h23m45s
///   - "02:30" -> 2m30s
///   - "90" -> 90s
///
/// ISO timestamps are not handled here; they would need the activity's
/// start time to resolve.
pub fn parse_time_spec(s: &str) -> Result<Duration, String> {
    let parts: Vec<&str> = s.split(':').collect();
    match parts.len() {
        1 => {
            let secs: f64 = parts[0]
                .parse()
                .map_err(|e: std::num::ParseFloatError| format!("invalid seconds: {}", e))?;
            if secs < 0.0 || !secs.is_finite() {
                return Err(format!("seconds out of range: {}", secs));
            }
            Ok(Duration::from_secs_f64(secs))
        }
        2 => {
            let m: u64 = parts[0]
                .parse()
                .map_err(|e: std::num::ParseIntError| format!("invalid minutes: {}", e))?;
            let s: f64 = parts[1]
                .parse()
                .map_err(|e: std::num::ParseFloatError| format!("invalid seconds: {}", e))?;
            if s < 0.0 || s >= 60.0 || !s.is_finite() {
                return Err(format!("seconds out of range: {}", s));
            }
            Ok(Duration::from_secs_f64(m as f64 * 60.0 + s))
        }
        3 => {
            let h: u64 = parts[0]
                .parse()
                .map_err(|e: std::num::ParseIntError| format!("invalid hours: {}", e))?;
            let m: u64 = parts[1]
                .parse()
                .map_err(|e: std::num::ParseIntError| format!("invalid minutes: {}", e))?;
            let sec: f64 = parts[2]
                .parse()
                .map_err(|e: std::num::ParseFloatError| format!("invalid seconds: {}", e))?;
            if m >= 60 {
                return Err(format!("minutes out of range: {}", m));
            }
            if sec < 0.0 || sec >= 60.0 || !sec.is_finite() {
                return Err(format!("seconds out of range: {}", sec));
            }
            Ok(Duration::from_secs_f64(
                h as f64 * 3600.0 + m as f64 * 60.0 + sec,
            ))
        }
        _ => Err(format!("expected HH:MM:SS, MM:SS, or seconds; got '{}'", s)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Activity, Lap, Sample};
    use chrono::{TimeZone, Utc};
    use std::time::Duration;

    fn secs(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    fn lap(a: u64, b: u64) -> Lap {
        Lap {
            start: secs(a),
            end: secs(b),
        }
    }

    fn sample(t: u64) -> Sample {
        Sample {
            t: secs(t),
            lat: 0.0,
            lon: 0.0,
            altitude_m: None,
            speed_mps: None,
            heart_rate_bpm: None,
            cadence_rpm: None,
            power_w: None,
            distance_m: None,
            elev_gain_cum_m: None,
            gradient_pct: None,
        }
    }

    /// Ten samples at t = 0..=9 s, with one FIT-style whole-ride lap.
    fn ride() -> Activity {
        let mut a = Activity::from_samples(
            Utc.timestamp_opt(0, 0).unwrap(),
            (0..10).map(sample).collect(),
        );
        a.laps = vec![lap(0, 9)];
        a
    }

    const URL: &str = "https://www.strava.com/activities/19962603684/analysis/11727/17151";

    // --- parsing ---

    #[test]
    fn parses_time_ranges() {
        assert_eq!(
            LapSpec::parse("0:42:00-1:05:30").unwrap(),
            LapSpec::Time(lap(2520, 3930))
        );
        assert_eq!(LapSpec::parse("10-20").unwrap(), LapSpec::Time(lap(10, 20)));
        assert_eq!(
            LapSpec::parse("10-1:00").unwrap(),
            LapSpec::Time(lap(10, 60))
        );
    }

    #[test]
    fn parses_strava_analysis_urls_in_their_variants() {
        let want = LapSpec::SampleRange {
            start: 11727,
            end: 17151,
        };
        for url in [
            URL,
            "http://strava.com/activities/1/analysis/11727/17151/",
            "https://www.strava.com/activities/1/analysis/11727/17151?hl=en#top",
            "www.strava.com/activities/1/analysis/11727/17151",
            "  https://www.strava.com/activities/1/analysis/11727/17151  ",
        ] {
            assert_eq!(LapSpec::parse(url).unwrap(), want, "{url:?}");
        }
    }

    #[test]
    fn rejects_malformed_specs() {
        for bad in [
            "",
            "20-10",
            "10-10",
            "10",
            "-10",
            "a-b",
            "https://www.strava.com/activities/1/analysis",
            "https://www.strava.com/activities/1/analysis/11727",
            "https://www.strava.com/activities/1/analysis/a/b",
            "https://www.strava.com/activities/1/analysis/17151/11727",
            "https://www.strava.com/activities/1/analysis/5/5",
            "https://www.strava.com/activities/1/analysis/1/2/3",
            "https://www.strava.com/activities/1",
        ] {
            assert!(LapSpec::parse(bad).is_err(), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn strava_url_without_selection_says_what_is_missing() {
        let e = LapSpec::parse("https://www.strava.com/activities/1")
            .unwrap_err()
            .to_string();
        assert!(e.contains("analysis/<start>/<end>"), "{e}");
    }

    #[test]
    fn source_label_only_for_strava_ranges() {
        assert_eq!(
            LapSpec::SampleRange {
                start: 11727,
                end: 17151
            }
            .source_label(),
            Some("strava 11727-17151".to_string())
        );
        assert_eq!(LapSpec::Time(lap(1, 2)).source_label(), None);
    }

    // --- resolution ---

    #[test]
    fn sample_range_resolves_to_the_next_rows_start() {
        let spec = LapSpec::SampleRange { start: 2, end: 5 };
        assert_eq!(spec.resolve(&ride()).unwrap(), lap(2, 6));
    }

    #[test]
    fn sample_range_ending_on_the_last_row_resolves_to_ride_end() {
        let spec = LapSpec::SampleRange { start: 2, end: 9 };
        assert_eq!(spec.resolve(&ride()).unwrap(), lap(2, 9));
    }

    #[test]
    fn time_spec_resolves_unchanged() {
        assert_eq!(
            LapSpec::Time(lap(1, 4)).resolve(&ride()).unwrap(),
            lap(1, 4)
        );
    }

    #[test]
    fn out_of_range_index_names_the_index_and_the_last_row() {
        let e = LapSpec::SampleRange { start: 2, end: 10 }
            .resolve(&ride())
            .unwrap_err()
            .to_string();
        assert!(e.contains("10") && e.contains("9"), "{e}");
    }

    // --- apply ---

    #[test]
    fn no_specs_keeps_file_laps() {
        let mut a = ride();
        apply_lap_specs(&mut a, &[]).unwrap();
        assert_eq!(a.laps, vec![lap(0, 9)]);
    }

    #[test]
    fn specs_replace_file_laps_and_mix_forms() {
        let mut a = ride();
        apply_lap_specs(
            &mut a,
            &[
                LapSpec::Time(lap(0, 3)),
                LapSpec::SampleRange { start: 5, end: 7 },
            ],
        )
        .unwrap();
        assert_eq!(a.laps, vec![lap(0, 3), lap(5, 8)]);
    }

    #[test]
    fn touching_laps_are_not_overlapping() {
        let mut a = ride();
        assert!(apply_lap_specs(
            &mut a,
            &[LapSpec::Time(lap(0, 5)), LapSpec::Time(lap(5, 9))]
        )
        .is_ok());
    }

    #[test]
    fn overlapping_laps_are_rejected_and_leave_activity_untouched() {
        let mut a = ride();
        let e = apply_lap_specs(
            &mut a,
            &[LapSpec::Time(lap(3, 6)), LapSpec::Time(lap(1, 4))],
        )
        .unwrap_err()
        .to_string();
        assert!(e.contains("overlap"), "{e}");
        assert_eq!(a.laps, vec![lap(0, 9)]);
    }

    #[test]
    fn lap_past_ride_end_is_rejected_with_hms() {
        let mut a = ride();
        let e = apply_lap_specs(&mut a, &[LapSpec::Time(lap(5, 12))])
            .unwrap_err()
            .to_string();
        assert!(e.contains("00:00:12") && e.contains("00:00:09"), "{e}");
    }

    // --- helpers ---

    #[test]
    fn hms_formats_whole_and_fractional_seconds() {
        assert_eq!(hms(secs(69)), "00:01:09");
        assert_eq!(hms(Duration::from_secs_f64(3723.5)), "01:02:03.500");
    }

    #[test]
    fn time_spec_forms() {
        assert_eq!(parse_time_spec("01:23:45").unwrap(), secs(5025));
        assert_eq!(parse_time_spec("02:30").unwrap(), secs(150));
        assert_eq!(parse_time_spec("90").unwrap(), secs(90));
        assert!(parse_time_spec("1:60").is_err());
        assert!(parse_time_spec("-5").is_err());
    }

    // --- fixture ---

    #[test]
    fn greenline_fixture_resolves_the_strava_selection() {
        // Developer-local fixture (example/ is untracked); skip when absent.
        let path = std::path::Path::new("../../example/Greenline.gpx");
        if !path.exists() {
            return;
        }
        let a = crate::load_gpx(path).unwrap();
        let l = LapSpec::parse(URL).unwrap().resolve(&a).unwrap();
        assert_eq!(l.start, secs(15516)); // 4:18:36, trkpt 11727
        assert_eq!(l.end, a.samples[17152].t);
        assert!(l.end > secs(24681)); // trkpt 17151 is at 6:51:21
    }
}
