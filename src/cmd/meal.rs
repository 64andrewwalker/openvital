use anyhow::Result;
use serde_json::json;

use openvital::core::meal::{self, AddMealParams, AddPresetParams, EditMealParams};
use openvital::db::Database;
use openvital::models::config::Config;
use openvital::output;
use openvital::output::human;

pub fn run_add(params: AddMealParams<'_>, human_flag: bool) -> Result<()> {
    let config = Config::load()?;
    let tz = config.resolve_tz()?;
    let db = Database::open(&Config::db_path())?;

    let meal = meal::add_meal(&db, &config, params)?;

    if human_flag {
        println!("Logged meal: {}", human::format_meal(&meal, &tz));
    } else {
        let out = output::success("meal_add", json!({ "meal": meal }));
        println!("{}", serde_json::to_string(&out)?);
    }
    Ok(())
}

pub fn run_list(date_str: Option<&str>, days: Option<u32>, human_flag: bool) -> Result<()> {
    let config = Config::load()?;
    let tz = config.resolve_tz()?;
    let db = Database::open(&Config::db_path())?;

    let date = match date_str {
        Some(s) => Some(tz.parse_date(s)?),
        None => None,
    };

    let (from, to, meals) = meal::list_meals(&db, &config, date, days)?;

    if human_flag {
        if meals.is_empty() {
            if from == to {
                println!("No meals logged for {}.", from);
            } else {
                println!("No meals logged from {} to {}.", from, to);
            }
        } else {
            if from == to {
                println!("=== Meals — {} ===", from);
            } else {
                println!("=== Meals — {} to {} ===", from, to);
            }
            for m in &meals {
                println!("  {}", human::format_meal(m, &tz));
            }
        }
    } else {
        let out = output::success(
            "meal_list",
            json!({
                "from": from.to_string(),
                "to": to.to_string(),
                "timezone": tz.name(),
                "count": meals.len(),
                "meals": meals,
            }),
        );
        println!("{}", serde_json::to_string(&out)?);
    }
    Ok(())
}

pub fn run_summary(date_str: Option<&str>, human_flag: bool) -> Result<()> {
    let config = Config::load()?;
    let tz = config.resolve_tz()?;
    let db = Database::open(&Config::db_path())?;

    let date = match date_str {
        Some(s) => Some(tz.parse_date(s)?),
        None => None,
    };

    let summary = meal::summarize_date(&db, &config, date)?;

    if human_flag {
        println!("{}", human::format_meal_summary(&summary));
    } else {
        let out = output::success("meal_summary", serde_json::to_value(&summary)?);
        println!("{}", serde_json::to_string(&out)?);
    }
    Ok(())
}

pub fn run_edit(id: &str, params: EditMealParams<'_>, human_flag: bool) -> Result<()> {
    let config = Config::load()?;
    let tz = config.resolve_tz()?;
    let db = Database::open(&Config::db_path())?;

    let updated = meal::edit_meal(&db, &config, id, params)?;

    if human_flag {
        println!("Updated meal: {}", human::format_meal(&updated, &tz));
    } else {
        let out = output::success("meal_edit", json!({ "meal": updated }));
        println!("{}", serde_json::to_string(&out)?);
    }
    Ok(())
}

pub fn run_delete(id: &str, human_flag: bool) -> Result<()> {
    let db = Database::open(&Config::db_path())?;
    meal::delete_meal(&db, id)?;

    if human_flag {
        println!("Deleted meal: {}", id);
    } else {
        let out = output::success("meal_delete", json!({ "id": id, "deleted": true }));
        println!("{}", serde_json::to_string(&out)?);
    }
    Ok(())
}

pub fn run_preset_add(params: AddPresetParams<'_>, human_flag: bool) -> Result<()> {
    let db = Database::open(&Config::db_path())?;
    let preset = meal::add_preset(&db, params)?;

    if human_flag {
        println!("Saved meal preset: {}", preset.name);
    } else {
        let out = output::success("meal_preset_add", json!({ "preset": preset }));
        println!("{}", serde_json::to_string(&out)?);
    }
    Ok(())
}

pub fn run_preset_list(human_flag: bool) -> Result<()> {
    let db = Database::open(&Config::db_path())?;
    let presets = meal::list_presets(&db)?;

    if human_flag {
        println!("{}", human::format_meal_presets(&presets));
    } else {
        let out = output::success(
            "meal_preset_list",
            json!({ "count": presets.len(), "presets": presets }),
        );
        println!("{}", serde_json::to_string(&out)?);
    }
    Ok(())
}

pub fn run_preset_delete(name_or_id: &str, human_flag: bool) -> Result<()> {
    let db = Database::open(&Config::db_path())?;
    meal::delete_preset(&db, name_or_id)?;

    if human_flag {
        println!("Deleted meal preset: {}", name_or_id);
    } else {
        let out = output::success(
            "meal_preset_delete",
            json!({ "target": name_or_id, "deleted": true }),
        );
        println!("{}", serde_json::to_string(&out)?);
    }
    Ok(())
}
