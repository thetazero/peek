//! The folder of files that say what to read and what to show: one for each project.
use crate::query::{EVENT, Family, Is, Part, Query, Where, is_field};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;

pub type Projects = BTreeMap<String, Project>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    #[serde(default)]
    pub title: String,
    /// It's the one that `/` shows. If none is, that's the first by name.
    #[serde(default)]
    pub home: bool,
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

#[derive(Clone, Copy, Default, Deserialize, serde::Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Scale {
    #[default]
    Linear,
    Log,
}

#[derive(Deserialize)]
#[serde(untagged, expecting = "expected text, a number, true or false")]
enum Plain {
    Bool(bool),
    Number(f64),
    Text(String),
}

impl Plain {
    fn text(self) -> String {
        match self {
            Plain::Bool(b) => b.to_string(),
            Plain::Number(n) => n.to_string(),
            Plain::Text(t) => t,
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged, expecting = "expected a value, or a table of `not`, `gt` and `lt`, where the last two are numbers")]
enum Condition {
    Is(Plain),
    Compared(Compared),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Compared {
    not: Option<Plain>,
    gt: Option<f64>,
    lt: Option<f64>,
}

type Conditions = BTreeMap<String, Condition>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct One {
    agg: Family,
    field: Option<String>,
    #[serde(default)]
    r#where: Conditions,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Named {
    name: String,
    unit: Option<Unit>,
    agg: Family,
    field: Option<String>,
    #[serde(default)]
    r#where: Conditions,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    title: String,
    r#type: Type,
    #[serde(default)]
    unit: Unit,
    #[serde(default)]
    scale: Scale,
    limit: Option<f64>,
    value: Option<One>,
    #[serde(default)]
    values: Vec<Named>,
    /// These are for all values.
    per: Option<One>,
    by: Option<String>,
    top: Option<usize>,
    #[serde(default)]
    r#where: Conditions,
}

#[derive(Deserialize)]
#[serde(try_from = "Written")]
pub struct Chart {
    pub title: String,
    pub r#type: Type,
    pub scale: Scale,
    pub limit: Option<f64>,
    pub values: Vec<Shown>,
}

/// One of the things that a chart shows.
pub struct Shown {
    pub name: String,
    pub unit: Unit,
    pub query: Query,
}

fn field(name: String) -> Result<String, String> {
    if is_field(&name) { Ok(name) } else { Err(format!("`{name}` can't be the name of a field")) }
}

fn wheres(all: Conditions) -> Result<Vec<Where>, String> {
    let mut only = Vec::new();
    for (name, condition) in all {
        let name = field(name)?;
        let is: Vec<Is> = match condition {
            Condition::Is(value) => vec![Is::Equal(value.text())],
            Condition::Compared(c) => [c.not.map(|v| Is::Not(v.text())), c.gt.map(Is::More), c.lt.map(Is::Less)].into_iter().flatten().collect(),
        };
        if is.is_empty() {
            return Err(format!("what should `{name}` be compared to?"));
        }
        only.extend(is.into_iter().map(|is| Where { field: name.clone(), is }));
    }
    Ok(only)
}

fn part(one: One) -> Result<Part, String> {
    let field = match one.field {
        Some(name) => field(name)?,
        None if one.agg == Family::Count => EVENT.into(),
        None => return Err("only `count` can be without a `field`".into()),
    };
    Ok(Part { family: one.agg, field, only: wheres(one.r#where)? })
}

/// The most that `top` can be, and what it is if not said: fewer over time, where many are hard to tell apart.
const MOST: usize = 50;
const USUAL: usize = 20;
const USUAL_OVER_TIME: usize = 7;

impl Type {
    pub fn over_time(self) -> bool {
        matches!(self, Type::Line | Type::Area)
    }
}

impl TryFrom<Written> for Chart {
    type Error = String;

    fn try_from(w: Written) -> Result<Chart, String> {
        let title = w.title.clone();
        chart(w).map_err(|why| format!("chart \"{title}\": {why}"))
    }
}

fn chart(w: Written) -> Result<Chart, String> {
    let written = match (w.value, w.values) {
        (Some(one), all) if all.is_empty() => vec![(w.title.clone(), w.unit, one)],
        (None, all) if !all.is_empty() => {
            all.into_iter().map(|v| (v.name, v.unit.unwrap_or(w.unit), One { agg: v.agg, field: v.field, r#where: v.r#where })).collect()
        }
        _ => return Err("it has one `value`, or a list of `values`".into()),
    };
    let over_time = w.r#type.over_time();
    let grouped = w.by.is_some();
    match w.r#type {
        Type::Table if !grouped => return Err("a table needs a `by`".into()),
        Type::Number if grouped => return Err("a number can't have a `by`".into()),
        Type::Line | Type::Area | Type::Bar if grouped && written.len() > 1 => return Err("with a `by`, it can have only one `value`".into()),
        _ => {}
    }
    if w.top.is_some_and(|top| !grouped || !(1..=MOST).contains(&top)) {
        return Err(format!("`top` needs a `by`, and is 1 to {MOST}"));
    }
    if w.scale == Scale::Log && w.r#type != Type::Line || w.limit.is_some() && !over_time {
        return Err("only a line can have a `log` scale, and only a line or area a `limit`".into());
    }
    let (over, by, only) = (w.per.map(part).transpose()?, w.by.map(field).transpose()?, wheres(w.r#where)?);
    let top = grouped.then(|| w.top.unwrap_or(if over_time { USUAL_OVER_TIME } else { USUAL }));
    let mut values: Vec<Shown> = Vec::new();
    for (name, unit, one) in written {
        if values.iter().any(|v| v.name == name) {
            return Err(format!("two values are called \"{name}\""));
        }
        if !matches!(w.r#type, Type::Number | Type::Table) && unit != w.unit {
            return Err("all of it has one `unit`".into());
        }
        if w.r#type == Type::Area && over.is_none() && !matches!(one.agg, Family::Count | Family::Sum | Family::Average | Family::Latest | Family::Distinct) {
            return Err("an area is stacked, and these don't add up: use a line".into());
        }
        let part = part(one).map_err(|why| format!("\"{name}\": {why}"))?;
        values.push(Shown { name, unit, query: Query { part, over: over.clone(), by: by.clone(), top, only: only.clone() } });
    }
    Ok(Chart { title: w.title, r#type: w.r#type, scale: w.scale, limit: w.limit, values })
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
    let homes: Vec<_> = projects.iter().filter(|(_, p)| p.home).map(|(name, _)| format!("{name}.toml")).collect();
    if homes.len() > 1 {
        wrong.push(format!("{}: only one can be `home`", homes.join(", ")));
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

    fn chart(text: &str) -> Result<Chart, String> {
        project("p", &format!("[[chart]]\ntitle = \"T\"\n{text}")).map(|mut p| p.charts.remove(0))
    }

    #[test]
    fn a_query_is_as_it_is_written() {
        let chart = chart(
            r#"
            type = "line"
            value = { agg = "p99.9", field = "took", where = { status = { gt = 199, lt = 300 } } }
            per = { agg = "count" }
            by = "path"
            top = 5
            where = { os = "Windows 11", new = true, country = { not = "NZ" } }"#,
        )
        .unwrap();
        let only = |field: &str, is| Where { field: field.into(), is };
        let part = Part { family: Family::P999, field: "took".into(), only: vec![only("status", Is::More(199.0)), only("status", Is::Less(300.0))] };
        let over = Some(Part { family: Family::Count, field: EVENT.into(), only: vec![] });
        let all = vec![only("country", Is::Not("NZ".into())), only("new", Is::Equal("true".into())), only("os", Is::Equal("Windows 11".into()))];
        assert_eq!(chart.values[0].query, Query { part, over, by: Some("path".into()), top: Some(5), only: all });
    }

    #[test]
    fn values_stay_in_order_with_their_units() {
        let chart = chart("type = \"number\"\nunit = \"bytes\"\nvalues = [{ name = \"Z\", agg = \"count\" }, { name = \"A\", agg = \"max\", field = \"x\", unit = \"seconds\" }]").unwrap();
        let got: Vec<_> = chart.values.iter().map(|v| (v.name.as_str(), v.unit)).collect();
        assert!(got == [("Z", Unit::Bytes), ("A", Unit::Seconds)]);
    }

    #[test]
    fn there_can_be_more_lines_than_colors() {
        let values: Vec<_> = (0..20).map(|i| format!("{{ name = \"{i}\", agg = \"sum\", field = \"x{i}\" }}")).collect();
        assert_eq!(chart(&format!("type = \"area\"\nvalues = [{}]", values.join(","))).unwrap().values.len(), 20);
        assert!(chart("type = \"area\"\nvalues = []").is_err());
        let top = |top: &str| chart(&format!("type = \"line\"\nby = \"x\"\n{top}\nvalue = {{ agg = \"count\" }}")).unwrap().values[0].query.top;
        assert_eq!((top("top = 50"), top("")), (Some(50), Some(7)));
    }

    #[test]
    fn how_many_of_each_group_there_are_can_be_stacked() {
        assert!(chart("type = \"area\"\nby = \"version\"\nvalue = { agg = \"distinct\", field = \"pod\" }").is_ok());
    }

    #[test]
    fn a_broken_chart_says_why() {
        for (text, why) in [
            ("type = \"pie\"", "pie"),
            ("type = \"line\"", "one `value`"),
            ("type = \"line\"\nvalue = \"count\"", "expected struct"),
            ("type = \"line\"\nvalue = { agg = \"median\", field = \"x\" }", "median"),
            ("type = \"line\"\nvalue = { agg = \"sum\" }", "without a `field`"),
            ("type = \"line\"\nvalue = { agg = \"sum\", field = \"a b\" }", "a b"),
            ("type = \"line\"\nvalue = { agg = \"count\", were = {} }", "were"),
            ("type = \"line\"\nvalue = { agg = \"count\", where = { x = {} } }", "compared"),
            ("type = \"line\"\nvalue = { agg = \"count\", where = { x = { gt = \"a\" } } }", "are numbers"),
            ("type = \"area\"\nvalue = { agg = \"p99\", field = \"x\" }", "stacked"),
            ("type = \"line\"\nby = \"x\"\ntop = 51\nvalue = { agg = \"count\" }", "1 to 50"),
            ("type = \"line\"\ntop = 5\nvalue = { agg = \"count\" }", "needs a `by`"),
            ("type = \"table\"\nvalue = { agg = \"count\" }", "needs a `by`"),
            ("type = \"bar\"\nscale = \"log\"\nvalue = { agg = \"count\" }", "`log`"),
            ("type = \"number\"\nvalues = [{ name = \"A\", agg = \"count\" }, { name = \"A\", agg = \"count\" }]", "called \"A\""),
        ] {
            let got = chart(text).err().unwrap_or_default();
            assert!(got.contains(why), "{text}: {got}");
        }
    }

    #[test]
    fn only_one_can_be_home() {
        let folder = std::env::temp_dir().join(format!("peek-home-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        for (name, text) in [("a", ""), ("b", "home = true")] {
            std::fs::write(folder.join(format!("{name}.toml")), text).unwrap();
        }
        let (projects, wrong) = load(&folder);
        assert_eq!((projects["a"].home, projects["b"].home, wrong.len()), (false, true, 0));
        std::fs::write(folder.join("c.toml"), "home = true").unwrap();
        assert_eq!(load(&folder).1, ["b.toml, c.toml: only one can be `home`"]);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_broken_file_says_why() {
        for (text, why) in [("colour = 1", "colour"), ("[[read]]\nname = \"a\"\nurl = \"ftp://x\"", "http"), ("filters = [\"a b\"]", "a b")] {
            let got = project("p", text).err().unwrap();
            assert!(got.contains(why), "{got}");
        }
        assert!(project("No Spaces", "").is_err());
    }
}
