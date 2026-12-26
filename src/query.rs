//! What a chart asks for, like `p99 duration by country where os = android`. It knows nothing of the database.

use std::iter::Peekable;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Family {
    Count,
    Sum,
    Average,
    Max,
    Latest,
    Distinct,
    /// From 0 to 100.
    Percentile(f64),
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
    /// What only this part is narrowed down to, as in `count where status > 499 / count`.
    pub only: Vec<Where>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Is {
    Equal,
    Not,
    Less,
    More,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Where {
    pub field: String,
    pub is: Is,
    pub value: String,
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
    pub fn parse(text: &str) -> Result<Query, String> {
        let words = words(text)?;
        let mut words = words.iter().map(String::as_str).peekable();
        let top = match words.next_if_eq(&"top") {
            Some(_) => Some(words.next().and_then(|n| n.parse().ok()).filter(|n| *n > 0).ok_or("`top` needs a number, like `top 5`")?),
            None => None,
        };
        let mut part = part(&mut words)?;
        let mut only = wheres(&mut words)?;
        let mut over = None;
        if words.next_if_eq(&"/").is_some() {
            part.only = std::mem::take(&mut only);
            over = Some(self::part(&mut words)?);
        }
        let by = words.next_if_eq(&"by").map(|_| field(words.next())).transpose()?;
        if top.is_some() && by.is_none() {
            return Err("`top` needs a `by`, like `top 5 count by path`".into());
        }
        only.extend(wheres(&mut words)?);
        match words.next() {
            Some(word) => Err(format!("didn't expect `{word}`")),
            None => Ok(Query { part, over, by, top, only }),
        }
    }

    /// Whether it's a total, which is more the longer the time it's of.
    pub fn grows(&self) -> bool {
        self.over.is_none() && self.part.family.adds_up()
    }
}

fn wheres<'a>(words: &mut Peekable<impl Iterator<Item = &'a str>>) -> Result<Vec<Where>, String> {
    let mut only = Vec::new();
    let mut more = words.next_if_eq(&"where").is_some();
    while more {
        let field = field(words.next())?;
        let is = match words.next() {
            Some("=") => Is::Equal,
            Some("!=") => Is::Not,
            Some("<") => Is::Less,
            Some(">") => Is::More,
            _ => return Err(format!("after `where {field}` comes =, !=, < or >")),
        };
        let value = words.next().ok_or(format!("what should {field} be compared to?"))?.to_string();
        only.push(Where { field, is, value });
        more = words.next_if_eq(&"and").is_some();
    }
    Ok(only)
}

fn part<'a>(words: &mut Peekable<impl Iterator<Item = &'a str>>) -> Result<Part, String> {
    let word = words.next().ok_or("it asks for nothing")?;
    let family = match word {
        "count" => Family::Count,
        "sum" => Family::Sum,
        "average" => Family::Average,
        "max" => Family::Max,
        "latest" => Family::Latest,
        "distinct" => Family::Distinct,
        _ => match word.strip_prefix('p').and_then(|p| p.parse::<f64>().ok()) {
            Some(p) if (0.0..=100.0).contains(&p) => Family::Percentile(p),
            _ => return Err(format!("`{word}` isn't count, sum, average, max, latest, distinct, or a percentile like p99")),
        },
    };
    let bare = family == Family::Count && matches!(words.peek(), None | Some(&("/" | "by" | "where")));
    Ok(Part { family, field: if bare { EVENT.into() } else { field(words.next())? }, only: Vec::new() })
}

fn field(word: Option<&str>) -> Result<String, String> {
    let word = word.ok_or("the name of a field is missing")?;
    if is_field(word) { Ok(word.to_string()) } else { Err(format!("`{word}` can't be the name of a field")) }
}

pub fn is_field(name: &str) -> bool {
    name.len() <= 100
        && name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "_.:-".contains(c))
}

/// Words, where one in quotes can have spaces.
fn words(text: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut rest = text.trim_start();
    while !rest.is_empty() {
        let (word, after) = match rest.strip_prefix('"') {
            Some(quoted) => quoted.split_once('"').ok_or("a quote isn't closed")?,
            None => rest.split_once(char::is_whitespace).unwrap_or((rest, "")),
        };
        words.push(word.to_string());
        rest = after.trim_start();
    }
    Ok(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_query_reads_as_it_is_written() {
        let query = Query::parse(r#"top 5 p99.9 took / count by path where os = "Windows 11" and took > 2"#).unwrap();
        assert_eq!(query.part, Part { family: Family::Percentile(99.9), field: "took".into(), only: vec![] });
        assert_eq!(query.over, Some(Part { family: Family::Count, field: EVENT.into(), only: vec![] }));
        assert_eq!((query.by.as_deref(), query.top), (Some("path"), Some(5)));
        assert_eq!(query.only[0], Where { field: "os".into(), is: Is::Equal, value: "Windows 11".into() });
        assert_eq!(query.only[1].is, Is::More);
        let failed = Query::parse("count where status > 499 / count where os = mac").unwrap();
        assert_eq!((failed.part.only.len(), failed.only.len()), (1, 1));
    }

    #[test]
    fn a_wrong_one_is_refused() {
        for wrong in ["", "median took", "p101 took", "sum", "sum by path", "top 5 count", "count where os", "count by path twice", "sum a\"b", r#"count where os = "x"#] {
            assert!(Query::parse(wrong).is_err(), "{wrong}");
        }
    }
}
