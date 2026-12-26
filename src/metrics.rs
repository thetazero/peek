//! What a program's `/metrics` says, as events: each holds what's new since the last time it was read. Labels are fields
//! like any other, so there's an event for each set of labels.
use crate::tally::Value;
use std::collections::{BTreeMap, HashMap};

pub type Fields = Vec<(String, Value)>;
type Labels = Vec<(String, String)>;

/// What counts were the last time, by their labels and name.
#[derive(Default)]
pub struct Before(Option<HashMap<String, f64>>);

/// The most lines that are read.
const MOST: usize = 20_000;

pub fn read(text: &str, before: &mut Before) -> Vec<Fields> {
    let mut kinds: HashMap<&str, &str> = HashMap::new();
    let mut now = HashMap::new();
    let mut events: BTreeMap<Labels, Fields> = BTreeMap::new();
    // What's in each bucket, or in one for less.
    let mut buckets: BTreeMap<(Labels, &str), Vec<(f64, f64)>> = BTreeMap::new();
    // Without a last time, there's no telling what's new.
    let old = before.0.take();
    for line in text.lines().take(MOST) {
        if let Some(kind) = line.strip_prefix("# TYPE ") {
            kinds.extend(kind.split_once(' '));
            continue;
        }
        let Some((name, mut labels, value)) = sample(line) else { continue };
        let histogram = |end| name.strip_suffix(end).filter(|n| kinds.get(n).is_some_and(|k| *k == "histogram"));
        if let Some(of) = histogram("_bucket") {
            let Some(at) = labels.iter().position(|(l, _)| l == "le") else { continue };
            let most = labels.remove(at).1.replace("+Inf", "inf").parse().unwrap_or(f64::INFINITY);
            buckets.entry((labels, of)).or_default().push((most, value));
            continue;
        }
        let counts = match kinds.get(name) {
            Some(kind) => *kind == "counter",
            None => name.ends_with("_total") || histogram("_sum").is_some() || histogram("_count").is_some(),
        };
        let fields = events.entry(labels.clone()).or_default();
        if !counts {
            fields.push((name.to_string(), Value::Number(value)));
        } else if let Some(new) = new_of(&old, &mut now, format!("{labels:?}{name}"), value) {
            // Of the many labels, most have nothing new.
            if new != 0.0 || labels.is_empty() {
                fields.push((name.to_string(), Value::Number(new)));
            }
        }
    }
    for ((labels, name), mut each) in buckets {
        each.sort_by(|a, b| a.0.total_cmp(&b.0));
        let largest = each.iter().rev().map(|b| b.0).find(|m| m.is_finite()).unwrap_or(0.0);
        let (mut below, mut sizes) = (0.0, Vec::new());
        for (most, count) in each {
            let new = new_of(&old, &mut now, format!("{labels:?}{name} {most}"), count - below);
            below = count;
            if let Some(new) = new.filter(|n| *n > 0.0) {
                sizes.push((most.min(largest), new));
            }
        }
        if !sizes.is_empty() {
            events.entry(labels).or_default().push((name.to_string(), Value::Sizes(sizes)));
        }
    }
    before.0 = Some(now);
    let with_labels = |(labels, fields): (Labels, Fields)| labels.into_iter().map(|(l, v)| (l, Value::Text(v))).chain(fields).collect();
    events.into_iter().filter(|(_, fields)| !fields.is_empty()).map(with_labels).collect()
}

/// A count starts over when its program does, and then all of it is new.
fn new_of(old: &Option<HashMap<String, f64>>, now: &mut HashMap<String, f64>, key: String, value: f64) -> Option<f64> {
    let new = old.as_ref().map(|old| match old.get(&key) {
        Some(old) if value >= *old => value - old,
        _ => value,
    });
    now.insert(key, value);
    new
}

/// `name{label="value",...} value`, maybe with a time, which is ignored.
fn sample(line: &str) -> Option<(&str, Labels, f64)> {
    let end = line.find(['{', ' '])?;
    let (name, mut rest) = line.split_at(end);
    let mut labels = Vec::new();
    if let Some(inside) = rest.strip_prefix('{') {
        rest = inside.trim_start();
        while !rest.starts_with('}') {
            let (label, after) = rest.split_once("=\"")?;
            let (mut value, mut chars) = (String::new(), after.char_indices());
            let end = loop {
                match chars.next()? {
                    (_, '\\') => value.push(match chars.next()?.1 { 'n' => '\n', c => c }),
                    (at, '"') => break at,
                    (_, c) => value.push(c),
                }
            };
            labels.push((label.trim().to_string(), value));
            rest = after[end + 1..].trim_start_matches([',', ' ']);
        }
        rest = &rest[1..];
    }
    labels.sort();
    let value = rest.split_whitespace().next()?.parse::<f64>().ok().filter(|v| v.is_finite())?;
    (!name.is_empty()).then_some((name, labels, value))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn number(event: &Fields, name: &str) -> Option<f64> {
        event.iter().find(|(n, _)| n == name).and_then(|(_, v)| if let Value::Number(n) = v { Some(*n) } else { None })
    }

    #[test]
    fn counts_say_what_is_new_and_start_over_with_their_program() {
        let mut before = Before::default();
        let text = |n: u32| format!("# TYPE hits counter\nhits {n}\n# TYPE heat gauge\nheat 7\n");
        let mut hits = |n| { let e = read(&text(n), &mut before); (number(&e[0], "hits"), number(&e[0], "heat")) };
        assert_eq!(hits(100), (None, Some(7.0)));
        assert_eq!(hits(103), (Some(3.0), Some(7.0)));
        assert_eq!(hits(2), (Some(2.0), Some(7.0)));
    }

    #[test]
    fn a_histogram_says_how_many_there_were_of_each_size() {
        let mut before = Before::default();
        let text = |a, b, c| format!("# TYPE took histogram\ntook_bucket{{le=\"0.1\"}} {a}\ntook_bucket{{le=\"1\"}} {b}\ntook_bucket{{le=\"+Inf\"}} {c}\ntook_sum 9\ntook_count {c}\n");
        read(&text(1, 1, 1), &mut before);
        let events = read(&text(3, 3, 4), &mut before);
        assert_eq!(events[0].iter().find(|(n, _)| n == "took").unwrap().1, Value::Sizes(vec![(0.1, 2.0), (1.0, 1.0)]));
        assert_eq!(number(&events[0], "took_count"), Some(3.0));
    }

    #[test]
    fn each_set_of_labels_with_news_is_an_event() {
        let mut before = Before::default();
        let text = |a, b| format!("hits_total{{path=\"/a\\\"b\",code=\"200\"}} {a}\nhits_total{{path=\"/c\"}} {b} 1700000000\n");
        read(&text(1, 1), &mut before);
        let events = read(&text(6, 1), &mut before);
        assert_eq!(events.len(), 1);
        assert!(events[0].contains(&("path".into(), Value::Text("/a\"b".into()))));
        assert_eq!(number(&events[0], "hits_total"), Some(5.0));
        for broken in ["", "x", "x{", "x{a=\"b", "x{a} 1", "x{a=\"b\"}", "{} 1", "x NaN"] {
            assert!(sample(broken).is_none(), "{broken}");
        }
    }
}
