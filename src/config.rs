//! The folder of files that say what to read and what to show: one for each project.
use crate::query::{Family, Query, is_field};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;

pub type Projects = BTreeMap<String, Project>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    #[serde(default)]
    pub title: String,
    /// How many days events are kept.
    #[serde(default = "a_month")]
    pub keep: u32,
    /// The environment variable that holds what programs have to know to send events. Without it, none can.
    pub token_env: Option<String>,
    /// Fields that the whole page can be narrowed down by.
    #[serde(default)]
    pub filters: Vec<String>,
    #[serde(default)]
    pub read: Vec<Read>,
    #[serde(default, rename = "chart")]
    pub charts: Vec<Chart>,
}

fn a_month() -> u32 {
    30
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Read {
    pub name: String,
    /// A program's `/metrics`, or a file that's written in the same way, again and again.
    pub url: String,
    /// Seconds.
    #[serde(default = "five")]
    pub every: u32,
}

fn five() -> u32 {
    5
}

#[derive(Clone, Copy, Deserialize, serde::Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Type {
    Line,
    Area,
    Bar,
    Table,
    Number,
}

#[derive(Clone, Copy, Default, Deserialize, serde::Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Unit {
    #[default]
    Plain,
    Seconds,
    Bytes,
    Percent,
}

/// One for all, or one for each thing that's shown.
#[derive(Deserialize)]
#[serde(untagged)]
enum Units {
    One(Unit),
    Each(BTreeMap<String, Unit>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    title: String,
    r#type: Type,
    unit: Option<Units>,
    #[serde(default)]
    log: bool,
    #[serde(default)]
    limit: toml::Table,
    show: toml::Value,
}

#[derive(Deserialize)]
#[serde(try_from = "Written")]
pub struct Chart {
    pub title: String,
    pub r#type: Type,
    /// Of each thing that's shown.
    pub units: Vec<Unit>,
    pub log: bool,
    pub limit: Option<(String, f64)>,
    pub show: Vec<(String, Query)>,
}

/// As many as there are colors that can be told apart, and one of them is for the rest.
const COLORS: usize = 8;

impl Type {
    pub fn over_time(self) -> bool {
        matches!(self, Type::Line | Type::Area)
    }
}

impl TryFrom<Written> for Chart {
    type Error = String;

    fn try_from(w: Written) -> Result<Chart, String> {
        let wrong = |why: &str| format!("chart \"{}\": {why}", w.title);
        let parse = |name: &str, text: &toml::Value| {
            let text = text.as_str().ok_or(wrong("what to show is text, like \"count by path\""))?;
            Ok::<_, String>((name.to_string(), Query::parse(text).map_err(|why| wrong(&format!("`{text}`: {why}")))?))
        };
        let mut show: Vec<_> = match &w.show {
            toml::Value::Table(all) => all.iter().map(|(name, text)| parse(name, text)).collect::<Result<_, _>>()?,
            one => vec![parse(&w.title, one)?],
        };
        let groups = show.iter().filter(|(_, q)| q.by.is_some()).count();
        let over_time = w.r#type.over_time();
        if show.is_empty() || show.len() > COLORS {
            return Err(wrong("it shows 1 to 8 things"));
        }
        if w.r#type == Type::Table {
            if show.iter().any(|(_, q)| q.by.is_none() || q.by != show[0].1.by) {
                return Err(wrong("all of a table is `by` the same field"));
            }
        } else if groups > 0 && show.len() > 1 {
            return Err(wrong("with a `by`, it can show only one thing"));
        }
        if w.r#type == Type::Number && groups > 0 {
            return Err(wrong("a number can't have a `by`"));
        }
        let most = if over_time { COLORS - 1 } else { 50 };
        if show.iter().any(|(_, q)| q.top.is_some_and(|top| top > most)) {
            return Err(wrong(&format!("`top` is at most {most} here")));
        }
        for (_, query) in show.iter_mut().filter(|(_, q)| q.by.is_some()) {
            query.top.get_or_insert(most.min(20));
        }
        if w.r#type == Type::Area && show.iter().any(|(_, q)| q.over.is_none() && matches!(q.part.family, Family::Percentile(_) | Family::Max | Family::Distinct)) {
            return Err(wrong("an area is stacked, and these don't add up: use a line"));
        }
        if w.log && w.r#type != Type::Line || !w.limit.is_empty() && !over_time {
            return Err(wrong("only a line can have `log`, and only a line or area a `limit`"));
        }
        let mut limits = w.limit.iter().map(|(name, v)| v.as_float().or(v.as_integer().map(|n| n as f64)).map(|n| (name.clone(), n)));
        let limit = limits.next().map(|l| l.ok_or(wrong("a `limit` is a name and a number"))).transpose()?;
        if limits.next().is_some() {
            return Err(wrong("it can have only one `limit`"));
        }
        let units = match &w.unit {
            None => vec![Unit::Plain; show.len()],
            Some(Units::One(unit)) => vec![*unit; show.len()],
            Some(Units::Each(_)) if !matches!(w.r#type, Type::Number | Type::Table) => return Err(wrong("all of it has one `unit`")),
            Some(Units::Each(each)) => {
                if let Some(name) = each.keys().find(|name| !show.iter().any(|(n, _)| n == *name)) {
                    return Err(wrong(&format!("it has a `unit` for \"{name}\", which it doesn't show")));
                }
                show.iter().map(|(name, _)| each.get(name).copied().unwrap_or_default()).collect()
            }
        };
        Ok(Chart { r#type: w.r#type, units, log: w.log, limit, show, title: w.title })
    }
}

impl Project {
    /// The least time that a point of a chart can be of, in seconds: there may be no news in less.
    pub fn least(&self) -> u32 {
        self.read.iter().map(|r| r.every).max().unwrap_or(5)
    }
}

/// All projects, and what's wrong with the files that aren't.
pub fn load(folder: &Path) -> (Projects, Vec<String>) {
    let (mut projects, mut wrong) = (Projects::new(), Vec::new());
    let files = match std::fs::read_dir(folder) {
        Ok(files) => files.flatten().map(|f| f.path()).filter(|p| p.extension().is_some_and(|e| e == "toml")),
        Err(why) => return (projects, vec![format!("{}: {why}", folder.display())]),
    };
    for file in files {
        let name = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        match std::fs::read_to_string(&file).map_err(|e| e.to_string()).and_then(|text| project(&name, &text)) {
            Ok(project) => _ = projects.insert(name, project),
            Err(why) => wrong.push(format!("{name}.toml: {}", why.trim_end())),
        }
    }
    wrong.sort();
    (projects, wrong)
}

fn project(name: &str, text: &str) -> Result<Project, String> {
    if name.is_empty() || name.len() > 40 || !name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') || name == "projects" || name == "healthz" {
        return Err("its name has to be lowercase letters, digits and dashes, and not \"projects\" or \"healthz\"".into());
    }
    let mut project: Project = toml::from_str(text).map_err(|e| e.to_string())?;
    if project.title.is_empty() {
        project.title = name.to_string();
    }
    if project.keep == 0 {
        return Err("`keep` is at least 1 day".into());
    }
    if let Some(wrong) = project.filters.iter().find(|f| !is_field(f)) {
        return Err(format!("`{wrong}` can't be the name of a field"));
    }
    for (i, read) in project.read.iter().enumerate() {
        if !["http://", "https://", "file:///"].iter().any(|start| read.url.starts_with(start)) || !(1..=3600).contains(&read.every) {
            return Err(format!("read \"{}\": it needs a `url` with http://, https:// or file:///, and `every` is 1 to 3600 seconds", read.name));
        }
        if project.read[..i].iter().any(|r| r.name == read.name) {
            return Err(format!("two are called \"{}\" in `read`", read.name));
        }
    }
    Ok(project)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_examples_are_right() {
        let (projects, wrong) = load(Path::new("examples"));
        assert_eq!(wrong, Vec::<String>::new());
        assert!(!projects.is_empty());
    }

    #[test]
    fn what_a_chart_shows_stays_in_order() {
        let text = "[[chart]]\ntitle = \"T\"\ntype = \"line\"\nshow = { Z = \"count\", A = \"max x\" }";
        let names: Vec<_> = project("p", text).unwrap().charts[0].show.iter().map(|(n, _)| n.clone()).collect();
        assert_eq!(names, ["Z", "A"]);
    }

    #[test]
    fn a_broken_file_says_why() {
        for (text, why) in [
            ("colour = 1", "colour"),
            ("[[chart]]\ntitle = \"T\"\ntype = \"pie\"\nshow = \"count\"", "pie"),
            ("[[chart]]\ntitle = \"T\"\ntype = \"line\"\nshow = \"median x\"", "median"),
            ("[[chart]]\ntitle = \"T\"\ntype = \"area\"\nshow = \"p99 x\"", "stacked"),
            ("[[chart]]\ntitle = \"T\"\ntype = \"line\"\nshow = \"top 9 count by x\"", "at most 7"),
            ("[[chart]]\ntitle = \"T\"\ntype = \"table\"\nshow = \"count\"", "same field"),
            ("[[chart]]\ntitle = \"T\"\ntype = \"number\"\nunit = { X = \"bytes\" }\nshow = \"count\"", "doesn't show"),
            ("[[read]]\nname = \"a\"\nurl = \"ftp://x\"", "http"),
        ] {
            let got = project("p", text).err().unwrap();
            assert!(got.contains(why), "{got}");
        }
        assert!(project("No Spaces", "").is_err());
    }
}
