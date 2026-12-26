//! The page, what it shows, and events that are sent.
use crate::Peek;
use crate::config::{Chart, Project, Shown, Type};
use crate::metrics::Fields;
use crate::query::{EVENT, Family, Is, Query, Where, is_field};
use crate::sqlite::Sqlite;
use crate::store::{Ask, Group, SECOND, Store, Time, now};
use crate::tally::Value;
use serde_json::{Value as Json, json};
use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tiny_http::{Header, Method, Request, Response, Server};

const PAGE: &str = include_str!("page.html");
/// The ranges of time to choose from, in seconds. The page has the same.
const SPANS: [i64; 6] = [600, 3600, 21600, 86400, 604_800, 2_592_000];
/// How many points a line has at most.
const POINTS: i64 = 360;
/// How many answers are kept, so that many who look at once cost no more than one.
const KEPT: usize = 32;
const LONGEST_BODY: u64 = 1 << 20;

type Answers = Mutex<HashMap<String, (Instant, Arc<str>)>>;
/// A status, a type and what it says.
type Answer = (u16, &'static str, Arc<str>);

pub fn serve(peek: &Arc<Peek>, port: u16) -> Result<(), String> {
    let server = Arc::new(Server::http(("0.0.0.0", port)).map_err(|e| e.to_string())?);
    let answers = Arc::new(Answers::default());
    for _ in 0..3 {
        let (peek, server, answers) = (peek.clone(), server.clone(), answers.clone());
        let store = Sqlite::open(&peek.db)?;
        std::thread::spawn(move || {
            loop {
                let Ok(mut request) = server.recv() else { continue };
                let (status, kind, body) = answer(&peek, &store, &answers, &mut request);
                let mut response = Response::from_string(&*body).with_status_code(status);
                let headers = [("Content-Type", kind), ("Cache-Control", "no-store"), ("X-Content-Type-Options", "nosniff"), ("Content-Security-Policy", "default-src 'self' 'unsafe-inline'; frame-ancestors 'none'")];
                headers.iter().filter_map(|(name, value)| Header::from_bytes(*name, *value).ok()).for_each(|h| response.add_header(h));
                _ = request.respond(response);
            }
        });
    }
    Ok(())
}

fn answer(peek: &Peek, store: &Sqlite, answers: &Answers, request: &mut Request) -> Answer {
    let plain = |status, text: &str| (status, "text/plain; charset=utf-8", text.into());
    let url = request.url().to_string();
    let (path, asked) = url.split_once('?').unwrap_or((&url, ""));
    let mut path = path.trim_matches('/').split('/');
    let (name, what) = (path.next().unwrap_or_default(), path.next());
    let get = matches!(request.method(), Method::Get | Method::Head);
    match (name, what, peek.projects.get(name)) {
        _ if path.next().is_some() => plain(404, "Not found"),
        ("healthz", None, _) => plain(200, "ok"),
        ("projects", None, _) => {
            let all: Vec<_> = peek.projects.iter().map(|(name, p)| json!([name, p.title])).collect();
            (200, "application/json", json!(all).to_string().into())
        }
        ("", None, _) | (_, None, Some(_)) if get => (200, "text/html; charset=utf-8", PAGE.into()),
        (_, Some("data"), Some(project)) if get => match data(peek, store, answers, name, project, asked) {
            Ok(body) => (200, "application/json", body),
            Err(why) => plain(400, &why),
        },
        (_, Some("events"), Some(project)) if *request.method() == Method::Post => {
            let token = project.token_env.as_ref().and_then(|t| std::env::var(t).ok()).filter(|t| !t.is_empty());
            let sent = request.headers().iter().find(|h| h.field.equiv("Authorization")).and_then(|h| h.value.as_str().strip_prefix("Bearer "));
            if !token.is_some_and(|t| same(&t, sent.unwrap_or_default())) {
                return plain(401, "The token is wrong, or this project takes no events");
            }
            let mut body = Vec::new();
            match request.as_reader().take(LONGEST_BODY + 1).read_to_end(&mut body) {
                Ok(_) if body.len() as u64 > LONGEST_BODY => return plain(413, "That's more than 1 MB"),
                Ok(_) => {}
                Err(_) => return plain(400, "It ended early"),
            }
            match events(&body) {
                Err(why) => plain(400, &why),
                Ok(events) => match peek.add(name, &events) {
                    Ok(()) => plain(200, "ok"),
                    Err(why) => {
                        eprintln!("couldn't save: {why}");
                        plain(500, "Couldn't save it")
                    }
                },
            }
        }
        _ => plain(404, "Not found"),
    }
}

/// Takes as long however much of it is right.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |all, (a, b)| all | (a ^ b)) == 0
}

/// One event as a JSON object, or many in an array.
fn events(body: &[u8]) -> Result<Vec<Fields>, String> {
    let all = match serde_json::from_slice(body).map_err(|e| e.to_string())? {
        Json::Array(all) => all,
        one => vec![one],
    };
    all.into_iter()
        .map(|event| {
            let Json::Object(event) = event else { return Err("an event is an object".to_string()) };
            if event.len() > 100 {
                return Err("an event has at most 100 fields".into());
            }
            let mut fields = vec![(EVENT.to_string(), Value::Number(1.0))];
            for (name, value) in event {
                if !is_field(&name) {
                    return Err(format!("`{name}` can't be the name of a field"));
                }
                let value = match value {
                    Json::Null => continue,
                    Json::Number(n) => Value::Number(n.as_f64().ok_or("a number is too large")?),
                    Json::String(s) => Value::Text(s.chars().take(1000).collect()),
                    Json::Bool(b) => Value::Text(b.to_string()),
                    _ => return Err(format!("{name}: a value is text, a number, true or false")),
                };
                fields.push((name, value));
            }
            Ok(fields)
        })
        .collect()
}

/// `a=b&c=d`, where %20 is a space.
fn parameters(text: &str) -> Vec<(String, String)> {
    let plain = |text: &str| {
        let (mut out, mut bytes) = (Vec::new(), text.bytes());
        while let Some(byte) = bytes.next() {
            out.push(match byte {
                b'+' => b' ',
                b'%' => {
                    let mut digit = || bytes.next().and_then(|b| (b as char).to_digit(16)).unwrap_or(0) as u8;
                    digit() * 16 + digit()
                }
                byte => byte,
            });
        }
        String::from_utf8_lossy(&out).into_owned()
    };
    text.split('&').filter_map(|pair| pair.split_once('=')).map(|(a, b)| (plain(a), plain(b))).collect()
}

/// What time is asked for, in seconds.
#[derive(Clone, Copy, Debug)]
enum Range {
    Last(i64),
    Since(i64),
}

impl Range {
    /// From when to when, of what's kept. It's until now, unless it ends before.
    fn of(self, until: Option<i64>, now: Time, keep: i64) -> Result<(Time, Time), String> {
        let from = match (self, until) {
            (Range::Last(_), Some(_)) => return Err("a `to` needs a `from`".into()),
            (Range::Last(seconds), None) => now - seconds * SECOND,
            (Range::Since(from), _) => from.saturating_mul(SECOND).max(now - keep * 86400 * SECOND),
        };
        let to = until.map_or(now, |to| to.saturating_mul(SECOND).min(now));
        if from < to { Ok((from, to)) } else { Err("There's nothing from that time: it's too long ago, yet to come, or ends before it starts".into()) }
    }
}

fn data(peek: &Peek, store: &Sqlite, answers: &Answers, name: &str, project: &Project, asked: &str) -> Result<Arc<str>, String> {
    let (mut range, mut only) = (Range::Last(3600), Vec::new());
    let mut until = None;
    let whole = |value: &str| value.parse::<i64>().map_err(|_| format!("`{value}` isn't a time in whole seconds since 1970"));
    for (key, value) in parameters(asked) {
        if key == "seconds" {
            range = value.parse().ok().filter(|s| SPANS.contains(s)).map(Range::Last).ok_or(format!("`seconds` is one of {SPANS:?}, or there's a `from`"))?;
        } else if key == "from" {
            range = Range::Since(whole(&value)?);
        } else if key == "to" {
            until = Some(whole(&value)?);
        } else if let Some(field) = key.strip_prefix("where.").filter(|f| project.filters.iter().any(|p| p == f)) {
            only.push(Where { field: field.into(), is: Is::Equal(value) });
        } else {
            return Err(format!("there's no filter `{key}`"));
        }
    }
    let key = format!("{name} {range:?} {until:?} {only:?}");
    let lock = || answers.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((until, body)) = lock().get(&key) && *until > Instant::now() {
        return Ok(body.clone());
    }
    let (from, to) = range.of(until, now(), project.keep.into())?;
    let step = ((to - from) / SECOND / POINTS).max(project.least().into()) * SECOND;
    // Whole steps, so that points stay what they are as time goes on.
    let from = from / step * step;
    let charts: Vec<_> = project.charts.iter().map(|chart| drawn(store, name, project, chart, &only, from, to, step)).collect();
    let mut filters = Vec::new();
    for field in &project.filters {
        let query = Query { by: Some(field.clone()), top: Some(50), ..Query::of(Family::Count, field) };
        let found = store.answer(&Ask { project: name, query: &query, only: &[], among: None, from, to, step: to - from })?;
        let mut values: Vec<_> = found.into_iter().filter_map(|(group, _)| if let Group::Is(value) = group { Some(value) } else { None }).collect();
        values.sort();
        filters.push(json!([field, values]));
    }
    let silent = peek.silent.lock().unwrap_or_else(|e| e.into_inner());
    let silent: Vec<_> = silent.iter().filter(|(p, _)| p == name).map(|(_, read)| read).collect();
    let seconds = |t: Time| t as f64 / SECOND as f64;
    let body: Arc<str> = json!({ "title": project.title, "start": seconds(from), "end": seconds(to), "step": seconds(step), "silent": silent, "filters": filters, "charts": charts }).to_string().into();
    let mut answers = lock();
    if answers.len() >= KEPT {
        answers.retain(|_, (until, _)| *until > Instant::now());
        if answers.len() >= KEPT {
            answers.clear();
        }
    }
    answers.insert(key, (Instant::now() + Duration::from_secs((step / SECOND).clamp(1, 60) as u64), body.clone()));
    Ok(body)
}

/// Its name, or null for the rest.
type Line = (Json, Vec<Option<f64>>);

/// What the page needs to draw a chart: a name and values of each line, or of each row of a table.
#[allow(clippy::too_many_arguments)]
fn drawn(store: &Sqlite, name: &str, project: &Project, chart: &Chart, only: &[Where], from: Time, to: Time, step: Time) -> Json {
    let over_time = chart.r#type.over_time();
    let mut out = json!({ "title": chart.title, "type": chart.r#type, "units": chart.values.iter().map(|v| v.unit).collect::<Vec<_>>(), "scale": chart.scale, "limit": chart.limit });
    let mut lines: Vec<Line> = Vec::new();
    let mut columns = Vec::new();
    for (i, Shown { name: title, query, .. }) in chart.values.iter().enumerate() {
        // What a program last said is of no use once it's gone.
        let stale = !over_time && query.part.family == Family::Latest && !project.read.is_empty();
        let from = if stale { from.max(to - (3 * project.least() as i64).max(30) * SECOND) } else { from };
        let step = if over_time { step } else { to - from };
        // All columns of a table are about what's largest in the first.
        let rows: Vec<String> = lines.iter().filter_map(|(row, _)| row.as_str().map(String::from)).collect();
        let among = (chart.r#type == Type::Table && i > 0).then_some(&rows[..]);
        let found = match store.answer(&Ask { project: name, query, only, among, from, to, step }) {
            Ok(found) => found,
            Err(why) => {
                out["wrong"] = why.into();
                return out;
            }
        };
        columns.push(title);
        for (group, mut values) in found {
            if over_time && query.grows() {
                for (i, value) in values.iter_mut().enumerate() {
                    let length = step.min(to - from - i as Time * step).max(SECOND);
                    *value = value.map(|v| v * (60 * SECOND) as f64 / length as f64);
                }
                out["a_minute"] = true.into();
            }
            let title = match group {
                Group::All => json!(title),
                Group::Is(group) => json!(group),
                Group::Rest => Json::Null,
            };
            let values = values.into_iter().map(|v| v.map(short));
            if chart.r#type == Type::Table {
                let at = lines.iter().position(|(name, _)| *name == title).unwrap_or_else(|| {
                    lines.push((title, Vec::new()));
                    lines.len() - 1
                });
                // The first column may have had no others.
                if i == 0 || !lines[at].1.is_empty() {
                    lines[at].1.extend(values);
                }
            } else {
                lines.push((title, values.collect()));
            }
        }
        lines.retain(|(_, values)| !values.is_empty());
        lines.iter_mut().filter(|_| chart.r#type == Type::Table).for_each(|(_, values)| values.resize(i + 1, None));
    }
    // By name, so that a color stays with what it's of. The rest is last.
    if over_time && chart.values[0].query.by.is_some() {
        lines.sort_by_key(|(name, _)| (name.is_null(), name.to_string()));
    }
    out["columns"] = json!(columns);
    out["lines"] = json!(lines);
    out
}

/// Five digits are more than anyone sees.
fn short(value: f64) -> f64 {
    format!("{value:.4e}").parse().unwrap_or(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_are_objects_of_plain_values() {
        let got = events(br#"[{"path": "/a", "took": 1.5, "new": true, "nothing": null}, {}]"#).unwrap();
        assert_eq!((got.len(), got[0].len(), got[1].len()), (2, 4, 1));
        for wrong in ["", "3", "[1]", r#"{"a b": 1}"#, r#"{"a": {"b": 1}}"#, r#"{"": 1}"#] {
            assert!(events(wrong.as_bytes()).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_range_is_of_what_is_kept_and_has_been() {
        let (day, s) = (86400, SECOND);
        let of = |range: Range, until| range.of(until, 100 * day * s, 30).ok().map(|(from, to)| (from / s, to / s));
        assert_eq!(of(Range::Last(600), None), Some((100 * day - 600, 100 * day)));
        assert_eq!(of(Range::Since(90 * day), None), Some((90 * day, 100 * day)));
        assert_eq!(of(Range::Since(90 * day), Some(91 * day)), Some((90 * day, 91 * day)));
        assert_eq!(of(Range::Since(0), Some(i64::MAX)), Some((70 * day, 100 * day)));
        for (range, until) in [(Range::Since(91 * day), Some(90 * day)), (Range::Since(101 * day), None), (Range::Since(1), Some(2)), (Range::Last(600), Some(99 * day))] {
            assert_eq!(of(range, until), None, "{range:?} {until:?}");
        }
    }

    #[test]
    fn parameters_are_read_as_browsers_write_them() {
        assert_eq!(parameters("where.os=Windows+11%20%C3%A9&x"), [("where.os".to_string(), "Windows 11 é".to_string())]);
    }
}
