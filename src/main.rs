//! peek: reads what programs say about themselves, keeps it, and shows it.
mod config;
mod metrics;
mod query;
mod sqlite;
mod store;
mod tally;
mod web;

use sqlite::Sqlite;
use std::collections::BTreeSet;
use std::io::Read;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use store::{SECOND, Store, heard, now};

const USAGE: &str = "peek check FOLDER      says what's wrong with the files in it
peek FOLDER [DB]       reads and shows what they say, on port $PORT or 8090. DB is peek.db if not given";

/// What all threads share.
pub struct Peek {
    pub projects: config::Projects,
    pub db: String,
    /// The one that writes.
    pub store: Mutex<Sqlite>,
    /// Project and name of what doesn't answer.
    pub silent: Mutex<BTreeSet<(String, String)>>,
}

impl Peek {
    pub fn add(&self, project: &str, events: &[metrics::Fields]) -> Result<(), String> {
        self.store.lock().map_err(|e| e.to_string())?.add(project, now(), events)
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (check, folder, db) = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["check", folder] => (true, folder, ""),
        [folder] if !folder.starts_with('-') => (false, folder, "peek.db"),
        [folder, db] => (false, folder, db),
        _ => return fail(USAGE),
    };
    let (projects, wrong) = config::load(&PathBuf::from(folder));
    wrong.iter().for_each(|w| eprintln!("{w}"));
    if check || projects.is_empty() {
        println!("{} right, {} wrong", projects.len(), wrong.len());
        std::process::exit((!wrong.is_empty() || projects.is_empty()) as i32);
    }
    let store = match Sqlite::open(db) {
        Ok(store) => Mutex::new(store),
        Err(why) => return fail(&format!("{db}: {why}")),
    };
    let peek = Arc::new(Peek { projects, db: db.into(), store, silent: Mutex::default() });
    for (name, project) in &peek.projects {
        for read in &project.read {
            let (peek, name, read) = (peek.clone(), name.clone(), read.clone());
            std::thread::spawn(move || read_forever(&peek, &name, &read));
        }
    }
    let port = std::env::var("PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8090);
    if let Err(why) = web::serve(&peek, port) {
        return fail(&format!("port {port}: {why}"));
    }
    println!("http://localhost:{port}");
    let mut forgot: Option<Instant> = None;
    loop {
        for (name, project) in &peek.projects {
            // Those that send events are heard as long as this runs.
            if project.token_env.is_some() {
                tell(peek.add(name, &[heard()]));
            }
            if forgot.is_none_or(|f| f.elapsed() > Duration::from_secs(3600)) {
                let before = now() - project.keep as i64 * 86400 * SECOND;
                tell(peek.store.lock().map_err(|e| e.to_string()).and_then(|mut s| s.forget(name, before)));
            }
        }
        if forgot.is_none_or(|f| f.elapsed() > Duration::from_secs(3600)) {
            forgot = Some(Instant::now());
        }
        std::thread::sleep(Duration::from_secs(5));
    }
}

fn fail(why: &str) {
    eprintln!("{why}");
    std::process::exit(2);
}

fn tell(result: Result<(), String>) {
    if let Err(why) = result {
        eprintln!("couldn't save: {why}");
    }
}

fn read_text(from: impl Read) -> Result<String, String> {
    let mut text = String::new();
    from.take(4 << 20).read_to_string(&mut text).map_err(|e| e.to_string())?;
    Ok(text)
}

/// What a file says, unless whoever writes it has stopped.
fn read_file(path: &str, oldest: Duration) -> Result<String, String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let written = file.metadata().and_then(|m| m.modified()).map_err(|e| e.to_string())?;
    if written.elapsed().is_ok_and(|age| age > oldest) {
        return Err("it's no longer written".into());
    }
    read_text(file)
}

fn read_forever(peek: &Peek, project: &str, read: &config::Read) {
    let every = Duration::from_secs(read.every.into());
    let web = ureq::AgentBuilder::new().timeout(every.min(Duration::from_secs(10))).user_agent("peek").build();
    let mut before = metrics::Before::default();
    let mut first = true;
    let mut due = Instant::now();
    loop {
        let read_all = match read.url.strip_prefix("file://") {
            Some(path) => read_file(path, 3 * every),
            None => web.get(&read.url).call().map_err(|e| e.to_string()).and_then(|a| read_text(a.into_reader())),
        };
        let key = (project.to_string(), read.name.clone());
        let mut silent = peek.silent.lock().unwrap_or_else(|e| e.into_inner());
        match &read_all {
            Ok(_) => _ = silent.remove(&key),
            Err(why) if silent.insert(key) => eprintln!("{project}: {} doesn't answer: {why}", read.name),
            Err(_) => {}
        }
        drop(silent);
        if let Ok(text) = read_all {
            let mut events = metrics::read(&text, &mut before);
            // Of the first time, it isn't known what's new: that's not nothing.
            if !first {
                events.push(heard());
            }
            first = false;
            tell(peek.add(project, &events));
        }
        due = (due + every).max(Instant::now());
        std::thread::sleep(due - Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_counts_as_long_as_it_is_written() {
        let path = std::env::temp_dir().join(format!("peek-{}", std::process::id()));
        std::fs::write(&path, "up 1").unwrap();
        let read = |oldest| read_file(path.to_str().unwrap(), oldest);
        assert_eq!(read(Duration::from_secs(60)), Ok("up 1".into()));
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(90)).unwrap();
        assert!(read(Duration::from_secs(60)).is_err());
        std::fs::remove_file(&path).unwrap();
    }
}
