//! Whether each web app and each linked server answers, with an alert when one stops and another when it is back.
use crate::apps::App;
use crate::db::{self, text, Res};
use crate::monitor::notify;
use crate::panel::remote::{self, curl};
use rusqlite::params;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

/// Minutes between two checks of a site that works. More often would keep a PHP process awake for each one, all day.
const EVERY: i64 = 5;
/// While it fails, it is checked every minute. One failure alone may be a restart.
const FAILURES: i64 = 3;
/// Seconds to answer.
const PATIENCE: u32 = 20;
/// nginx leaves these visits out of the access log (see setup.rs), so that they do not count as traffic.
pub const AGENT: &str = "RunLocal check";

pub fn watch_sites() {
    for minute in 0.. {
        std::thread::sleep(Duration::from_secs(60));
        if let Err(error) = sites(minute) {
            eprintln!("runlocal: checking the web apps: {error}");
        }
    }
}

#[derive(Default, Clone, Debug, PartialEq)]
struct State {
    /// Why it does not answer. Empty: it does.
    problem: String,
    ms: i64,
    fails: i64,
    /// When it started to be the way it is.
    since: i64,
    /// It has worked at some point: one that is still being set up does not alert.
    seen: bool,
    told: bool,
}

fn sites(minute: i64) -> Res<()> {
    let saved: HashMap<i64, State> = db::q("SELECT * FROM app_uptime", [])?.iter().map(|r| {
        let n = |key: &str| r[key].as_i64().unwrap_or(0);
        (n("app_id"), State { problem: text(r, "problem"), ms: n("ms"), fails: n("fails"), since: n("since"), seen: n("seen") == 1, told: n("told") == 1 })
    }).collect();
    // A deployment or a restore can leave a site halfway for a while.
    let busy: HashSet<String> = db::q("SELECT DISTINCT app FROM jobs WHERE status='running'", [])?.iter().map(|j| text(j, "app")).collect();
    // When one starts to fail, all of them are checked, to tell in a single message what they have in common.
    let all = saved.values().any(|s| s.fails == 1);
    let due: Vec<App> = App::all()?.into_iter().filter(|a| a.uptime == 1 && a.maintenance == 0 && !busy.contains(&a.name)
        && (all || saved.get(&a.id).is_none_or(|s| s.fails > 0) || (a.id + minute) % EVERY == 0)).collect();
    if due.is_empty() {
        return Ok(());
    }
    let now = epoch()?;
    let mut states: Vec<(&App, State)> = probe(&due)?.into_iter().map(|(i, status, ms)| {
        let a = &due[i];
        (a, next(saved.get(&a.id).cloned().unwrap_or_default(), problem(status, ms, &a.kind), ms, now))
    }).collect();
    let tell = to_tell(&states);
    let back: Vec<usize> = (0..states.len()).filter(|i| states[*i].1.told && states[*i].1.fails == 0).collect();
    for i in &tell {
        states[*i].1.told = true;
    }
    for i in &back {
        states[*i].1.told = false;
    }
    for (a, s) in &states {
        // An app deleted meanwhile has no row to hang from.
        db::exec("INSERT OR REPLACE INTO app_uptime SELECT id,?,?,?,?,?,?,? FROM apps WHERE id=?", params![now, s.problem, s.ms, s.fails, s.since, s.seen, s.told, a.id])?;
    }
    let line = |i: &usize, what: &str| format!("{} {what} ({})", states[*i].0.name, main_domain(states[*i].0));
    let down: Vec<String> = tell.iter().map(|i| line(i, &format!("does not work: {}", states[*i].1.problem))).collect();
    let up: Vec<String> = back.iter().map(|i| line(i, &format!("works again, after {}", lasted(now - saved.get(&states[*i].0.id).map_or(now, |s| s.since))))).collect();
    announce("Web apps", &down, &up);
    Ok(())
}

/// The first one that is down for long enough takes with it those that started a moment later.
fn to_tell(states: &[(&App, State)]) -> Vec<usize> {
    let new = |s: &State, fails: i64| s.seen && !s.told && s.fails >= fails;
    if !states.iter().any(|(_, s)| new(s, FAILURES)) {
        return Vec::new();
    }
    (0..states.len()).filter(|i| new(&states[*i].1, FAILURES - 1)).collect()
}

fn next(before: State, problem: String, ms: i64, now: i64) -> State {
    let ok = problem.is_empty();
    let same = before.since > 0 && ok == before.problem.is_empty();
    State { since: if same { before.since } else { now }, fails: if ok { 0 } else { before.fails + 1 }, seen: before.seen || ok, told: before.told, problem, ms }
}

/// Any other answer is the business of the site: it may ask for a password or have nothing in its front page.
fn problem(status: u16, ms: i64, kind: &str) -> String {
    let behind = if kind == "proxy" { "the program behind it" } else { "PHP" };
    match status {
        0 if ms >= PATIENCE as i64 * 1000 => format!("no answer in {PATIENCE} seconds"),
        0 => "no answer".into(),
        502 => format!("error 502, {behind} is not answering"),
        504 => format!("error 504, {behind} took too long"),
        500.. => format!("error {status}"),
        _ => String::new(),
    }
}

/// The one that visitors end up in.
fn main_domain(a: &App) -> &str {
    let redirects = crate::apps::www_redirects(a);
    a.domains.split(' ').find(|d| !redirects.iter().any(|(from, _)| from == d)).unwrap_or("")
}

/// Status and milliseconds of each front page, by its place in `apps`. It asks nginx in this same server, whatever the DNS says,
/// and a single process does them all.
fn probe(apps: &[App]) -> Res<Vec<(usize, u16, i64)>> {
    let urls: Vec<String> = apps.iter().map(|a| format!("{}://{}/", if a.ssl == "none" { "http" } else { "https" }, main_domain(a))).collect();
    let patience = PATIENCE.to_string();
    let mut options = vec![("proto", "=http,https"), ("noproxy", "*"), ("insecure", ""), ("connect-to", "::127.0.0.1:"), ("user-agent", AGENT), ("max-time", patience.as_str()),
        ("parallel", ""), ("parallel-max", "8"), ("write-out", "\n%{urlnum} %{http_code} %{time_total}\n")];
    options.extend(urls.iter().flat_map(|url| [("url", url.as_str()), ("output", "/dev/null")]));
    let (mut c, _config) = curl(PATIENCE * (apps.len() as u32).div_ceil(8) + 10, &options)?;
    // It ends with an error as soon as one of them fails: what counts is what it says about each.
    let out = c.output().map_err(db::e)?;
    Ok(answers(&String::from_utf8_lossy(&out.stdout), apps.len()))
}

fn answers(out: &str, asked: usize) -> Vec<(usize, u16, i64)> {
    out.lines().filter_map(|l| {
        let mut words = l.split(' ');
        let (i, status, seconds) = (words.next()?.parse().ok()?, words.next()?.parse().ok()?, words.next()?.parse::<f64>().ok()?);
        (i < asked).then_some((i, status, (seconds * 1000.0).round() as i64))
    }).collect()
}

fn epoch() -> Res<i64> {
    Ok(db::one("SELECT unixepoch() AS t", [])?.map_or(0, |r| r["t"].as_i64().unwrap_or(0)))
}

fn lasted(seconds: i64) -> String {
    let minutes = (seconds + 30) / 60;
    match minutes {
        ..=1 => "a minute".into(),
        2..=119 => format!("{minutes} minutes"),
        120..=2879 => format!("{} hours", minutes / 60),
        _ => format!("{} days", minutes / 1440),
    }
}

/// One message for all, and a line for each in the activity of the server.
fn announce(what: &str, down: &[String], up: &[String]) {
    for line in down.iter().chain(up) {
        let _ = db::exec("INSERT INTO events (ip,user,action) VALUES ('','RunLocal',?)", [line]);
    }
    if !down.is_empty() || !up.is_empty() {
        notify(&format!("{what}:\n{}", [down, up].concat().join("\n")));
    }
}

// --- Linked servers ------------------------------------------------------------

/// shortcut: one after another, so with many servers down each round takes longer; in parallel if somebody has dozens.
pub fn watch_servers() {
    let mut fails = HashMap::new();
    loop {
        std::thread::sleep(Duration::from_secs(60));
        if let Err(error) = servers(&mut fails) {
            eprintln!("runlocal: checking the linked servers: {error}");
        }
    }
}

fn servers(fails: &mut HashMap<String, i64>) -> Res<()> {
    let list = db::q("SELECT id, name FROM servers ORDER BY name", [])?;
    let before = db::setting("servers_down")?; // since when, of those already told
    let told: Map<String, Value> = serde_json::from_str(&before).unwrap_or_default();
    let (mut still, mut down, mut up) = (Map::new(), Vec::new(), Vec::new());
    for s in &list {
        let (id, name) = (s["id"].as_i64().unwrap_or(0), text(s, "name"));
        let (key, now) = (id.to_string(), epoch()?);
        let result = remote::call_within(PATIENCE, id, "GET", "me", "");
        let count = fails.entry(key.clone()).or_default();
        *count = if result.is_ok() { 0 } else { *count + 1 };
        match (result, told.get(&key)) {
            (Ok(_), Some(since)) => up.push(format!("{name} answers again, after {}", lasted(now - since.as_i64().unwrap_or(now)))),
            (Err(_), Some(since)) => { still.insert(key, since.clone()); }
            (Err(error), None) if *count >= FAILURES => {
                still.insert(key, json!(now - (FAILURES - 1) * 60));
                down.push(format!("{name} does not answer to this panel. {error}"));
            }
            _ => {}
        }
    }
    let now = if still.is_empty() { String::new() } else { Value::from(still).to_string() };
    if now != before {
        db::set_setting("servers_down", &now)?;
    }
    announce("Linked servers", &down, &up);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alerts_once_and_only_for_what_used_to_work() {
        let a = App::default();
        let fail = |s: State, now| next(s, problem(502, 3, "php"), 3, now);
        let up = next(State::default(), String::new(), 5, 100);
        assert!(up.seen && up.fails == 0 && up.since == 100);
        let two = fail(fail(up.clone(), 400), 460);
        assert_eq!((two.fails, two.since, two.problem.as_str()), (2, 400, "error 502, PHP is not answering"));
        let three = fail(two.clone(), 520);
        let new = fail(fail(fail(State::default(), 1), 2), 3);
        assert!(to_tell(&[(&a, two.clone()), (&a, up.clone())]).is_empty() && to_tell(&[(&a, new.clone())]).is_empty());
        assert_eq!(to_tell(&[(&a, up), (&a, two), (&a, three.clone()), (&a, new)]), [1, 2]);
        let told = State { told: true, ..three };
        assert!(to_tell(&[(&a, fail(told.clone(), 580))]).is_empty());
        let back = next(told, String::new(), 5, 640);
        assert!(back.told && back.fails == 0 && back.since == 640);
    }

    #[test]
    fn reads_what_curl_says_of_each_site() {
        assert_eq!(answers("\n1 200 0.0154\n\n0 000 20.0007\n\n7 200 1\njunk\n", 2), [(1, 200, 15), (0, 0, 20001)]);
        assert_eq!(problem(0, 20001, "php"), "no answer in 20 seconds");
        assert!([200, 301, 401, 404].iter().all(|s| problem(*s, 1, "php").is_empty()) && !problem(500, 1, "static").is_empty());
        assert_eq!((lasted(20), lasted(400), lasted(7200)), ("a minute".into(), "7 minutes".into(), "2 hours".into()));
    }
}
