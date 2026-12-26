//! Where events are kept, and what a chart asks of them.
use crate::metrics::Fields;
use crate::query::{Query, Where};
use crate::tally::Value;

/// Microseconds since 1970.
pub type Time = i64;
pub const SECOND: Time = 1_000_000;

pub fn now() -> Time {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_micros() as Time)
}

/// What every program that's heard has: where there's one of these, that there's nothing else means 0.
pub const HEARD: &str = " heard";

pub struct Ask<'a> {
    pub project: &'a str,
    pub query: &'a Query,
    /// What the whole page is narrowed down to.
    pub only: &'a [Where],
    /// Which groups, if it isn't the largest: the rest is all others.
    pub among: Option<&'a [String]>,
    pub from: Time,
    pub to: Time,
    /// There's a value for each of these.
    pub step: Time,
}

impl Ask<'_> {
    pub fn steps(&self) -> usize {
        ((self.to - self.from + self.step - 1) / self.step).max(1) as usize
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Group {
    All,
    Is(String),
    Rest,
}

pub type Lines = Vec<(Group, Vec<Option<f64>>)>;

/// To use another database, have it do this, and add it to the test below: the same events in, the same numbers out.
pub trait Store {
    fn add(&mut self, project: &str, at: Time, events: &[Fields]) -> Result<(), String>;
    /// The groups with the most come first, and the rest last.
    fn answer(&self, ask: &Ask) -> Result<Lines, String>;
    fn forget(&mut self, project: &str, before: Time) -> Result<(), String>;
}

pub fn heard() -> Fields {
    vec![(HEARD.into(), Value::Number(1.0))]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::{EVENT, Family, Is, Part};
    use crate::sqlite::Sqlite;

    fn event(path: &str, os: &str, took: f64) -> Fields {
        vec![(String::new(), Value::Number(1.0)), ("path".into(), Value::Text(path.into())), ("os".into(), Value::Text(os.into())), ("took".into(), Value::Number(took))]
    }

    fn ask(store: &dyn Store, query: &Query, only: &[Where], step: Time) -> Lines {
        store.answer(&Ask { project: "p", query, only, among: None, from: 0, to: 30 * SECOND, step: step * SECOND }).unwrap()
    }

    fn by_path(query: Query) -> Query {
        Query { by: Some("path".into()), ..query }
    }

    fn one(name: &str, values: &[Option<f64>]) -> (Group, Vec<Option<f64>>) {
        (match name { "" => Group::All, "rest" => Group::Rest, _ => Group::Is(name.into()) }, values.to_vec())
    }

    /// Heard for 20 s of 30: three events in the first ten, none in the next.
    fn same_numbers_out(store: &mut dyn Store) {
        store.add("p", SECOND, &[event("/a", "mac", 1.0), event("/a", "linux", 3.0), event("/b", "mac", 8.0), heard()]).unwrap();
        store.add("p", 12 * SECOND, &[heard()]).unwrap();
        store.add("other", SECOND, &[event("/a", "mac", 100.0)]).unwrap();

        let only = |field: &str, is| Where { field: field.into(), is };
        let mac = only("os", Is::Equal("mac".into()));
        let count = Query::of(Family::Count, EVENT).part;
        let slow = Part { only: vec![only("took", Is::More(2.0))], ..count.clone() };
        assert_eq!(ask(store, &Query::of(Family::Count, EVENT), &[], 10), [one("", &[Some(3.0), Some(0.0), None])]);
        assert_eq!(ask(store, &Query::of(Family::Average, "took"), &[], 10), [one("", &[Some(4.0), None, None])]);
        assert_eq!(ask(store, &by_path(Query::of(Family::Sum, "took")), &[], 10), [one("/b", &[Some(8.0), Some(0.0), None]), one("/a", &[Some(4.0), Some(0.0), None])]);
        assert_eq!(ask(store, &Query { top: Some(1), ..by_path(Query::of(Family::Max, "took")) }, &[], 30), [one("/b", &[Some(8.0)]), one("rest", &[Some(3.0)])]);
        assert_eq!(ask(store, &Query { over: Some(count.clone()), only: vec![mac.clone()], ..Query::of(Family::Sum, "took") }, &[], 30), [one("", &[Some(4.5)])]);
        assert_eq!(ask(store, &by_path(Query { part: slow, over: Some(count), ..Query::of(Family::Count, EVENT) }), &[], 30), [one("/b", &[Some(1.0)]), one("/a", &[Some(0.5)])]);
        assert_eq!(ask(store, &Query { only: vec![only("took", Is::Less(5.0))], ..Query::of(Family::Distinct, "path") }, &[mac], 30), [one("", &[Some(1.0)])]);
        assert_eq!(ask(store, &Query::of(Family::Count, "nothing"), &[], 30), [one("", &[None])]);

        let (query, among) = (by_path(Query::of(Family::Count, EVENT)), ["/b".to_string(), "/c".to_string()]);
        let asked = Ask { project: "p", query: &query, only: &[], among: Some(&among), from: 0, to: 30 * SECOND, step: 30 * SECOND };
        assert_eq!(store.answer(&asked).unwrap(), [one("/b", &[Some(1.0)]), one("/c", &[Some(0.0)]), one("rest", &[Some(2.0)])]);

        store.forget("p", 10 * SECOND).unwrap();
        assert_eq!(ask(store, &Query::of(Family::Count, EVENT), &[], 30), [one("", &[Some(0.0)])]);
    }

    #[test]
    fn sqlite_gives_the_same_numbers() {
        same_numbers_out(&mut Sqlite::open(":memory:").unwrap());
    }

    #[test]
    fn a_field_with_many_values_costs_no_more() {
        let mut store = Sqlite::open(":memory:").unwrap();
        for i in 0..200 {
            let events: Vec<_> = (0..100).map(|n| event(&if n < 10 { "/often".into() } else { format!("/{i}-{n}") }, "mac", 1.0)).collect();
            store.add("p", SECOND + i, &events).unwrap();
        }
        assert_eq!(ask(&store, &Query { top: Some(1), ..by_path(Query::of(Family::Count, EVENT)) }, &[], 30), [one("/often", &[Some(2000.0)]), one("rest", &[Some(18000.0)])]);
    }
}
