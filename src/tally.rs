//! Adds up values to what a family asks for, in little memory however many there are.
use crate::query::{Family, Is, Where};
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Number(f64),
    Text(String),
    /// How many there were of each size.
    Sizes(Vec<(f64, f64)>),
}

impl Value {
    pub fn text(&self) -> Option<String> {
        match self {
            Value::Number(n) => Some(n.to_string()),
            Value::Text(t) => Some(t.clone()),
            Value::Sizes(_) => None,
        }
    }
}

/// Sizes this close count as one, so a percentile can be 2% off.
const CLOSE: f64 = 1.04;
/// Up to this many different values are counted exactly. More are estimated, to about 6%.
const EXACT: usize = 256;

#[derive(Clone, Debug)]
pub enum Tally {
    Count(Option<f64>),
    Sum(Option<f64>),
    Average(f64, f64),
    Max(Option<f64>),
    Latest(Option<f64>),
    /// The lowest hashes: how close they are together tells how many there are.
    Distinct(BTreeSet<u64>),
    Percentile(f64, BTreeMap<i32, f64>),
}

impl Tally {
    pub fn new(family: Family) -> Tally {
        match family {
            Family::Count => Tally::Count(None),
            Family::Sum => Tally::Sum(None),
            Family::Average => Tally::Average(0.0, 0.0),
            Family::Max => Tally::Max(None),
            Family::Latest => Tally::Latest(None),
            Family::Distinct => Tally::Distinct(BTreeSet::new()),
            Family::P50 => Tally::Percentile(50.0, BTreeMap::new()),
            Family::P90 => Tally::Percentile(90.0, BTreeMap::new()),
            Family::P95 => Tally::Percentile(95.0, BTreeMap::new()),
            Family::P99 => Tally::Percentile(99.0, BTreeMap::new()),
            Family::P999 => Tally::Percentile(99.9, BTreeMap::new()),
        }
    }

    pub fn add(&mut self, value: &Value) {
        match (self, value) {
            (Tally::Count(count), _) => *count = Some(count.unwrap_or(0.0) + 1.0),
            (Tally::Sum(sum), Value::Number(n)) => *sum = Some(sum.unwrap_or(0.0) + n),
            (Tally::Average(sum, count), Value::Number(n)) => (*sum, *count) = (*sum + n, *count + 1.0),
            (Tally::Max(max), Value::Number(n)) => *max = Some(max.map_or(*n, |m| m.max(*n))),
            (Tally::Max(max), Value::Sizes(sizes)) => {
                for (size, _) in sizes {
                    *max = Some(max.map_or(*size, |m| m.max(*size)));
                }
            }
            (Tally::Latest(latest), Value::Number(n)) => *latest = Some(*n),
            (Tally::Distinct(lowest), value) => {
                let Some(text) = value.text() else { return };
                let mut hasher = DefaultHasher::new();
                text.hash(&mut hasher);
                lowest.insert(hasher.finish());
                if lowest.len() > EXACT {
                    lowest.pop_last();
                }
            }
            (Tally::Percentile(_, sizes), Value::Number(n)) => *sizes.entry(close_to(*n)).or_default() += 1.0,
            (Tally::Percentile(_, sizes), Value::Sizes(more)) => {
                for (size, count) in more {
                    *sizes.entry(close_to(*size)).or_default() += count;
                }
            }
            _ => {}
        }
    }

    pub fn value(&self) -> Option<f64> {
        match self {
            Tally::Count(value) | Tally::Sum(value) | Tally::Max(value) | Tally::Latest(value) => *value,
            Tally::Average(sum, count) => (*count > 0.0).then(|| sum / count),
            Tally::Distinct(lowest) if lowest.is_empty() => None,
            Tally::Distinct(lowest) if lowest.len() < EXACT => Some(lowest.len() as f64),
            Tally::Distinct(lowest) => Some(((EXACT - 1) as f64 / (*lowest.last()? as f64 / u64::MAX as f64)).round()),
            Tally::Percentile(p, sizes) => {
                let mut left = p / 100.0 * sizes.values().sum::<f64>();
                for (size, count) in sizes {
                    left -= count;
                    if left <= 1e-9 {
                        return Some(if *size == ZERO { 0.0 } else { CLOSE.powi(*size) });
                    }
                }
                None
            }
        }
    }
}

const ZERO: i32 = i32::MIN;

/// Nothing below 0 has a size.
fn close_to(size: f64) -> i32 {
    if size > 0.0 { (size.ln() / CLOSE.ln()).round() as i32 } else { ZERO }
}

/// Whether it's as asked.
pub fn fits(only: &Where, value: &Value) -> bool {
    let Some(text) = value.text() else { return false };
    let number = text.parse::<f64>().ok();
    let same = |to: &String| text == *to || number.is_some_and(|n| to.parse() == Ok(n));
    match &only.is {
        Is::Equal(to) => same(to),
        Is::Not(to) => !same(to),
        Is::Less(than) => number.is_some_and(|n| n < *than),
        Is::More(than) => number.is_some_and(|n| n > *than),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(family: Family, values: &[Value]) -> Option<f64> {
        let mut tally = Tally::new(family);
        values.iter().for_each(|v| tally.add(v));
        tally.value()
    }

    #[test]
    fn each_family_adds_up() {
        let values: Vec<_> = (1..=100).map(|n| Value::Number(n as f64)).collect();
        for (query, right) in [(Family::Count, 100.0), (Family::Sum, 5050.0), (Family::Average, 50.5), (Family::Max, 100.0), (Family::Latest, 100.0), (Family::Distinct, 100.0)] {
            assert_eq!(answer(query, &values), Some(right), "{query:?}");
            assert_eq!(answer(query, &[]), None, "{query:?} of nothing");
        }
        for (query, right) in [(Family::P50, 50.0), (Family::P99, 99.0), (Family::P999, 100.0)] {
            let got = answer(query, &values).unwrap();
            assert!((got / right - 1.0).abs() < 0.021, "{query:?}: {got}");
        }
    }

    #[test]
    fn sizes_count_as_often_as_they_were() {
        let sizes = [Value::Sizes(vec![(0.001, 98.0), (0.5, 1.0)]), Value::Sizes(vec![(8.0, 1.0)])];
        assert!((answer(Family::P50, &sizes).unwrap() / 0.001 - 1.0).abs() < 0.021);
        assert!((answer(Family::P99, &sizes).unwrap() / 0.5 - 1.0).abs() < 0.021);
        assert_eq!(answer(Family::Max, &sizes), Some(8.0));
    }

    #[test]
    fn many_different_values_are_about_right() {
        let values: Vec<_> = (0..50_000).map(|n| Value::Text(format!("user {n}"))).collect();
        let got = answer(Family::Distinct, &values).unwrap();
        assert!((got / 50_000.0 - 1.0).abs() < 0.2, "{got}");
    }

    #[test]
    fn numbers_compare_as_numbers() {
        let fits = |is, value: Value| fits(&Where { field: "x".into(), is }, &value);
        assert!(fits(Is::More(9.0), Value::Text("10".into())) && !fits(Is::More(9.0), Value::Text("many".into())));
        assert!(fits(Is::Equal("200".into()), Value::Text("200.0".into())));
        assert!(fits(Is::Not("android".into()), Value::Text("ios".into())));
    }
}
