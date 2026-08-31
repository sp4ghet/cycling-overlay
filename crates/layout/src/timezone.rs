use std::fmt;

/// A fixed offset from UTC, as written in a layout's top-level `timezone`
/// field. Drives the `time_of_day` metric.
///
/// Accepts `Z` / `UTC` or a signed `±HH`, `±HHMM`, `±HH:MM`. Named zones
/// (`Asia/Tokyo`) are deliberately not supported: an overlay is rendered for
/// one ride on one day, so a fixed offset is enough and avoids shipping a tz
/// database.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct UtcOffset {
    seconds_east: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid timezone {0:?}: expected a UTC offset like \"+09:00\", \"-05:30\" or \"Z\"")]
pub struct ParseUtcOffsetError(String);

impl UtcOffset {
    pub const UTC: UtcOffset = UtcOffset { seconds_east: 0 };

    pub fn parse(s: &str) -> Result<UtcOffset, ParseUtcOffsetError> {
        let err = || ParseUtcOffsetError(s.to_string());
        if s.eq_ignore_ascii_case("z") || s.eq_ignore_ascii_case("utc") {
            return Ok(UtcOffset::UTC);
        }
        if !s.is_ascii() {
            return Err(err());
        }
        let (sign, rest) = match s.as_bytes().first() {
            Some(b'+') => (1, &s[1..]),
            Some(b'-') => (-1, &s[1..]),
            _ => return Err(err()),
        };
        let (hh, mm) = match rest.len() {
            2 => (rest, "00"),
            4 => (&rest[..2], &rest[2..]),
            5 if rest.as_bytes()[2] == b':' => (&rest[..2], &rest[3..]),
            _ => return Err(err()),
        };
        let two_digits = |p: &str| -> Result<i32, ParseUtcOffsetError> {
            if p.len() == 2 && p.bytes().all(|b| b.is_ascii_digit()) {
                Ok(p.parse().expect("two ascii digits"))
            } else {
                Err(err())
            }
        };
        let (h, m) = (two_digits(hh)?, two_digits(mm)?);
        if h > 23 || m > 59 {
            return Err(err());
        }
        Ok(UtcOffset {
            seconds_east: sign * (h * 3600 + m * 60),
        })
    }

    /// Signed offset in seconds east of UTC (`+09:00` → `32400`).
    pub fn seconds_east(self) -> i32 {
        self.seconds_east
    }
}

impl fmt::Display for UtcOffset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sign = if self.seconds_east < 0 { '-' } else { '+' };
        let abs = self.seconds_east.unsigned_abs();
        write!(f, "{}{:02}:{:02}", sign, abs / 3600, (abs % 3600) / 60)
    }
}

impl TryFrom<String> for UtcOffset {
    type Error = ParseUtcOffsetError;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        UtcOffset::parse(&s)
    }
}

impl From<UtcOffset> for String {
    fn from(o: UtcOffset) -> String {
        o.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::UtcOffset;
    use crate::Layout;

    #[test]
    fn parses_signed_hh_colon_mm() {
        assert_eq!(UtcOffset::parse("+09:00").unwrap().seconds_east(), 32_400);
        assert_eq!(UtcOffset::parse("-05:30").unwrap().seconds_east(), -19_800);
    }

    #[test]
    fn parses_compact_and_hours_only_forms() {
        assert_eq!(UtcOffset::parse("+0900").unwrap().seconds_east(), 32_400);
        assert_eq!(UtcOffset::parse("-05").unwrap().seconds_east(), -18_000);
    }

    #[test]
    fn parses_z_and_utc_as_zero() {
        assert_eq!(UtcOffset::parse("Z").unwrap().seconds_east(), 0);
        assert_eq!(UtcOffset::parse("UTC").unwrap().seconds_east(), 0);
        assert_eq!(UtcOffset::parse("utc").unwrap().seconds_east(), 0);
    }

    #[test]
    fn rejects_unsigned_short_and_named_zones() {
        for bad in [
            "",
            "9",
            "09:00",
            "+9",
            "+9:00",
            "JST",
            "Asia/Tokyo",
            "+09:0",
        ] {
            assert!(UtcOffset::parse(bad).is_err(), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn rejects_out_of_range() {
        assert!(UtcOffset::parse("+24:00").is_err());
        assert!(UtcOffset::parse("-24:00").is_err());
        assert!(UtcOffset::parse("+09:60").is_err());
        // ±23:59 is the widest chrono will accept.
        assert!(UtcOffset::parse("+23:59").is_ok());
    }

    #[test]
    fn display_is_canonical_hh_colon_mm() {
        assert_eq!(UtcOffset::parse("-05:30").unwrap().to_string(), "-05:30");
        assert_eq!(UtcOffset::parse("+0900").unwrap().to_string(), "+09:00");
        assert_eq!(UtcOffset::parse("Z").unwrap().to_string(), "+00:00");
    }

    const LAYOUT_HEAD: &str = r##"
        "version": 1,
        "canvas": { "width": 100, "height": 100, "fps": 30 },
        "units": { "speed": "kmh", "distance": "km", "elevation": "m", "temp": "c" },
        "theme": { "font": "Inter", "fg": "#ffffff", "accent": "#ffcc00", "shadow": null },
        "widgets": []"##;

    #[test]
    fn layout_timezone_is_optional_and_parsed() {
        let without: Layout = serde_json::from_str(&format!("{{{LAYOUT_HEAD}}}")).unwrap();
        assert_eq!(without.timezone, None);

        let with: Layout =
            serde_json::from_str(&format!("{{{LAYOUT_HEAD}, \"timezone\": \"+09:00\"}}")).unwrap();
        assert_eq!(with.timezone.unwrap().seconds_east(), 32_400);
    }

    #[test]
    fn layout_timezone_serializes_as_string_and_is_omitted_when_none() {
        let mut layout: Layout = serde_json::from_str(&format!("{{{LAYOUT_HEAD}}}")).unwrap();
        assert!(!serde_json::to_string(&layout).unwrap().contains("timezone"));

        layout.timezone = Some(UtcOffset::parse("-05:30").unwrap());
        let json = serde_json::to_string(&layout).unwrap();
        assert!(json.contains(r#""timezone":"-05:30""#), "{json}");
    }

    #[test]
    fn layout_rejects_unparseable_timezone() {
        let err =
            serde_json::from_str::<Layout>(&format!("{{{LAYOUT_HEAD}, \"timezone\": \"JST\"}}"))
                .unwrap_err()
                .to_string();
        assert!(
            err.contains("JST"),
            "error should name the bad value: {err}"
        );
    }
}
