use crate::{Activity, Lap, Sample};
use chrono::{DateTime, Utc};
use fitparser::profile::MesgNum;
use fitparser::{FitDataField, Value};
use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::time::Duration;

/// Factor to convert FIT semicircles to degrees.
const SEMICIRCLE_TO_DEG: f64 = 180.0 / 2_147_483_648.0;

#[derive(Debug, thiserror::Error)]
pub enum FitError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("FIT parse error: {0}")]
    Parse(#[from] fitparser::Error),
    #[error("FIT file contains no record messages")]
    Empty,
}

/// Find a field by name and return a reference to its Value.
fn field<'a>(fields: &'a [FitDataField], name: &str) -> Option<&'a Value> {
    fields.iter().find(|f| f.name() == name).map(|f| f.value())
}

/// Extract a float value from a Value, handling the numeric variants we care about.
fn as_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Float64(x) => Some(*x),
        Value::Float32(x) => Some(*x as f64),
        Value::UInt8(x) => Some(*x as f64),
        Value::UInt16(x) => Some(*x as f64),
        Value::UInt32(x) => Some(*x as f64),
        Value::SInt8(x) => Some(*x as f64),
        Value::SInt16(x) => Some(*x as f64),
        Value::SInt32(x) => Some(*x as f64),
        Value::UInt8z(x) => Some(*x as f64),
        Value::UInt16z(x) => Some(*x as f64),
        Value::UInt32z(x) => Some(*x as f64),
        _ => None,
    }
}

fn as_u8(v: &Value) -> Option<u8> {
    match v {
        Value::UInt8(x) | Value::UInt8z(x) | Value::Byte(x) => Some(*x),
        Value::UInt16(x) => Some(*x as u8),
        _ => None,
    }
}

fn as_u16(v: &Value) -> Option<u16> {
    match v {
        Value::UInt16(x) | Value::UInt16z(x) => Some(*x),
        Value::UInt8(x) | Value::UInt8z(x) => Some(*x as u16),
        Value::UInt32(x) | Value::UInt32z(x) => Some(*x as u16),
        _ => None,
    }
}

/// Convert a semicircle `SInt32` position field to degrees. Returns None if the
/// value is not present or not an `SInt32`.
fn semicircle_to_deg(v: &Value) -> Option<f64> {
    match v {
        Value::SInt32(x) => Some(*x as f64 * SEMICIRCLE_TO_DEG),
        // Defensive: if some future fitparser release pre-converts to float degrees,
        // hand back the value unchanged. Guard with a range check so we can tell.
        Value::Float64(x) if x.abs() <= 180.0 => Some(*x),
        Value::Float32(x) if (*x as f64).abs() <= 180.0 => Some(*x as f64),
        _ => None,
    }
}

pub fn load_fit(path: &Path) -> Result<Activity, FitError> {
    let mut reader = BufReader::new(File::open(path)?);
    let records = fitparser::from_reader(&mut reader)?;

    let mut start_time: Option<chrono::DateTime<chrono::Utc>> = None;
    let mut samples: Vec<Sample> = Vec::new();
    // (lap start, total_elapsed_time in seconds). Mapped onto sample time
    // after the loop, once the activity start and duration are known.
    let mut raw_laps: Vec<(DateTime<Utc>, f64)> = Vec::new();

    for rec in records {
        if rec.kind() == MesgNum::Lap {
            let fields = rec.fields();
            let lap_start = match field(fields, "start_time") {
                Some(Value::Timestamp(dt)) => dt.with_timezone(&Utc),
                _ => continue,
            };
            if let Some(elapsed) = field(fields, "total_elapsed_time").and_then(as_f64) {
                raw_laps.push((lap_start, elapsed));
            }
            continue;
        }
        if rec.kind() != MesgNum::Record {
            continue;
        }
        let fields = rec.fields();

        // timestamp is required to anchor the sample on the activity timeline.
        let ts_value = match field(fields, "timestamp") {
            Some(v) => v,
            None => continue,
        };
        let ts_utc = match ts_value {
            Value::Timestamp(dt) => dt.with_timezone(&chrono::Utc),
            _ => continue,
        };

        if start_time.is_none() {
            start_time = Some(ts_utc);
        }
        let start = start_time.expect("start_time set above");
        // Saturate to zero to guard against records arriving out of order.
        let elapsed = ts_utc.signed_duration_since(start);
        let t = elapsed.to_std().unwrap_or(Duration::ZERO);

        let lat = field(fields, "position_lat")
            .and_then(semicircle_to_deg)
            .unwrap_or(0.0);
        let lon = field(fields, "position_long")
            .and_then(semicircle_to_deg)
            .unwrap_or(0.0);

        // Prefer enhanced_* over base fields when both are present.
        let altitude_m = field(fields, "enhanced_altitude")
            .or_else(|| field(fields, "altitude"))
            .and_then(as_f64)
            .map(|v| v as f32);

        let speed_mps = field(fields, "enhanced_speed")
            .or_else(|| field(fields, "speed"))
            .and_then(as_f64)
            .map(|v| v as f32);

        let heart_rate_bpm = field(fields, "heart_rate").and_then(as_u8);
        let cadence_rpm = field(fields, "cadence").and_then(as_u8);
        let power_w = field(fields, "power").and_then(as_u16);
        let distance_m = field(fields, "distance").and_then(as_f64);

        samples.push(Sample {
            t,
            lat,
            lon,
            altitude_m,
            speed_mps,
            heart_rate_bpm,
            cadence_rpm,
            power_w,
            distance_m,
            elev_gain_cum_m: None,
            gradient_pct: None,
        });
    }

    let start_time = start_time.ok_or(FitError::Empty)?;
    let mut activity = Activity::from_samples(start_time, samples);
    let ride = activity.duration();
    activity.laps = raw_laps
        .into_iter()
        .filter_map(|(lap_start, elapsed)| lap_range(start_time, lap_start, elapsed, ride))
        .collect();
    close_lap_gaps(&mut activity.laps, Duration::from_secs(2));
    Ok(activity)
}

/// FIT `total_elapsed_time` is rounded to whole seconds while the next lap's
/// `start_time` is the following whole second, leaving ~1 s holes between
/// consecutive laps. Snap each lap's end to the next lap's start when the
/// hole is at most `max_gap`, so `Activity::lap_at` never falls through
/// mid-ride. Sorts by start; larger gaps and overlaps are left as they are.
fn close_lap_gaps(laps: &mut [Lap], max_gap: Duration) {
    laps.sort_by_key(|l| l.start);
    for i in 1..laps.len() {
        let next_start = laps[i].start;
        let cur = &mut laps[i - 1];
        if next_start > cur.end && next_start - cur.end <= max_gap {
            cur.end = next_start;
        }
    }
}

/// Map a FIT lap (absolute start + wall-clock elapsed seconds) onto sample
/// time, clamped to the ride. `None` when the lap is empty or lies entirely
/// outside the ride.
fn lap_range(
    activity_start: DateTime<Utc>,
    lap_start: DateTime<Utc>,
    elapsed_s: f64,
    ride: Duration,
) -> Option<Lap> {
    if elapsed_s.is_nan() || elapsed_s <= 0.0 {
        return None;
    }
    let rel = lap_start
        .signed_duration_since(activity_start)
        .as_seconds_f64();
    let start = rel.max(0.0);
    let end = (rel + elapsed_s).min(ride.as_secs_f64());
    if end <= start {
        return None;
    }
    Some(Lap {
        start: Duration::from_secs_f64(start),
        end: Duration::from_secs_f64(end),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_fixture_loads() {
        // Relies on a developer-local fixture that isn't in git. Skip
        // silently when absent so CI and fresh clones stay green.
        let path = std::path::Path::new("../../examples/ride.fit");
        if !path.exists() {
            return;
        }
        let a = load_fit(path).unwrap();
        assert!(a.samples.len() >= 2);
        assert!(
            a.samples.iter().any(|s| s.power_w.is_some())
                || a.samples.iter().any(|s| s.heart_rate_bpm.is_some())
        );
    }

    use chrono::{TimeZone, Utc};

    fn t0() -> chrono::DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 4, 24, 14, 35, 32).unwrap()
    }

    fn secs(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    #[test]
    fn lap_range_maps_relative_to_activity_start() {
        let lap = lap_range(
            t0(),
            t0() + chrono::TimeDelta::seconds(763),
            299.0,
            secs(3000),
        );
        assert_eq!(
            lap,
            Some(Lap {
                start: secs(763),
                end: secs(1062)
            })
        );
    }

    #[test]
    fn lap_range_clamps_to_the_ride() {
        // Starts 5 s before the first record: clamp start to 0.
        let early = lap_range(t0(), t0() - chrono::TimeDelta::seconds(5), 20.0, secs(3000));
        assert_eq!(
            early,
            Some(Lap {
                start: secs(0),
                end: secs(15)
            })
        );
        // Runs past the last record: clamp end to the ride duration.
        let late = lap_range(
            t0(),
            t0() + chrono::TimeDelta::seconds(2990),
            60.0,
            secs(3000),
        );
        assert_eq!(
            late,
            Some(Lap {
                start: secs(2990),
                end: secs(3000)
            })
        );
    }

    #[test]
    fn lap_range_drops_laps_outside_the_ride_or_empty() {
        // Entirely before the ride.
        assert_eq!(
            lap_range(
                t0(),
                t0() - chrono::TimeDelta::seconds(100),
                50.0,
                secs(3000)
            ),
            None
        );
        // Starts at/after the ride's end.
        assert_eq!(
            lap_range(
                t0(),
                t0() + chrono::TimeDelta::seconds(3000),
                50.0,
                secs(3000)
            ),
            None
        );
        // Zero or negative elapsed time.
        assert_eq!(lap_range(t0(), t0(), 0.0, secs(3000)), None);
        assert_eq!(lap_range(t0(), t0(), -1.0, secs(3000)), None);
    }

    fn lap(start: f64, end: f64) -> Lap {
        Lap {
            start: Duration::from_secs_f64(start),
            end: Duration::from_secs_f64(end),
        }
    }

    #[test]
    fn close_lap_gaps_snaps_small_gaps_to_the_next_start() {
        let mut laps = vec![lap(0.0, 763.0), lap(764.0, 1063.0), lap(1064.0, 1712.0)];
        close_lap_gaps(&mut laps, Duration::from_secs(2));
        assert_eq!(
            laps,
            vec![lap(0.0, 764.0), lap(764.0, 1064.0), lap(1064.0, 1712.0)]
        );
    }

    #[test]
    fn close_lap_gaps_leaves_large_gaps_and_overlaps_alone() {
        let mut laps = vec![lap(0.0, 100.0), lap(110.0, 200.0), lap(195.0, 300.0)];
        close_lap_gaps(&mut laps, Duration::from_secs(2));
        assert_eq!(
            laps,
            vec![lap(0.0, 100.0), lap(110.0, 200.0), lap(195.0, 300.0)]
        );
    }

    #[test]
    fn close_lap_gaps_sorts_by_start_first() {
        let mut laps = vec![lap(101.0, 200.0), lap(0.0, 100.0)];
        close_lap_gaps(&mut laps, Duration::from_secs(2));
        assert_eq!(laps, vec![lap(0.0, 101.0), lap(101.0, 200.0)]);
    }

    #[test]
    fn zwift_fixture_has_12_contiguous_laps() {
        // Developer-local fixture (example/ is untracked); skip when absent.
        let path = std::path::Path::new("../../example/Zwift_The_Gorby.fit");
        if !path.exists() {
            return;
        }
        let a = load_fit(path).unwrap();
        assert_eq!(a.laps.len(), 12);
        assert_eq!(a.laps[0].start, Duration::ZERO);
        // The file's rounded elapsed times leave 1 s holes between laps;
        // those must be closed so `lap_at` never falls through mid-ride.
        for w in a.laps.windows(2) {
            assert_eq!(
                w[0].end, w[1].start,
                "gap between {:?} and {:?}",
                w[0], w[1]
            );
        }
        assert!(a.laps.last().unwrap().end <= a.duration());
        assert!(a.lap_at(Duration::from_secs(800)).is_some());
    }
}
