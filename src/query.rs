//! What a chart asks for. It knows nothing of the database, or of how it's written in a file.
use serde::Deserialize;

/// What becomes of many values.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Family {
    Count,
    Sum,
    Average,
    Max,
    Latest,
    Distinct,
    P50,
    P90,
    P95,
    P99,
    #[serde(rename = "p99.9")]
    P999,
}

impl Family {
    /// Whether nothing makes it 0.
    pub fn adds_up(self) -> bool {
        matches!(self, Family::Count | Family::Sum)
    }
}

/// The field that every event that was sent has, and what's read doesn't.
pub const EVENT: &str = "";

/// One number out of many events: of those that have this field.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub family: Family,
    pub field: String,
    /// What only this part is narrowed down to.
    pub only: Vec<Where>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Is {
    /// As numbers, if both are.
    Equal(String),
    Not(String),
    Less(f64),
    More(f64),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Where {
    pub field: String,
    pub is: Is,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Query {
    pub part: Part,
    /// What it's divided by.
    pub over: Option<Part>,
    pub by: Option<String>,
    /// How many groups there are, besides the rest as one.
    pub top: Option<usize>,
    pub only: Vec<Where>,
}

impl Query {
    pub fn of(family: Family, field: &str) -> Query {
        Query { part: Part { family, field: field.into(), only: Vec::new() }, over: None, by: None, top: None, only: Vec::new() }
    }

    /// Whether it's a total, which is more the longer the time it's of.
    pub fn grows(&self) -> bool {
        self.over.is_none() && self.part.family.adds_up()
    }
}

pub fn is_field(name: &str) -> bool {
    name.len() <= 100
        && name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "_.:-".contains(c))
}
