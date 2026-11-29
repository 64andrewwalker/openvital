use anyhow::Result;
use chrono::{DateTime, Duration, NaiveDate, Utc};
use rusqlite::params;

use crate::core::tz::AppTz;
use crate::models::meal::{Meal, MealPreset, MealSlot};

use super::Database;

struct MealRow {
    id: String,
    timestamp: String,
    slot: String,
    name: String,
    kcal: Option<f64>,
    protein_g: Option<f64>,
    carbs_g: Option<f64>,
    fat_g: Option<f64>,
    veggies_g: Option<f64>,
    fiber_g: Option<f64>,
    fruit_g: Option<f64>,
    tags: Option<String>,
    note: Option<String>,
    source: String,
    preset_name: Option<String>,
}

fn row_to_meal(r: MealRow) -> Result<Meal> {
    let timestamp = DateTime::parse_from_rfc3339(&r.timestamp)?.with_timezone(&Utc);
    let slot: MealSlot = r.slot.parse()?;
    let tags: Vec<String> = match r.tags {
        Some(ref t) if !t.trim().is_empty() => serde_json::from_str(t).unwrap_or_default(),
        _ => Vec::new(),
    };
    Ok(Meal {
        id: r.id,
        timestamp,
        slot,
        name: r.name,
        kcal: r.kcal,
        protein_g: r.protein_g,
        carbs_g: r.carbs_g,
        fat_g: r.fat_g,
        veggies_g: r.veggies_g,
        fiber_g: r.fiber_g,
        fruit_g: r.fruit_g,
        tags,
        note: r.note,
        source: r.source,
        preset_name: r.preset_name,
    })
}

const MEAL_COLS: &str = "id, timestamp, slot, name, kcal, protein_g, carbs_g, fat_g, veggies_g, fiber_g, fruit_g, tags, note, source, preset_name";

macro_rules! map_meal_row {
    ($row:expr) => {
        Ok(MealRow {
            id: $row.get(0)?,
            timestamp: $row.get(1)?,
            slot: $row.get(2)?,
            name: $row.get(3)?,
            kcal: $row.get(4)?,
            protein_g: $row.get(5)?,
            carbs_g: $row.get(6)?,
            fat_g: $row.get(7)?,
            veggies_g: $row.get(8)?,
            fiber_g: $row.get(9)?,
            fruit_g: $row.get(10)?,
            tags: $row.get(11)?,
            note: $row.get(12)?,
            source: $row.get(13)?,
            preset_name: $row.get(14)?,
        })
    };
}

struct PresetRow {
    id: String,
    name: String,
    slot: Option<String>,
    kcal: Option<f64>,
    protein_g: Option<f64>,
    carbs_g: Option<f64>,
    fat_g: Option<f64>,
    veggies_g: Option<f64>,
    fiber_g: Option<f64>,
    fruit_g: Option<f64>,
    tags: Option<String>,
    note: Option<String>,
    created_at: String,
}

fn row_to_preset(r: PresetRow) -> Result<MealPreset> {
    let slot = match r.slot {
        Some(ref s) if !s.trim().is_empty() => Some(s.parse()?),
        _ => None,
    };
    let tags: Vec<String> = match r.tags {
        Some(ref t) if !t.trim().is_empty() => serde_json::from_str(t).unwrap_or_default(),
        _ => Vec::new(),
    };
    let created_at = DateTime::parse_from_rfc3339(&r.created_at)?.with_timezone(&Utc);
    Ok(MealPreset {
        id: r.id,
        name: r.name,
        slot,
        kcal: r.kcal,
        protein_g: r.protein_g,
        carbs_g: r.carbs_g,
        fat_g: r.fat_g,
        veggies_g: r.veggies_g,
        fiber_g: r.fiber_g,
        fruit_g: r.fruit_g,
        tags,
        note: r.note,
        created_at,
    })
}

const PRESET_COLS: &str = "id, name, slot, kcal, protein_g, carbs_g, fat_g, veggies_g, fiber_g, fruit_g, tags, note, created_at";

macro_rules! map_preset_row {
    ($row:expr) => {
        Ok(PresetRow {
            id: $row.get(0)?,
            name: $row.get(1)?,
            slot: $row.get(2)?,
            kcal: $row.get(3)?,
            protein_g: $row.get(4)?,
            carbs_g: $row.get(5)?,
            fat_g: $row.get(6)?,
            veggies_g: $row.get(7)?,
            fiber_g: $row.get(8)?,
            fruit_g: $row.get(9)?,
            tags: $row.get(10)?,
            note: $row.get(11)?,
            created_at: $row.get(12)?,
        })
    };
}

impl Database {
    pub fn insert_meal(&self, meal: &Meal) -> Result<()> {
        let tags_json = if meal.tags.is_empty() {
            None
        } else {
            Some(serde_json::to_string(&meal.tags)?)
        };
        self.conn.execute(
            "INSERT INTO meals (id, timestamp, slot, name, kcal, protein_g, carbs_g, fat_g, veggies_g, fiber_g, fruit_g, tags, note, source, preset_name)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                meal.id,
                meal.timestamp.to_rfc3339(),
                meal.slot.to_string(),
                meal.name,
                meal.kcal,
                meal.protein_g,
                meal.carbs_g,
                meal.fat_g,
                meal.veggies_g,
                meal.fiber_g,
                meal.fruit_g,
                tags_json,
                meal.note,
                meal.source,
                meal.preset_name,
            ],
        )?;
        Ok(())
    }

    pub fn get_meal_by_id(&self, id: &str) -> Result<Option<Meal>> {
        let sql = format!("SELECT {MEAL_COLS} FROM meals WHERE id = ?1");
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows = stmt.query_map(params![id], |row| map_meal_row!(row))?;
        match rows.next() {
            Some(row) => Ok(Some(row_to_meal(row?)?)),
            None => Ok(None),
        }
    }

    pub fn update_meal(&self, meal: &Meal) -> Result<bool> {
        let tags_json = if meal.tags.is_empty() {
            None
        } else {
            Some(serde_json::to_string(&meal.tags)?)
        };
        let count = self.conn.execute(
            "UPDATE meals
             SET timestamp = ?1, slot = ?2, name = ?3, kcal = ?4, protein_g = ?5,
                 carbs_g = ?6, fat_g = ?7, veggies_g = ?8, fiber_g = ?9, fruit_g = ?10,
                 tags = ?11, note = ?12, source = ?13
             WHERE id = ?14",
            params![
                meal.timestamp.to_rfc3339(),
                meal.slot.to_string(),
                meal.name,
                meal.kcal,
                meal.protein_g,
                meal.carbs_g,
                meal.fat_g,
                meal.veggies_g,
                meal.fiber_g,
                meal.fruit_g,
                tags_json,
                meal.note,
                meal.source,
                meal.id,
            ],
        )?;
        Ok(count > 0)
    }

    pub fn delete_meal(&self, id: &str) -> Result<bool> {
        let count = self
            .conn
            .execute("DELETE FROM meals WHERE id = ?1", params![id])?;
        Ok(count > 0)
    }

    pub fn query_meals_by_date_in_tz(&self, date: NaiveDate, tz: &AppTz) -> Result<Vec<Meal>> {
        self.query_meals_by_date_range_in_tz(date, date, tz)
    }

    pub fn query_meals_by_date_range_in_tz(
        &self,
        from: NaiveDate,
        to: NaiveDate,
        tz: &AppTz,
    ) -> Result<Vec<Meal>> {
        let start = format!("{}T00:00:00", from - Duration::days(1));
        let end_excl = format!("{}T00:00:00", to + Duration::days(2));
        let sql = format!(
            "SELECT {MEAL_COLS} FROM meals WHERE timestamp >= ?1 AND timestamp < ?2 ORDER BY timestamp ASC"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![start, end_excl], |row| map_meal_row!(row))?;

        let mut meals = Vec::new();
        for row in rows {
            let m = row_to_meal(row?)?;
            let local_date = tz.date_of(m.timestamp);
            if local_date >= from && local_date <= to {
                meals.push(m);
            }
        }
        meals.sort_by_key(|m| m.timestamp);
        Ok(meals)
    }

    pub fn query_all_meals(&self) -> Result<Vec<Meal>> {
        let sql = format!("SELECT {MEAL_COLS} FROM meals ORDER BY timestamp ASC");
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], |row| map_meal_row!(row))?;
        let mut meals = Vec::new();
        for row in rows {
            meals.push(row_to_meal(row?)?);
        }
        meals.sort_by_key(|m| m.timestamp);
        Ok(meals)
    }

    // ── Meal Presets ─────────────────────────────────────────────────────────

    pub fn insert_meal_preset(&self, preset: &MealPreset) -> Result<()> {
        let tags_json = if preset.tags.is_empty() {
            None
        } else {
            Some(serde_json::to_string(&preset.tags)?)
        };
        let slot_str = preset.slot.map(|s| s.to_string());
        self.conn.execute(
            "INSERT INTO meal_presets (id, name, slot, kcal, protein_g, carbs_g, fat_g, veggies_g, fiber_g, fruit_g, tags, note, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                preset.id,
                preset.name,
                slot_str,
                preset.kcal,
                preset.protein_g,
                preset.carbs_g,
                preset.fat_g,
                preset.veggies_g,
                preset.fiber_g,
                preset.fruit_g,
                tags_json,
                preset.note,
                preset.created_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn get_meal_preset_by_name(&self, name: &str) -> Result<Option<MealPreset>> {
        let sql = format!("SELECT {PRESET_COLS} FROM meal_presets WHERE LOWER(name) = LOWER(?1)");
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows = stmt.query_map(params![name], |row| map_preset_row!(row))?;
        match rows.next() {
            Some(row) => Ok(Some(row_to_preset(row?)?)),
            None => Ok(None),
        }
    }

    pub fn list_meal_presets(&self) -> Result<Vec<MealPreset>> {
        let sql = format!("SELECT {PRESET_COLS} FROM meal_presets ORDER BY name ASC");
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], |row| map_preset_row!(row))?;
        let mut presets = Vec::new();
        for row in rows {
            presets.push(row_to_preset(row?)?);
        }
        Ok(presets)
    }

    pub fn delete_meal_preset(&self, name_or_id: &str) -> Result<bool> {
        let count = self.conn.execute(
            "DELETE FROM meal_presets WHERE id = ?1 OR LOWER(name) = LOWER(?1)",
            params![name_or_id],
        )?;
        Ok(count > 0)
    }
}
