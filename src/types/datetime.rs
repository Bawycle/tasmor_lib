// SPDX-License-Identifier: MPL-2.0
// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Datetime types for Tasmota telemetry.
//!
//! Tasmota devices can send timestamps in various formats depending on
//! their configuration. This module provides types and parsing functions
//! to handle all supported formats.
//!
//! # Supported Formats
//!
//! - ISO 8601 without timezone: `"2024-01-15T10:30:00"`
//! - ISO 8601 with timezone: `"2024-01-15T10:30:00+01:00"`
//! - Unix epoch seconds: `"1705318200"`
//! - Unix epoch milliseconds: `"1705318200000"`
//!
//! # Examples
//!
//! ```
//! use tasmor_lib::types::TasmotaDateTime;
//!
//! // Parse ISO 8601 without timezone
//! let dt: TasmotaDateTime = "2024-01-15T10:30:00".parse().unwrap();
//! assert!(dt.timezone_offset().is_none());
//!
//! // Parse ISO 8601 with timezone
//! let dt: TasmotaDateTime = "2024-01-15T10:30:00+01:00".parse().unwrap();
//! assert!(dt.timezone_offset().is_some());
//!
//! // Format using jiff's strftime method
//! println!("Date: {}", dt.naive().strftime("%Y-%m-%d"));
//! println!("French: {}", dt.naive().strftime("%d/%m/%Y"));
//! ```

use std::str::FromStr;

use jiff::civil::DateTime;
use jiff::fmt::strtime::BrokenDownTime;
use jiff::fmt::temporal::Pieces;
use jiff::tz::Offset;
use jiff::{Timestamp, ZonedDateTime};

/// Error returned when parsing a datetime string fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DateTimeParseError {
    input: String,
}

impl DateTimeParseError {
    /// Creates a new parse error for the given input.
    fn new(input: &str) -> Self {
        Self {
            input: input.to_string(),
        }
    }

    /// Returns the input string that failed to parse.
    #[must_use]
    pub fn input(&self) -> &str {
        &self.input
    }
}

impl std::fmt::Display for DateTimeParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "failed to parse datetime: '{}' (expected ISO 8601 or Unix epoch)",
            self.input
        )
    }
}

impl std::error::Error for DateTimeParseError {}

/// A datetime value parsed from Tasmota telemetry.
///
/// This type provides access to both the naive datetime (without timezone)
/// and the timezone-aware datetime when the timezone is known.
///
/// # Timezone Availability
///
/// The timezone is available in these cases:
/// - The timestamp included a timezone offset (e.g., `+01:00`)
/// - The timestamp was in Unix epoch format (interpreted as UTC)
///
/// When the timestamp is a bare ISO 8601 datetime without timezone,
/// only the naive datetime is available.
///
/// # Formatting
///
/// Use jiff's `strftime()` method on `naive()` or `to_datetime()` for
/// custom formatting:
///
/// ```
/// use tasmor_lib::types::TasmotaDateTime;
///
/// let dt: TasmotaDateTime = "2024-01-15T10:30:00".parse().unwrap();
///
/// // ISO date
/// assert_eq!(dt.naive().strftime("%Y-%m-%d").to_string(), "2024-01-15");
///
/// // European format
/// assert_eq!(dt.naive().strftime("%d/%m/%Y").to_string(), "15/01/2024");
///
/// // Full datetime
/// assert_eq!(dt.naive().strftime("%Y-%m-%d %H:%M:%S").to_string(), "2024-01-15 10:30:00");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TasmotaDateTime {
    /// The naive datetime (without timezone).
    naive: DateTime,
    /// The timezone offset, if known.
    offset: Option<Offset>,
}

impl serde::Serialize for TasmotaDateTime {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        // Serialize as ISO 8601 string
        if let Some(offset) = self.offset {
            serializer.collect_str(&Pieces::from(self.naive).with_offset(offset))
        } else {
            serializer.collect_str(&self.naive.strftime("%Y-%m-%dT%H:%M:%S"))
        }
    }
}

impl<'de> serde::Deserialize<'de> for TasmotaDateTime {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let s = <String as serde::Deserialize>::deserialize(deserializer)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

impl TasmotaDateTime {
    /// Parses a Tasmota datetime string.
    ///
    /// This is a convenience method that returns `Option<Self>`.
    /// For error details, use the `FromStr` implementation instead.
    ///
    /// # Supported Formats
    ///
    /// - `"2024-01-15T10:30:00"` - ISO 8601 without timezone
    /// - `"2024-01-15T10:30:00+01:00"` - ISO 8601 with timezone
    /// - `"2024-01-15T10:30:00Z"` - ISO 8601 with UTC timezone
    /// - `"1705318200"` - Unix epoch in seconds (UTC)
    /// - `"1705318200000"` - Unix epoch in milliseconds (UTC)
    ///
    /// # Examples
    ///
    /// ```
    /// use tasmor_lib::types::TasmotaDateTime;
    ///
    /// let dt = TasmotaDateTime::parse("2024-01-15T10:30:00").unwrap();
    /// println!("Naive: {}", dt.naive());
    /// ```
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        s.parse().ok()
    }

    /// Parses a Unix epoch timestamp (seconds or milliseconds).
    fn parse_epoch(s: &str) -> Option<Self> {
        let timestamp: i64 = s.parse().ok()?;

        // Reject negative timestamps (before 1970)
        if timestamp < 0 {
            return None;
        }

        // Distinguish between seconds and milliseconds based on magnitude
        // Seconds: 10 digits (until year 2286)
        // Milliseconds: 13 digits
        let timestamp = if timestamp > 9_999_999_999 {
            Timestamp::from_millisecond(timestamp)
        } else {
            Timestamp::from_second(timestamp)
        }
        .ok()?;

        Some(Self {
            naive: Offset::UTC.to_datetime(timestamp),
            offset: Some(Offset::UTC),
        })
    }

    /// Parses an ISO 8601 datetime with timezone.
    fn parse_iso_with_tz(s: &str) -> Option<Self> {
        // `%:z` does not accept the `Z` designator
        let (s, designator) = match s.strip_suffix(['Z', 'z']) {
            Some(rest) => (rest, Some(Offset::UTC)),
            None => (s, None),
        };
        let formats: &[&str] = if designator.is_some() {
            &["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M:%S%.f"]
        } else {
            &["%Y-%m-%dT%H:%M:%S%.f%:z", "%Y-%m-%d %H:%M:%S%.f%:z"]
        };

        formats.iter().find_map(|format| {
            let parsed = BrokenDownTime::parse(format, s).ok()?;
            Some(Self {
                naive: parsed.to_datetime().ok()?,
                offset: Some(designator.or_else(|| parsed.offset())?),
            })
        })
    }

    /// Parses an ISO 8601 datetime without timezone.
    fn parse_iso_naive(s: &str) -> Option<Self> {
        ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M:%S%.f"]
            .iter()
            .find_map(|format| DateTime::strptime(format, s).ok())
            .map(Self::from)
    }

    /// Returns the naive datetime (without timezone information).
    ///
    /// This is always available regardless of whether the original
    /// timestamp included timezone information. Use jiff's `strftime()`
    /// method for custom formatting.
    ///
    /// # Examples
    ///
    /// ```
    /// use tasmor_lib::types::TasmotaDateTime;
    ///
    /// let dt: TasmotaDateTime = "2024-01-15T10:30:00".parse().unwrap();
    ///
    /// // Access jiff's civil::DateTime methods
    /// assert_eq!(dt.naive().year(), 2024);
    ///
    /// // Format as needed
    /// let date_str = dt.naive().strftime("%Y-%m-%d").to_string();
    /// ```
    #[must_use]
    pub const fn naive(&self) -> DateTime {
        self.naive
    }

    /// Returns the timezone offset, if known.
    ///
    /// The offset is available when:
    /// - The original timestamp included a timezone offset
    /// - The timestamp was in Unix epoch format (UTC)
    #[must_use]
    pub const fn timezone_offset(&self) -> Option<Offset> {
        self.offset
    }

    /// Returns the timezone-aware datetime, if the timezone is known.
    ///
    /// # Returns
    ///
    /// Returns `Some(ZonedDateTime)` with a fixed-offset time zone if the
    /// timezone was known, `None` if only the naive datetime is available or if
    /// the instant is outside the range supported by [`jiff::Timestamp`].
    ///
    /// # Examples
    ///
    /// ```
    /// use tasmor_lib::types::TasmotaDateTime;
    ///
    /// let dt: TasmotaDateTime = "2024-01-15T10:30:00+01:00".parse().unwrap();
    /// let datetime = dt.to_datetime().unwrap();
    ///
    /// // Format with timezone
    /// println!("{}", datetime.strftime("%Y-%m-%d %H:%M:%S %z"));
    /// ```
    #[must_use]
    pub fn to_datetime(&self) -> Option<ZonedDateTime> {
        self.offset
            .and_then(|offset| self.naive.to_zoned_datetime(offset.to_time_zone()).ok())
    }

    /// Returns true if the timezone is known.
    #[must_use]
    pub const fn has_timezone(&self) -> bool {
        self.offset.is_some()
    }
}

impl FromStr for TasmotaDateTime {
    type Err = DateTimeParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();

        // Try epoch formats first (all digits)
        if s.chars().all(|c| c.is_ascii_digit())
            && let Some(dt) = Self::parse_epoch(s)
        {
            return Ok(dt);
        }

        // Try ISO 8601 with timezone
        if let Some(dt) = Self::parse_iso_with_tz(s) {
            return Ok(dt);
        }

        // Try ISO 8601 without timezone
        Self::parse_iso_naive(s).ok_or_else(|| DateTimeParseError::new(s))
    }
}

impl From<DateTime> for TasmotaDateTime {
    fn from(naive: DateTime) -> Self {
        Self {
            naive,
            offset: None,
        }
    }
}

/// Keeps the UTC offset in effect at that instant. The IANA time zone name,
/// if any, is not preserved.
impl From<ZonedDateTime> for TasmotaDateTime {
    fn from(datetime: ZonedDateTime) -> Self {
        Self {
            naive: datetime.datetime(),
            offset: Some(datetime.offset()),
        }
    }
}

impl std::fmt::Display for TasmotaDateTime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(offset) = self.offset {
            // Format without converting to an instant, which fails near the
            // limits of the supported range
            let mut time = BrokenDownTime::from(self.naive);
            time.set_offset(Some(offset));
            let formatted = time
                .to_string("%Y-%m-%d %H:%M:%S %:z")
                .map_err(|_| std::fmt::Error)?;
            f.write_str(&formatted)
        } else {
            // Use standard format for naive datetimes
            write!(f, "{}", self.naive.strftime("%Y-%m-%d %H:%M:%S"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::{civil, tz};

    #[test]
    fn parse_iso_without_timezone() {
        let dt: TasmotaDateTime = "2024-01-15T10:30:00".parse().unwrap();
        assert_eq!(dt.naive().year(), 2024);
        assert_eq!(dt.naive().month(), 1);
        assert_eq!(dt.naive().day(), 15);
        assert_eq!(dt.naive().hour(), 10);
        assert_eq!(dt.naive().minute(), 30);
        assert!(dt.timezone_offset().is_none());
        assert!(dt.to_datetime().is_none());
    }

    #[test]
    fn parse_iso_with_positive_offset() {
        let dt: TasmotaDateTime = "2024-01-15T10:30:00+01:00".parse().unwrap();
        assert_eq!(dt.naive().hour(), 10);
        assert!(dt.has_timezone());
        let offset = dt.timezone_offset().unwrap();
        assert_eq!(offset.seconds(), 3600); // +1 hour
    }

    #[test]
    fn parse_iso_with_negative_offset() {
        let dt: TasmotaDateTime = "2024-01-15T10:30:00-05:00".parse().unwrap();
        assert!(dt.has_timezone());
        let offset = dt.timezone_offset().unwrap();
        assert_eq!(offset.seconds(), -5 * 3600); // -5 hours
    }

    #[test]
    fn parse_iso_with_utc() {
        let dt: TasmotaDateTime = "2024-01-15T10:30:00Z".parse().unwrap();
        assert!(dt.has_timezone());
        let offset = dt.timezone_offset().unwrap();
        assert_eq!(offset.seconds(), 0);
    }

    #[test]
    fn parse_epoch_seconds() {
        // 2024-01-15 10:30:00 UTC
        let dt: TasmotaDateTime = "1705314600".parse().unwrap();
        assert!(dt.has_timezone());
        assert_eq!(dt.naive().year(), 2024);
        assert_eq!(dt.naive().month(), 1);
        assert_eq!(dt.naive().day(), 15);
    }

    #[test]
    fn parse_epoch_milliseconds() {
        // 2024-01-15 10:30:00.123 UTC
        let dt: TasmotaDateTime = "1705314600123".parse().unwrap();
        assert!(dt.has_timezone());
        assert_eq!(dt.naive().year(), 2024);
    }

    #[test]
    fn parse_invalid_returns_error() {
        let err = "not a date".parse::<TasmotaDateTime>().unwrap_err();
        assert_eq!(err.input(), "not a date");
        assert!(err.to_string().contains("failed to parse datetime"));

        assert!("".parse::<TasmotaDateTime>().is_err());
        assert!("2024-13-45".parse::<TasmotaDateTime>().is_err());
    }

    #[test]
    fn parse_with_fractional_seconds() {
        let dt: TasmotaDateTime = "2024-01-15T10:30:00.123".parse().unwrap();
        assert_eq!(dt.naive().hour(), 10);
    }

    #[test]
    fn display_without_timezone() {
        let dt: TasmotaDateTime = "2024-01-15T10:30:00".parse().unwrap();
        assert_eq!(format!("{dt}"), "2024-01-15 10:30:00");
    }

    #[test]
    fn display_with_timezone() {
        let dt: TasmotaDateTime = "2024-01-15T10:30:00+01:00".parse().unwrap();
        assert_eq!(format!("{dt}"), "2024-01-15 10:30:00 +01:00");
    }

    #[test]
    fn display_keeps_offset_outside_timestamp_range() {
        let dt: TasmotaDateTime = "9999-12-31T10:30:00+01:00".parse().unwrap();
        assert!(dt.to_datetime().is_none());
        assert_eq!(format!("{dt}"), "9999-12-31 10:30:00 +01:00");
    }

    #[test]
    fn custom_formatting_with_jiff() {
        let dt: TasmotaDateTime = "2024-01-15T10:30:00".parse().unwrap();

        // Users can format however they want using jiff
        assert_eq!(dt.naive().strftime("%Y-%m-%d").to_string(), "2024-01-15");
        assert_eq!(dt.naive().strftime("%d/%m/%Y").to_string(), "15/01/2024");
        assert_eq!(
            dt.naive().strftime("%B %d, %Y").to_string(),
            "January 15, 2024"
        );
    }

    #[test]
    fn from_civil_datetime() {
        let naive = civil::date(2024, 1, 15).at(10, 30, 0, 0);
        let dt = TasmotaDateTime::from(naive);
        assert!(!dt.has_timezone());
        assert_eq!(dt.naive(), naive);
    }

    #[test]
    fn from_zoned_datetime_keeps_offset() {
        let datetime = civil::date(2024, 1, 15)
            .at(10, 30, 0, 0)
            .to_zoned_datetime(tz::offset(1).to_time_zone())
            .unwrap();
        let dt = TasmotaDateTime::from(datetime.clone());
        assert!(dt.has_timezone());
        assert_eq!(dt.to_datetime(), Some(datetime));
    }

    #[test]
    fn into_conversion() {
        let naive = civil::date(2024, 1, 15).at(10, 30, 0, 0);

        // Test Into trait (automatically derived from From)
        let dt: TasmotaDateTime = naive.into();
        assert_eq!(dt.naive(), naive);
    }

    #[test]
    fn parse_convenience_method() {
        // parse() returns Option for convenience
        assert!(TasmotaDateTime::parse("2024-01-15T10:30:00").is_some());
        assert!(TasmotaDateTime::parse("invalid").is_none());
    }

    #[test]
    fn error_display() {
        let err = DateTimeParseError::new("bad input");
        assert!(err.to_string().contains("bad input"));
        assert!(err.to_string().contains("ISO 8601"));
    }

    #[test]
    fn serializes_without_timezone() {
        let dt: TasmotaDateTime = "2024-01-15T10:30:00".parse().unwrap();
        assert_eq!(
            serde_json::to_string(&dt).unwrap(),
            r#""2024-01-15T10:30:00""#
        );
    }

    #[test]
    fn serializes_with_timezone_offset() {
        let dt: TasmotaDateTime = "2024-01-15T10:30:00-05:30".parse().unwrap();
        assert_eq!(
            serde_json::to_string(&dt).unwrap(),
            r#""2024-01-15T10:30:00-05:30""#
        );
    }

    #[test]
    fn serializes_epoch_as_utc() {
        let dt: TasmotaDateTime = "1705314600".parse().unwrap();
        assert_eq!(
            serde_json::to_string(&dt).unwrap(),
            r#""2024-01-15T10:30:00+00:00""#
        );
    }

    #[test]
    fn deserializes_what_it_serialized() {
        for input in [
            "2024-01-15T10:30:00",
            "2024-01-15T10:30:00+01:00",
            "1705314600123",
        ] {
            let dt: TasmotaDateTime = input.parse().unwrap();
            let json = serde_json::to_string(&dt).unwrap();
            assert_eq!(serde_json::from_str::<TasmotaDateTime>(&json).unwrap(), dt);
        }
    }

    #[test]
    fn rejects_incomplete_or_annotated_timestamps() {
        for input in [
            "2024-01-15",
            "2024-01-15T10:30",
            "20240115T103000",
            "2024-01-15T10:30:00[Europe/Paris]",
            "2024-01-15T10:30:00+01:00[Europe/Paris]",
            "2024-01-15T10:30:00 trailing",
        ] {
            assert!(
                input.parse::<TasmotaDateTime>().is_err(),
                "{input} should be rejected"
            );
        }
    }
}
