use anyhow::{Result, bail};

use crate::models::config::Units;
use crate::models::metric::default_unit;

const KG_TO_LBS: f64 = 2.20462;
const IN_TO_CM: f64 = 2.54;
const FT_TO_CM: f64 = 30.48;
const FLOZ_TO_ML: f64 = 29.5735;
pub const KJ_PER_KCAL: f64 = 4.184;

/// Normalize an energy reading to `kcal`, converting `kJ` via `/ 4.184`
/// and returning a structured error on incompatible units or non-finite values.
pub fn normalize_energy_to_kcal(value: f64, unit: &str) -> Result<f64> {
    if !value.is_finite() {
        bail!("energy value must be finite");
    }
    match unit.trim().to_lowercase().as_str() {
        "" | "kcal" | "cal" | "calories" | "kilocalories" => Ok(value),
        "kj" | "kilojoules" => Ok(value / KJ_PER_KCAL),
        other => bail!(
            "incompatible energy unit '{}' for calories_in (expected kcal or kJ)",
            other
        ),
    }
}

/// Validate that a numeric target/measurement is finite, non-negative, and safe to round to 1 decimal place.
pub fn validate_finite_non_negative(name: &str, v: f64) -> Result<f64> {
    if !v.is_finite() || v < 0.0 || !(v * 10.0).is_finite() {
        bail!("{name} must be a non-negative finite number");
    }
    Ok(v)
}

/// Validate that a numeric target/measurement is finite, strictly positive, and safe to round to 1 decimal place.
pub fn validate_finite_positive(name: &str, v: f64) -> Result<f64> {
    if !v.is_finite() || v <= 0.0 || !(v * 10.0).is_finite() {
        bail!("{name} must be a positive finite number");
    }
    Ok(v)
}

/// Convert a stored (metric) value to display value + display unit string.
pub fn to_display(value: f64, metric_type: &str, units: &Units) -> (f64, String) {
    if !units.is_imperial() {
        return (value, default_unit(metric_type).to_string());
    }

    match metric_type {
        "weight" => (round1(value * KG_TO_LBS), "lbs".to_string()),
        "waist" => (round1(value / IN_TO_CM), "in".to_string()),
        "height" => (round1(value / FT_TO_CM), "ft".to_string()),
        "water" => (round1(value / FLOZ_TO_ML), "fl oz".to_string()),
        "temperature" => (round1(value * 1.8 + 32.0), "\u{00b0}F".to_string()),
        _ => (value, default_unit(metric_type).to_string()),
    }
}

/// Return the display unit string for a metric in the active unit system.
pub fn display_unit(metric_type: &str, units: &Units) -> String {
    to_display(0.0, metric_type, units).1
}

/// Convert a metric-space change/rate to display-space rate.
pub fn to_display_rate(rate: f64, metric_type: &str, units: &Units) -> f64 {
    if !units.is_imperial() {
        return rate;
    }

    match metric_type {
        "weight" => round1(rate * KG_TO_LBS),
        "waist" => round1(rate / IN_TO_CM),
        "height" => round1(rate / FT_TO_CM),
        "water" => round1(rate / FLOZ_TO_ML),
        "temperature" => round1(rate * 1.8),
        _ => rate,
    }
}

/// Convert a user-input value (in their configured unit system) to metric for storage.
pub fn from_input(value: f64, metric_type: &str, units: &Units) -> f64 {
    if !units.is_imperial() {
        return value;
    }

    match metric_type {
        "weight" => value / KG_TO_LBS,
        "waist" => value * IN_TO_CM,
        "height" => value * FT_TO_CM,
        "water" => value * FLOZ_TO_ML,
        "temperature" => (value - 32.0) / 1.8,
        _ => value,
    }
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}
