use anyhow::Result;
use serde_json::json;

use openvital::core::note::{self, AddNoteParams, ListNotesParams};
use openvital::db::Database;
use openvital::models::config::Config;
use openvital::output;
use openvital::output::human;

pub fn run_add(
    text: &str,
    category: &str,
    tags: Option<&str>,
    date: Option<&str>,
    human_flag: bool,
) -> Result<()> {
    let config = Config::load()?;
    let tz = config.resolve_tz()?;
    let db = Database::open(&Config::db_path())?;

    let note = note::add_note(
        &db,
        &config,
        AddNoteParams {
            text,
            category: Some(category),
            tags,
            date,
        },
    )?;

    if human_flag {
        println!("Added note: {}", human::format_note(&note, &tz));
    } else {
        let out = output::success("note_add", json!({ "note": note }));
        println!("{}", serde_json::to_string(&out)?);
    }
    Ok(())
}

pub fn run_list(
    date_str: Option<&str>,
    days: Option<u32>,
    limit: Option<usize>,
    category: Option<&str>,
    tag: Option<&str>,
    human_flag: bool,
) -> Result<()> {
    let config = Config::load()?;
    let tz = config.resolve_tz()?;
    let db = Database::open(&Config::db_path())?;

    let date = match date_str {
        Some(s) => Some(tz.parse_date(s)?),
        None => None,
    };

    let notes = note::list_notes(
        &db,
        &config,
        ListNotesParams {
            date,
            days,
            limit,
            category,
            tag,
        },
    )?;

    if human_flag {
        if notes.is_empty() {
            println!("No notes found.");
        } else {
            println!("=== Notes ({}) ===", notes.len());
            for n in &notes {
                println!("  {}", human::format_note(n, &tz));
            }
        }
    } else {
        let out = output::success(
            "note_list",
            json!({
                "timezone": tz.name(),
                "count": notes.len(),
                "notes": notes,
            }),
        );
        println!("{}", serde_json::to_string(&out)?);
    }
    Ok(())
}

pub fn run_delete(id: &str, human_flag: bool) -> Result<()> {
    let db = Database::open(&Config::db_path())?;
    note::delete_note(&db, id)?;

    if human_flag {
        println!("Deleted note: {}", id);
    } else {
        let out = output::success("note_delete", json!({ "id": id, "deleted": true }));
        println!("{}", serde_json::to_string(&out)?);
    }
    Ok(())
}
