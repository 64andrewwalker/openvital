use anyhow::Result;
use chrono::NaiveDate;

use crate::core::tz::validate_supported_date;
use crate::db::Database;
use crate::models::config::Config;
use crate::models::metric::{Category, Metric};

pub enum ShowResult {
    ByType {
        metric_type: String,
        entries: Vec<Metric>,
    },
    ByDate {
        date: NaiveDate,
        entries: Vec<Metric>,
    },
}

/// Query metrics by type or date, respecting configured timezone.
pub fn show(
    db: &Database,
    config: &Config,
    metric_type: Option<&str>,
    last: Option<u32>,
    date: Option<NaiveDate>,
) -> Result<ShowResult> {
    show_with_range(db, config, metric_type, last, date, None, None)
}

/// Query metrics by type, date, or date range (`from`/`to`), respecting configured timezone.
///
/// When querying a specific non-medication metric type, excludes colliding `Category::Medication`
/// rows whenever non-medication entries exist for that type.
pub fn show_with_range(
    db: &Database,
    config: &Config,
    metric_type: Option<&str>,
    last: Option<u32>,
    date: Option<NaiveDate>,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
) -> Result<ShowResult> {
    let tz = config.resolve_tz()?;

    if let Some(d) = date {
        validate_supported_date(d)?;
    }
    if let Some(f) = from {
        validate_supported_date(f)?;
    }
    if let Some(t) = to {
        validate_supported_date(t)?;
    }

    // `show today` or `show` with no metric type → date-scoped entries in configured timezone
    if metric_type == Some("today") || metric_type.is_none() {
        if date.is_none() && (from.is_some() || to.is_some()) {
            let entries = db.query_all_in_tz(None, from, to, &tz)?;
            let anchor = from.or(to).unwrap_or_else(|| tz.today());
            return Ok(ShowResult::ByDate {
                date: anchor,
                entries,
            });
        }
        let d = date.unwrap_or_else(|| tz.today());
        let entries = db.query_by_date_in_tz(d, &tz)?;
        return Ok(ShowResult::ByDate { date: d, entries });
    }

    let metric_type = metric_type.unwrap();
    let resolved = config.resolve_alias(metric_type);

    // Determine whether this type is a non-medication metric (avoid mixing colliding medication rows).
    let sample = db.query_by_type(&resolved, Some(100))?;
    let has_non_med = sample.iter().any(|e| e.category != Category::Medication);

    let (eff_from, eff_to) = if let Some(d) = date {
        (Some(d), Some(d))
    } else {
        (from, to)
    };

    let mut entries = if eff_from.is_some() || eff_to.is_some() {
        let mut all = db.query_all_in_tz(Some(&resolved), eff_from, eff_to, &tz)?;
        if has_non_med {
            all.retain(|e| e.category != Category::Medication);
        }
        if let Some(n) = last {
            let n = n as usize;
            if all.len() > n {
                all = all[all.len() - n..].to_vec();
            }
        }
        all
    } else {
        let limit = last.unwrap_or(10);
        if has_non_med {
            // Query extra to ensure filtering out medication collisions still yields up to `limit`.
            let all = db.query_by_type(&resolved, Some(limit.saturating_mul(4).max(100)))?;
            all.into_iter()
                .filter(|e| e.category != Category::Medication)
                .take(limit as usize)
                .collect()
        } else {
            db.query_by_type(&resolved, Some(limit))?
        }
    };

    // Preserve descending order for pure `show <type>` (without date/range), ascending for date/range.
    if eff_from.is_none() && eff_to.is_none() {
        entries.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
    }

    Ok(ShowResult::ByType {
        metric_type: resolved,
        entries,
    })
}
