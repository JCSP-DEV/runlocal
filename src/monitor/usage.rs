//! What the server and each web app use, measured all the time and not only when somebody looks.
use crate::apps::App;
use crate::host::database::databases;
use crate::db::{self, Res};
use crate::monitor::processes::{self, Usage};
use crate::system::*;
use rusqlite::params;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// PHP processes wait 30 seconds for another request before they end, so what they used is always seen.
const EVERY: Duration = Duration::from_secs(10);
/// How much of an access log is read each time. Under more traffic than this, counting catches up later.
const CHUNK: u64 = 16 << 20;

#[derive(Default, Clone)]
struct Now {
    server_cpu: Option<f64>,
    apps: HashMap<i64, Usage>,
}
static NOW: Mutex<Option<Now>> = Mutex::new(None);

#[derive(Default)]
struct Minute {
    cpu: f64,
    memory: u64,
    traffic: Traffic,
}

#[derive(Default, Debug, PartialEq)]
struct Traffic {
    requests: u64,
    errors: u64,
    bytes: u64,
}

/// CPU of the whole server during the last ten seconds.
pub fn server_cpu() -> Option<f64> {
    NOW.lock().unwrap_or_else(|x| x.into_inner()).as_ref()?.server_cpu
}

pub fn run_forever() {
    let (mut before, mut cpu, mut start) = (processes::sample().unwrap_or_default(), cpu_times(), Instant::now());
    let mut logs: HashMap<i64, (u64, u64)> = HashMap::new(); // app → inode and what has been read of its access log
    let mut minute: HashMap<i64, Minute> = HashMap::new();
    let mut samples = 0u32;
    loop {
        std::thread::sleep(EVERY);
        let step = || -> Res<()> {
            let (after, cpu_now, seconds) = (processes::sample()?, cpu_times(), start.elapsed().as_secs_f64());
            start = Instant::now();
            let apps = App::all()?;
            let used = processes::by_app(&before, &after, seconds, &apps)?;
            for a in &apps {
                let m = minute.entry(a.id).or_default();
                if let Some(u) = used.get(&a.id) {
                    m.cpu += u.cpu;
                    m.memory = m.memory.max(u.memory);
                }
                count_new(&format!("{}/access.log", a.logs()), logs.entry(a.id).or_insert((0, 0)), &mut m.traffic);
            }
            *NOW.lock().unwrap_or_else(|x| x.into_inner()) = Some(Now { server_cpu: Some(busy(cpu, cpu_now)), apps: used });
            (before, cpu) = (after, cpu_now);
            samples += 1;
            if samples % 6 == 0 {
                save(&apps, std::mem::take(&mut minute))?;
            }
            // All of them every hour, and a minute after starting. The new ones do not wait.
            if samples % 6 == 0 {
                let known: HashSet<i64> = if samples % 360 == 6 { HashSet::new() } else { db::q("SELECT app_id FROM app_disk", [])?.iter().filter_map(|d| d["app_id"].as_i64()).collect() };
                let apps: Vec<App> = apps.into_iter().filter(|a| !known.contains(&a.id)).collect();
                if !apps.is_empty() {
                    std::thread::spawn(move || weigh(&apps).inspect_err(|error| eprintln!("runlocal: disk use: {error}")));
                }
            }
            Ok(())
        }();
        if let Err(error) = step {
            eprintln!("runlocal: usage: {error}");
        }
    }
}

fn save(apps: &[App], minute: HashMap<i64, Minute>) -> Res<()> {
    // An app deleted a moment ago has no row to hang from.
    let ids: HashSet<i64> = apps.iter().map(|a| a.id).collect();
    // One write to disk for all of them, and only the old rows of each app are read: there can be 10,000 per app.
    db::transaction(|t| {
        for (id, m) in minute.into_iter().filter(|(id, _)| ids.contains(id)) {
            t.execute("INSERT OR REPLACE INTO app_metrics SELECT id, unixepoch()/60*60, ?, ?, ?, ?, ? FROM apps WHERE id=?",
                params![m.cpu / 6.0, m.memory as i64, m.traffic.requests as i64, m.traffic.errors as i64, m.traffic.bytes as i64, id])?;
            t.execute("DELETE FROM app_metrics WHERE app_id=? AND at < unixepoch()-7*86400", [id])?;
        }
        Ok(())
    })
}

/// Adds the complete lines written since the last time. The first time it only takes note of where the log ends.
fn count_new(path: &str, seen: &mut (u64, u64), traffic: &mut Traffic) {
    let mut read = || -> std::io::Result<()> {
        let meta = fs::symlink_metadata(path)?;
        if !meta.is_file() {
            return Ok(());
        }
        if seen.0 == 0 {
            *seen = (meta.ino(), meta.size());
            return Ok(());
        }
        if seen.0 != meta.ino() || meta.size() < seen.1 {
            *seen = (meta.ino(), 0); // rotated
        }
        let mut file = File::open(path)?;
        file.seek(SeekFrom::Start(seen.1))?;
        let mut new = Vec::new();
        file.take(CHUNK).read_to_end(&mut new)?;
        let end = new.iter().rposition(|b| *b == b'\n').map_or(0, |n| n + 1);
        seen.1 += end as u64;
        for line in String::from_utf8_lossy(&new[..end]).lines() {
            count(line, traffic);
        }
        Ok(())
    };
    let _ = read(); // no visits yet
}

fn count(line: &str, traffic: &mut Traffic) {
    let Some(result) = line.split('"').nth(2) else { return };
    let mut result = result.split_whitespace();
    traffic.requests += 1;
    traffic.errors += result.next().is_some_and(|status| status.starts_with('5')) as u64;
    traffic.bytes += result.next().and_then(|n| n.parse().ok()).unwrap_or(0);
}

/// Walking through all the files is slow, so it is done once an hour and with the lowest priority.
fn weigh(apps: &[App]) -> Res<()> {
    static BUSY: Mutex<()> = Mutex::new(());
    let Ok(_one) = BUSY.try_lock() else { return Ok(()) }; // the previous round is still walking
    let databases = databases()?;
    for a in apps {
        let size = |path: String| -> i64 {
            output(cmd(1800, &["nice", "-n", "19", "ionice", "-c", "3", "du", "-sxB1", "--", &path]), None).ok()
                .and_then(|out| out.split_whitespace().next()?.parse().ok()).unwrap_or(0)
        };
        let database = databases["databases"].as_array().into_iter().flatten().find(|d| !a.db_name.is_empty() && d["name"] == a.db_name.as_str()).and_then(|d| d["size"].as_i64()).unwrap_or(0);
        db::exec("INSERT OR REPLACE INTO app_disk SELECT id, unixepoch(), ?, ?, ? FROM apps WHERE id=?", params![size(a.private()) + if a.has_own_user() { 0 } else { size(a.path.clone()) }, size(a.logs()), database, a.id])?;
    }
    Ok(())
}

pub fn of_app(name: &str, hours: i64) -> Res<Value> {
    let a = App::get(name)?;
    let hours = if [1, 24, 168].contains(&hours) { hours } else { 24 };
    let step = hours * 25; // 144 points, or one a minute
    let step = step.max(60);
    let history = db::q("SELECT at/?1*?1 AS at, round(avg(cpu),2) AS cpu, max(memory) AS memory, sum(requests) AS requests, sum(errors) AS errors, sum(bytes) AS bytes
        FROM app_metrics WHERE app_id=?2 AND at > unixepoch()-?3 GROUP BY at/?1 ORDER BY 1", params![step, a.id, hours * 3600])?;
    let disk = db::one("SELECT at, files, logs, database FROM app_disk WHERE app_id=?", [a.id])?;
    let now = NOW.lock().unwrap_or_else(|x| x.into_inner()).as_ref().map(|n| shown(n.apps.get(&a.id)));
    Ok(json!({ "now": now, "history": history, "step": step, "disk": disk, "cores": cores(), "memory_total": memory_total() }))
}

/// Every app now, for the lists.
pub fn all() -> Res<Value> {
    let now = NOW.lock().unwrap_or_else(|x| x.into_inner()).clone().unwrap_or_default();
    let disk = db::q("SELECT app_id, files+logs+database AS size FROM app_disk", [])?;
    Ok(App::all()?.iter().map(|a| {
        let mut u = shown(now.apps.get(&a.id));
        u["app"] = a.name.as_str().into();
        u["disk"] = disk.iter().find(|d| d["app_id"] == a.id).map_or(Value::Null, |d| d["size"].clone());
        u
    }).collect())
}

fn shown(u: Option<&Usage>) -> Value {
    let u = u.cloned().unwrap_or_default();
    json!({ "cpu": (u.cpu * 10.0).round() / 10.0, "memory": u.memory, "processes": u.count })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_only_new_and_complete_lines() {
        let path = std::env::temp_dir().join(format!("runlocal-usage-{}", std::process::id()));
        let file = path.to_str().unwrap();
        let line = |status, bytes| format!("1.1.1.1 - - [x] \"GET / HTTP/1.1\" {status} {bytes} \"-\" \"A\"\n");
        let (mut seen, mut t) = ((0, 0), Traffic::default());
        fs::write(&path, line(200, 9)).unwrap();
        count_new(file, &mut seen, &mut t);
        assert_eq!(t, Traffic::default(), "what was there before starting does not count");
        fs::write(&path, format!("{}{}{}1.1.1.1 - - [x] \"GET", line(200, 9), line(200, 100), line(502, 5))).unwrap();
        count_new(file, &mut seen, &mut t);
        count_new(file, &mut seen, &mut t);
        assert_eq!(t, Traffic { requests: 2, errors: 1, bytes: 105 });
        fs::write(&path, line(404, 1)).unwrap(); // rotated by emptying it
        count_new(file, &mut seen, &mut t);
        fs::remove_file(&path).unwrap();
        assert_eq!(t, Traffic { requests: 3, errors: 1, bytes: 106 });
    }
}
