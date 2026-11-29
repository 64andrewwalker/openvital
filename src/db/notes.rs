use anyhow::Result;
use chrono::{DateTime, Duration, NaiveDate, Utc};
use rusqlite::params;

use crate::core::tz::AppTz;
use crate::models::note::{Note, NoteCategory};

use super::Database;

struct NoteRow {
    id: String,
    timestamp: String,
    category: String,
    text: String,
    tags: Option<String>,
}

fn row_to_note(r: NoteRow) -> Result<Note> {
    let timestamp = DateTime::parse_from_rfc3339(&r.timestamp)?.with_timezone(&Utc);
    let category: NoteCategory = r.category.parse().unwrap_or(NoteCategory::General);
    let tags: Vec<String> = match r.tags {
        Some(ref t) if !t.trim().is_empty() => serde_json::from_str(t).unwrap_or_default(),
        _ => Vec::new(),
    };
    Ok(Note {
        id: r.id,
        timestamp,
        category,
        text: r.text,
        tags,
    })
}

impl Database {
    pub fn insert_note(&self, note: &Note) -> Result<()> {
        let tags_json = if note.tags.is_empty() {
            None
        } else {
            Some(serde_json::to_string(&note.tags)?)
        };
        self.conn.execute(
            "INSERT INTO notes (id, timestamp, category, text, tags)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                note.id,
                note.timestamp.to_rfc3339(),
                note.category.to_string(),
                note.text,
                tags_json,
            ],
        )?;
        Ok(())
    }

    pub fn delete_note(&self, id: &str) -> Result<bool> {
        let count = self
            .conn
            .execute("DELETE FROM notes WHERE id = ?1", params![id])?;
        Ok(count > 0)
    }

    /// Query notes ordered newest-first, optionally filtered by local date range, category, tag, and limit.
    pub fn query_notes_in_tz(
        &self,
        from: Option<NaiveDate>,
        to: Option<NaiveDate>,
        category: Option<NoteCategory>,
        tag: Option<&str>,
        limit: Option<usize>,
        tz: &AppTz,
    ) -> Result<Vec<Note>> {
        let from_str = from
            .map(|d| format!("{}T00:00:00", d - Duration::days(1)))
            .unwrap_or_default();
        let to_str = to
            .map(|d| format!("{}T00:00:00", d + Duration::days(2)))
            .unwrap_or_else(|| "9999-12-31T23:59:59Z".to_string());

        let mut stmt = self.conn.prepare(
            "SELECT id, timestamp, category, text, tags
             FROM notes
             WHERE timestamp >= ?1 AND timestamp < ?2
             ORDER BY timestamp DESC",
        )?;
        let rows = stmt.query_map(params![from_str, to_str], |row| {
            Ok(NoteRow {
                id: row.get(0)?,
                timestamp: row.get(1)?,
                category: row.get(2)?,
                text: row.get(3)?,
                tags: row.get(4)?,
            })
        })?;

        let tag_lower = tag.map(|t| t.trim().to_lowercase());
        let mut notes = Vec::new();
        for row in rows {
            let n = row_to_note(row?)?;
            let local_date = tz.date_of(n.timestamp);
            if from.is_some_and(|f| local_date < f) || to.is_some_and(|t| local_date > t) {
                continue;
            }
            if let Some(cat) = category
                && n.category != cat
            {
                continue;
            }
            if let Some(ref needle) = tag_lower
                && !n.tags.iter().any(|t| t.to_lowercase() == *needle)
            {
                continue;
            }
            notes.push(n);
        }

        notes.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
        if let Some(max) = limit {
            notes.truncate(max);
        }
        Ok(notes)
    }
}
