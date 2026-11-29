use anyhow::{Result, bail};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NoteCategory {
    Feeling,
    Diet,
    Med,
    Shopping,
    #[default]
    General,
}

impl FromStr for NoteCategory {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_lowercase().as_str() {
            "feeling" => Ok(Self::Feeling),
            "diet" => Ok(Self::Diet),
            "med" => Ok(Self::Med),
            "shopping" => Ok(Self::Shopping),
            "general" => Ok(Self::General),
            other => bail!(
                "invalid note category '{}': expected feeling, diet, med, shopping, or general",
                other
            ),
        }
    }
}

impl fmt::Display for NoteCategory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Feeling => write!(f, "feeling"),
            Self::Diet => write!(f, "diet"),
            Self::Med => write!(f, "med"),
            Self::Shopping => write!(f, "shopping"),
            Self::General => write!(f, "general"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Note {
    pub id: String,
    pub timestamp: DateTime<Utc>,
    pub category: NoteCategory,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

impl Note {
    pub fn new(text: impl Into<String>, category: NoteCategory) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            timestamp: Utc::now(),
            category,
            text: text.into(),
            tags: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_category_roundtrip_and_validation() {
        for raw in ["feeling", "diet", "med", "shopping", "general"] {
            let parsed: NoteCategory = raw.parse().unwrap();
            assert_eq!(parsed.to_string(), raw);
        }
        assert!("invalid".parse::<NoteCategory>().is_err());
    }
}
