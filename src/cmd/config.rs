use anyhow::Result;
use serde_json::json;

use openvital::core::tz::AppTz;
use openvital::core::units::{validate_finite_non_negative, validate_finite_positive};
use openvital::models::config::Config;
use openvital::output;

pub fn run_show(human: bool) -> Result<()> {
    let config = Config::load()?;
    if human {
        let toml_str = toml::to_string_pretty(&config)?;
        println!("{}", toml_str);
    } else {
        let out = output::success("config", json!({ "config": config }));
        println!("{}", serde_json::to_string(&out)?);
    }
    Ok(())
}

pub fn run_set(key: &str, value: &str) -> Result<()> {
    Config::update(|config| {
        match key {
            "timezone" => {
                let trimmed = value.trim();
                if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
                    config.timezone = None;
                } else {
                    // Validate IANA timezone before saving
                    AppTz::resolve(Some(trimmed))?;
                    config.timezone = Some(trimmed.to_string());
                }
            }
            "height" | "height_cm" => {
                let raw: f64 = value.parse()?;
                validate_finite_positive(key, raw)?;
                let cm = if key == "height_cm" {
                    raw
                } else {
                    openvital::core::units::from_input(raw, "height", &config.units)
                };
                validate_finite_positive(key, cm)?;
                config.profile.height_cm = Some(cm);
            }
            "birth_year" => config.profile.birth_year = Some(value.parse()?),
            "gender" => config.profile.gender = Some(value.to_string()),
            "sex" => config.profile.sex = Some(value.to_string()),
            "activity_level" => config.profile.activity_level = Some(value.to_string()),
            "calorie_budget" => {
                let v: f64 = value.parse()?;
                config.profile.calorie_budget = Some(validate_finite_non_negative(key, v)?);
            }
            "protein_target_g" => {
                let v: f64 = value.parse()?;
                config.profile.protein_target_g = Some(validate_finite_non_negative(key, v)?);
            }
            "fat_limit_g" => {
                let v: f64 = value.parse()?;
                config.profile.fat_limit_g = Some(validate_finite_non_negative(key, v)?);
            }
            "fruit_limit_g" => {
                let v: f64 = value.parse()?;
                config.profile.fruit_limit_g = Some(validate_finite_non_negative(key, v)?);
            }
            "dietary_rules" => {
                config.profile.dietary_rules = value
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
            "conditions" => {
                config.profile.conditions = value
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
            "primary_exercise" => config.profile.primary_exercise = Some(value.to_string()),
            "units.system" => match value {
                "metric" => config.units = openvital::models::config::Units::default(),
                "imperial" => config.units = openvital::models::config::Units::imperial(),
                _ => anyhow::bail!("units.system must be 'metric' or 'imperial'"),
            },
            k if k.starts_with("alias.") => {
                let alias = k.strip_prefix("alias.").unwrap();
                config.aliases.insert(alias.to_string(), value.to_string());
            }
            _ => anyhow::bail!(
                "unknown config key: '{}'. Valid keys: timezone, height, height_cm, birth_year, \
                 gender, sex, activity_level, calorie_budget, protein_target_g, fat_limit_g, \
                 fruit_limit_g, dietary_rules, conditions, primary_exercise, units.system, alias.<name>",
                key
            ),
        }
        Ok(())
    })?;

    let out = output::success("config", json!({ "key": key, "value": value }));
    println!("{}", serde_json::to_string(&out)?);
    Ok(())
}
