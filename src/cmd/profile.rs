use anyhow::Result;
use serde_json::json;

use openvital::core::units::{validate_finite_non_negative, validate_finite_positive};
use openvital::models::config::Config;
use openvital::output;
use openvital::output::human;

pub struct ProfileSetArgs {
    pub height_cm: Option<f64>,
    pub sex: Option<String>,
    pub birth_year: Option<u16>,
    pub activity_level: Option<String>,
    pub calorie_budget: Option<f64>,
    pub protein_target_g: Option<f64>,
    pub fat_limit_g: Option<f64>,
    pub fruit_limit_g: Option<f64>,
    pub dietary_rules: Option<String>,
    pub conditions: Option<String>,
    pub primary_exercise: Option<String>,
}

pub fn run_show(human_flag: bool) -> Result<()> {
    let config = Config::load()?;
    let tz = config.resolve_tz()?;

    if human_flag {
        println!("{}", human::format_profile(&config.profile, &tz.name()));
    } else {
        let out = output::success(
            "profile",
            json!({
                "timezone": tz.name(),
                "profile": config.profile,
            }),
        );
        println!("{}", serde_json::to_string(&out)?);
    }
    Ok(())
}

pub fn run_set(args: ProfileSetArgs, human_flag: bool) -> Result<()> {
    let config = Config::update(|config| {
        if let Some(h) = args.height_cm {
            config.profile.height_cm = Some(validate_finite_positive("--height-cm", h)?);
        }
        if let Some(s) = args.sex {
            config.profile.sex = if s.trim().is_empty() {
                None
            } else {
                Some(s.trim().to_string())
            };
        }
        if let Some(y) = args.birth_year {
            config.profile.birth_year = Some(y);
        }
        if let Some(a) = args.activity_level {
            config.profile.activity_level = if a.trim().is_empty() {
                None
            } else {
                Some(a.trim().to_string())
            };
        }
        if let Some(c) = args.calorie_budget {
            config.profile.calorie_budget =
                Some(validate_finite_non_negative("--calorie-budget", c)?);
        }
        if let Some(p) = args.protein_target_g {
            config.profile.protein_target_g =
                Some(validate_finite_non_negative("--protein-target-g", p)?);
        }
        if let Some(f) = args.fat_limit_g {
            config.profile.fat_limit_g = Some(validate_finite_non_negative("--fat-limit-g", f)?);
        }
        if let Some(fr) = args.fruit_limit_g {
            config.profile.fruit_limit_g =
                Some(validate_finite_non_negative("--fruit-limit-g", fr)?);
        }
        if let Some(rules) = args.dietary_rules {
            config.profile.dietary_rules = rules
                .split(',')
                .map(|r| r.trim().to_string())
                .filter(|r| !r.is_empty())
                .collect();
        }
        if let Some(conds) = args.conditions {
            config.profile.conditions = conds
                .split(',')
                .map(|c| c.trim().to_string())
                .filter(|c| !c.is_empty())
                .collect();
        }
        if let Some(ex) = args.primary_exercise {
            config.profile.primary_exercise = if ex.trim().is_empty() {
                None
            } else {
                Some(ex.trim().to_string())
            };
        }
        Ok(())
    })?;

    let tz = config.resolve_tz()?;

    if human_flag {
        println!("{}", human::format_profile(&config.profile, &tz.name()));
    } else {
        let out = output::success(
            "profile",
            json!({
                "timezone": tz.name(),
                "profile": config.profile,
            }),
        );
        println!("{}", serde_json::to_string(&out)?);
    }
    Ok(())
}
