use anyhow::{Result, bail};
use chrono::{Duration, Utc};

use crate::db::Database;
use crate::models::config::Config;
use crate::models::note::{Note, NoteCategory};

pub struct AddNoteParams<'a> {
    pub text: &'a str,
    pub category: Option<&'a str>,
    pub tags: Option<&'a str>,
    pub date: Option<&'a str>,
}

pub struct ListNotesParams<'a> {
    pub days: Option<u32>,
    pub limit: Option<usize>,
    pub category: Option<&'a str>,
    pub tag: Option<&'a str>,
}

pub fn add_note(db: &Database, config: &Config, params: AddNoteParams<'_>) -> Result<Note> {
    let text = params.text.trim();
    if text.is_empty() {
        bail!("note text cannot be empty");
    }
    let tz = config.resolve_tz()?;
    let category = match params.category {
        Some(c) => c.parse()?,
        None => NoteCategory::General,
    };
    let timestamp = if let Some(d) = params.date {
        tz.parse_date_or_timestamp(d)?
    } else {
        Utc::now()
    };
    let tags: Vec<String> = params
        .tags
        .map(|s| {
            s.split(',')
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .collect()
        })
        .unwrap_or_default();

    let mut note = Note::new(text, category);
    note.timestamp = timestamp;
    note.tags = tags;
    db.insert_note(&note)?;
    Ok(note)
}

pub fn list_notes(
    db: &Database,
    config: &Config,
    params: ListNotesParams<'_>,
) -> Result<Vec<Note>> {
    let tz = config.resolve_tz()?;
    let category = match params.category {
        Some(c) => Some(c.parse::<NoteCategory>()?),
        None => None,
    };

    let (from, to) = if let Some(days) = params.days {
        let today = tz.today();
        let span = days.max(1);
        (Some(today - Duration::days((span - 1) as i64)), Some(today))
    } else {
        (None, None)
    };

    let limit = params.limit.or(if params.days.is_none() {
        Some(50)
    } else {
        None
    });

    db.query_notes_in_tz(from, to, category, params.tag, limit, &tz)
}

pub fn delete_note(db: &Database, id: &str) -> Result<()> {
    if !db.delete_note(id)? {
        bail!("note not found: {}", id);
    }
    Ok(())
}
