use anyhow::{Result, bail};
use chrono::{DateTime, Datelike, Days, Local, NaiveDate, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;

/// Maximum reasonable lookback window in days (~1000 years) to avoid overflow or huge scans.
pub const MAX_LOOKBACK_DAYS: u32 = 365_000;

/// Validate that a calendar date lies within the 4-digit year range `0001..=9998`,
/// ensuring +/-2 day timezone query padding never panics or breaks lexical ISO comparisons.
pub fn validate_supported_date(date: NaiveDate) -> Result<NaiveDate> {
    let y = date.year();
    if !(1..=9998).contains(&y) {
        bail!(
            "date '{}' is out of supported range (years 0001..=9998)",
            date
        );
    }
    Ok(date)
}

/// Checked subtraction of `days` from `date`, rejecting absurdly large lookbacks cleanly.
pub fn checked_sub_days(date: NaiveDate, days: u32, flag_name: &str) -> Result<NaiveDate> {
    validate_supported_date(date)?;
    if days > MAX_LOOKBACK_DAYS {
        bail!(
            "{} value {} is out of range (maximum supported: {} days)",
            flag_name,
            days,
            MAX_LOOKBACK_DAYS
        );
    }
    let result = date
        .checked_sub_days(Days::new(u64::from(days)))
        .ok_or_else(|| {
            anyhow::anyhow!("date arithmetic out of range for {} = {}", flag_name, days)
        })?;
    validate_supported_date(result)
}

/// Checked addition/subtraction of signed days on `date`.
pub fn checked_add_days_i64(date: NaiveDate, delta: i64) -> Result<NaiveDate> {
    validate_supported_date(date)?;
    let result = if delta >= 0 {
        date.checked_add_days(Days::new(delta as u64))
    } else {
        date.checked_sub_days(Days::new(delta.unsigned_abs()))
    }
    .ok_or_else(|| anyhow::anyhow!("date arithmetic out of range for date '{}'", date))?;
    validate_supported_date(result)
}

/// Compute padded `[start, end_excl)` UTC timestamp strings for timezone-safe SQL pre-filtering.
pub fn padded_utc_bounds(
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
) -> Result<(String, String)> {
    let from_str = match from {
        Some(d) => {
            validate_supported_date(d)?;
            let padded = d
                .checked_sub_days(Days::new(1))
                .ok_or_else(|| anyhow::anyhow!("date '{}' is out of supported range", d))?;
            format!("{}T00:00:00", padded)
        }
        None => String::new(),
    };
    let to_str = match to {
        Some(d) => {
            validate_supported_date(d)?;
            let padded = d
                .checked_add_days(Days::new(2))
                .ok_or_else(|| anyhow::anyhow!("date '{}' is out of supported range", d))?;
            format!("{}T00:00:00", padded)
        }
        None => "9999-12-31T23:59:59Z".to_string(),
    };
    Ok((from_str, to_str))
}

/// Resolved application timezone: either an explicit/detected IANA timezone
/// or the host's local system timezone (never defaulting to UTC).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppTz {
    Named(Tz),
    Local,
}

impl AppTz {
    /// Resolve from an optional config timezone string.
    ///
    /// - If `configured` is `Some(s)` with non-empty trimmed text, parses as a valid
    ///   IANA timezone (returning an error if invalid).
    /// - If `configured` is `None` or empty, detects the host's IANA timezone via
    ///   `iana_time_zone::get_timezone()` and falls back to `chrono::Local` if unavailable.
    pub fn resolve(configured: Option<&str>) -> Result<Self> {
        if let Some(raw) = configured {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                let tz: Tz = trimmed.parse().map_err(|_| {
                    anyhow::anyhow!(
                        "invalid timezone '{}': expected a valid IANA timezone (e.g. Asia/Shanghai, America/New_York)",
                        trimmed
                    )
                })?;
                return Ok(Self::Named(tz));
            }
        }
        Ok(Self::system_local())
    }

    /// Resolve the host's local system timezone (never hardcoding UTC).
    pub fn system_local() -> Self {
        if let Ok(name) = iana_time_zone::get_timezone()
            && let Ok(tz) = name.parse::<Tz>()
        {
            return Self::Named(tz);
        }
        Self::Local
    }

    /// Return today's calendar date in this timezone.
    pub fn today(&self) -> NaiveDate {
        self.date_of(Utc::now())
    }

    /// Classify a UTC instant into a calendar date in this timezone.
    pub fn date_of(&self, dt: DateTime<Utc>) -> NaiveDate {
        match self {
            Self::Named(tz) => dt.with_timezone(tz).date_naive(),
            Self::Local => dt.with_timezone(&Local).date_naive(),
        }
    }

    /// Format a UTC instant in this timezone using a chrono format string.
    pub fn format_local(&self, dt: DateTime<Utc>, fmt: &str) -> String {
        match self {
            Self::Named(tz) => dt.with_timezone(tz).format(fmt).to_string(),
            Self::Local => dt.with_timezone(&Local).format(fmt).to_string(),
        }
    }

    /// Convert a local calendar date into a UTC timestamp at local noon (12:00:00),
    /// ensuring the resulting instant always maps back to `date` in this timezone.
    pub fn local_date_to_utc_noon(&self, date: NaiveDate) -> DateTime<Utc> {
        let naive = date.and_time(NaiveTime::from_hms_opt(12, 0, 0).unwrap());
        match self {
            Self::Named(tz) => tz
                .from_local_datetime(&naive)
                .earliest()
                .or_else(|| {
                    tz.from_local_datetime(
                        &date.and_time(NaiveTime::from_hms_opt(13, 0, 0).unwrap()),
                    )
                    .earliest()
                })
                .map(|dt| dt.with_timezone(&Utc))
                .unwrap_or_else(|| Utc.from_utc_datetime(&naive)),
            Self::Local => Local
                .from_local_datetime(&naive)
                .earliest()
                .map(|dt| dt.with_timezone(&Utc))
                .unwrap_or_else(|| Utc.from_utc_datetime(&naive)),
        }
    }

    /// Parse either an RFC3339 timestamp (e.g. `2026-11-29T00:30:00+08:00`) or
    /// a `YYYY-MM-DD` date string (interpreted in this timezone at local noon).
    pub fn parse_date_or_timestamp(&self, input: &str) -> Result<DateTime<Utc>> {
        let trimmed = input.trim();
        if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
            return Ok(dt.with_timezone(&Utc));
        }
        if let Ok(d) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
            return Ok(self.local_date_to_utc_noon(d));
        }
        bail!(
            "invalid date/timestamp '{}': expected YYYY-MM-DD or RFC3339 (e.g. 2026-11-29T08:30:00+08:00)",
            input
        )
    }

    /// Parse a date filter argument (accepts `YYYY-MM-DD`, or RFC3339 converted to local date).
    pub fn parse_date(&self, input: &str) -> Result<NaiveDate> {
        let trimmed = input.trim();
        if let Ok(d) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
            return Ok(d);
        }
        if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
            return Ok(self.date_of(dt.with_timezone(&Utc)));
        }
        bail!("invalid date '{}': expected YYYY-MM-DD", input)
    }

    /// Human/JSON display name of the resolved timezone.
    pub fn name(&self) -> String {
        match self {
            Self::Named(tz) => tz.name().to_string(),
            Self::Local => {
                iana_time_zone::get_timezone().unwrap_or_else(|_| Local::now().offset().to_string())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shanghai_midnight_boundary_classified_as_local_day() {
        let tz = AppTz::resolve(Some("Asia/Shanghai")).unwrap();
        // 2026-11-29T00:30:00+08:00 == 2026-11-28T16:30:00Z
        let dt = DateTime::parse_from_rfc3339("2026-11-28T16:30:00Z")
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(
            tz.date_of(dt),
            NaiveDate::from_ymd_opt(2026, 11, 29).unwrap()
        );
    }

    #[test]
    fn parse_rfc3339_preserves_instant_and_local_date() {
        let tz = AppTz::resolve(Some("Asia/Shanghai")).unwrap();
        let dt = tz
            .parse_date_or_timestamp("2026-11-29T00:30:00+08:00")
            .unwrap();
        assert_eq!(dt.to_rfc3339(), "2026-11-28T16:30:00+00:00");
        assert_eq!(
            tz.date_of(dt),
            NaiveDate::from_ymd_opt(2026, 11, 29).unwrap()
        );
    }

    #[test]
    fn parse_local_date_roundtrips_in_timezone() {
        let tz = AppTz::resolve(Some("Asia/Shanghai")).unwrap();
        let d = NaiveDate::from_ymd_opt(2026, 11, 29).unwrap();
        let dt = tz.local_date_to_utc_noon(d);
        assert_eq!(tz.date_of(dt), d);
    }

    #[test]
    fn invalid_timezone_errors() {
        assert!(AppTz::resolve(Some("Mars/Olympus")).is_err());
    }

    #[test]
    fn empty_or_none_falls_back_to_system_local() {
        let tz_none = AppTz::resolve(None).unwrap();
        let tz_empty = AppTz::resolve(Some("   ")).unwrap();
        assert_eq!(tz_none, tz_empty);
        assert!(!tz_none.name().is_empty());
    }
}
