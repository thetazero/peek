//! Events in SQLite, by column: all values of a field lie next to each other, by time. So a chart reads only the fields
//! that it's about, and it makes no difference how many others there are, or how many values they have.
use crate::metrics::Fields;
use crate::query::{Part, Where};
use crate::store::{Ask, Group, HEARD, Lines, Store, Time};
use crate::tally::{Tally, Value, fits};
use rusqlite::types::{ToSqlOutput, ValueRef};
use rusqlite::{Connection, OptionalExtension, Rows, ToSql, params};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// No chart may keep the machine busy for longer.
const LONGEST: Duration = Duration::from_secs(5);
/// How many groups are kept in mind while looking for the largest.
const GROUPS: usize = 5000;

pub struct Sqlite {
    db: Connection,
    /// No two events have the same time: that's how it's known which values are of one event.
    last: Time,
}

impl Sqlite {
    pub fn open(path: &str) -> Result<Sqlite, String> {
        let db = Connection::open(path).map_err(text)?;
        db.busy_timeout(Duration::from_secs(10)).map_err(text)?;
        db.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA cache_size = -1000;
             CREATE TABLE IF NOT EXISTS fields (id INTEGER PRIMARY KEY, project TEXT, name TEXT, UNIQUE (project, name));
             CREATE TABLE IF NOT EXISTS cells (field INTEGER, at INTEGER, value, PRIMARY KEY (field, at)) WITHOUT ROWID;",
        )
        .map_err(text)?;
        Ok(Sqlite { db, last: 0 })
    }

    fn field(&self, project: &str, name: &str) -> Result<Option<i64>, String> {
        let mut find = self.db.prepare_cached("SELECT id FROM fields WHERE project = ? AND name = ?").map_err(text)?;
        find.query_row([project, name], |row| row.get(0)).optional().map_err(text)
    }

    /// Goes through all events that have the part's field, and are as asked, with their group. False if none ever had it.
    fn each(&self, ask: &Ask, part: &Part, until: Instant, mut each: impl FnMut(Time, Option<&str>, &Value)) -> Result<bool, String> {
        let only: Vec<&Where> = ask.query.only.iter().chain(ask.only).chain(&part.only).collect();
        let names = [&part.field].into_iter().chain(&ask.query.by).chain(only.iter().map(|w| &w.field));
        let Some(fields) = names.map(|n| self.field(ask.project, n)).collect::<Result<Option<Vec<_>>, _>>()? else { return Ok(false) };
        let read = "SELECT at, value FROM cells WHERE field = ? AND at >= ? AND at < ? ORDER BY at";
        let mut reads = fields.iter().map(|_| self.db.prepare(read)).collect::<Result<Vec<_>, _>>().map_err(text)?;
        let rows = reads.iter_mut().zip(&fields).map(|(r, f)| r.query([*f, ask.from, ask.to]));
        let mut columns = rows.map(|rows| Ok(Column { rows: rows?, at: Time::MIN, value: Value::Number(0.0) })).collect::<Result<Vec<_>, _>>().map_err(text)?;
        let (first, others) = columns.split_first_mut().ok_or("no fields")?;
        let mut count = 0u32;
        'events: while first.next()? {
            count += 1;
            if count.is_multiple_of(4096) && Instant::now() > until {
                return Err("it took too long: ask for less time".into());
            }
            for other in others.iter_mut() {
                while other.at < first.at {
                    if !other.next()? {
                        break 'events;
                    }
                }
                if other.at > first.at {
                    continue 'events;
                }
            }
            let (by, filters) = others.split_at(ask.query.by.iter().len());
            if only.iter().zip(filters).all(|(only, column)| fits(only, &column.value)) {
                each(first.at, by.first().and_then(|b| b.value.text()).as_deref(), &first.value);
            }
        }
        Ok(true)
    }

    /// The groups with the most, and whether there are others.
    fn largest(&self, ask: &Ask, most: usize, until: Instant) -> Result<(Vec<String>, bool), String> {
        let query = ask.query;
        let new = || (0u64, Tally::new(query.part.family), query.over.as_ref().map(|o| Tally::new(o.family)));
        let mut groups: HashMap<String, Seen> = HashMap::new();
        let mut others = false;
        self.each(ask, &query.part, until, |_, group, value| {
            let Some(group) = group else { return };
            if !groups.contains_key(group) {
                if groups.len() >= GROUPS {
                    // Those seen least so far are the least likely to be among the largest.
                    let mut seen: Vec<u64> = groups.values().map(|(seen, ..)| *seen).collect();
                    let half = *seen.select_nth_unstable(GROUPS / 2).1;
                    groups.retain(|_, (seen, ..)| *seen > half);
                    others = true;
                }
                groups.insert(group.to_string(), new());
            }
            if let Some((seen, tally, _)) = groups.get_mut(group) {
                *seen += 1;
                tally.add(value);
            }
        })?;
        if let Some(over) = &query.over {
            self.each(ask, over, until, |_, group, value| {
                if let Some((.., Some(tally))) = group.and_then(|g| groups.get_mut(g)) {
                    tally.add(value);
                }
            })?;
        }
        let mut groups: Vec<_> = groups.into_iter().filter_map(|(name, (_, part, over))| Some((ratio(part.value(), over.map(|o| o.value()), false)?, name))).collect();
        groups.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        others |= groups.len() > most;
        Ok((groups.into_iter().take(most).map(|(_, name)| name).collect(), others))
    }

    /// Whether anything was heard in each step.
    fn heard(&self, ask: &Ask) -> Result<Vec<bool>, String> {
        let Some(field) = self.field(ask.project, HEARD)? else { return Ok(vec![false; ask.steps()]) };
        let mut any = self.db.prepare("SELECT 1 FROM cells WHERE field = ? AND at >= ? AND at < ? LIMIT 1").map_err(text)?;
        let from = |i: usize| ask.from + i as Time * ask.step;
        (0..ask.steps()).map(|i| any.exists([field, from(i), from(i + 1).min(ask.to)]).map_err(text)).collect()
    }
}

/// `over` is None if it isn't divided by anything.
fn ratio(part: Option<f64>, over: Option<Option<f64>>, adds_up: bool) -> Option<f64> {
    match over {
        None => part,
        Some(over) => Some(part.or(adds_up.then_some(0.0))? / over.filter(|o| *o != 0.0)?),
    }
}

/// How many events a group had, and what they add up to.
type Seen = (u64, Tally, Option<Tally>);

struct Column<'a> {
    rows: Rows<'a>,
    at: Time,
    value: Value,
}

impl Column<'_> {
    fn next(&mut self) -> Result<bool, String> {
        let Some(row) = self.rows.next().map_err(text)? else { return Ok(false) };
        self.at = row.get(0).map_err(text)?;
        self.value = match row.get_ref(1).map_err(text)? {
            ValueRef::Integer(n) => Value::Number(n as f64),
            ValueRef::Real(n) => Value::Number(n),
            ValueRef::Text(t) => Value::Text(String::from_utf8_lossy(t).into_owned()),
            ValueRef::Blob(b) => Value::Sizes(b.as_chunks::<8>().0.iter().map(|c| (float(&c[..4]), float(&c[4..]))).collect()),
            ValueRef::Null => Value::Sizes(Vec::new()),
        };
        Ok(true)
    }
}

fn float(bytes: &[u8]) -> f64 {
    bytes.try_into().map_or(0.0, |b| f32::from_le_bytes(b) as f64)
}

impl ToSql for Value {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(match self {
            // A whole number takes less room.
            Value::Number(n) if n.fract() == 0.0 && n.abs() < 1e15 => (*n as i64).into(),
            Value::Number(n) => (*n).into(),
            Value::Text(t) => t.as_str().into(),
            Value::Sizes(sizes) => sizes.iter().flat_map(|(size, count)| [*size as f32, *count as f32]).flat_map(f32::to_le_bytes).collect::<Vec<u8>>().into(),
        })
    }
}

fn text(why: rusqlite::Error) -> String {
    why.to_string()
}

impl Store for Sqlite {
    fn add(&mut self, project: &str, at: Time, events: &[Fields]) -> Result<(), String> {
        let all = self.db.unchecked_transaction().map_err(text)?;
        for event in events {
            self.last = at.max(self.last + 1);
            for (name, value) in event {
                let field = match self.field(project, name)? {
                    Some(field) => field,
                    None => {
                        self.db.execute("INSERT INTO fields (project, name) VALUES (?, ?)", [project, name]).map_err(text)?;
                        self.db.last_insert_rowid()
                    }
                };
                let mut add = self.db.prepare_cached("INSERT OR IGNORE INTO cells VALUES (?, ?, ?)").map_err(text)?;
                add.execute(params![field, self.last, value]).map_err(text)?;
            }
        }
        all.commit().map_err(text)
    }

    fn answer(&self, ask: &Ask) -> Result<Lines, String> {
        let (query, until, steps) = (ask.query, Instant::now() + LONGEST, ask.steps());
        let (mut groups, mut index) = (vec![Group::All], HashMap::new());
        if query.by.is_some() {
            let (largest, others) = match ask.among {
                Some(among) => (among.to_vec(), true),
                None => self.largest(ask, query.top.unwrap_or(20), until)?,
            };
            index = largest.iter().enumerate().map(|(i, name)| (name.clone(), i)).collect();
            groups = largest.into_iter().map(Group::Is).chain(others.then_some(Group::Rest)).collect();
        }
        let tally = |part: &Part| -> Result<_, String> {
            let mut lines = vec![vec![Tally::new(part.family); steps]; groups.len()];
            let known = self.each(ask, part, until, |at, group, value| {
                let line = group.map_or(0, |g| index.get(g).copied().unwrap_or(index.len()));
                if let Some(line) = lines.get_mut(line) {
                    line[((at - ask.from) / ask.step) as usize].add(value);
                }
            })?;
            Ok((lines, known))
        };
        let (parts, known) = tally(&query.part)?;
        let overs = query.over.as_ref().map(tally).transpose()?.map(|(lines, _)| lines);
        let heard = if query.grows() && known { self.heard(ask)? } else { vec![false; steps] };
        let line = |i: usize| {
            let value = |step: usize| {
                let over = overs.as_ref().map(|o| o[i][step].value());
                ratio(parts[i][step].value(), over, query.part.family.adds_up()).or(heard[step].then_some(0.0))
            };
            (0..steps).map(value).collect()
        };
        let mut lines: Lines = groups.iter().cloned().enumerate().map(|(i, group)| (group, line(i))).collect();
        // Which are the largest was found while forgetting some, so only now is it known in what order.
        if steps == 1 && ask.among.is_none() {
            lines.sort_by(|a, b| (a.0 == Group::Rest).cmp(&(b.0 == Group::Rest)).then_with(|| b.1[0].unwrap_or(f64::MIN).total_cmp(&a.1[0].unwrap_or(f64::MIN))));
        }
        Ok(lines)
    }

    fn forget(&mut self, project: &str, before: Time) -> Result<(), String> {
        self.db.execute("DELETE FROM cells WHERE at < ? AND field IN (SELECT id FROM fields WHERE project = ?)", params![before, project]).map(drop).map_err(text)
    }
}
