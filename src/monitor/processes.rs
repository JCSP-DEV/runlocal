//! What is using the server right now, by user, by web app and by process.
use crate::apps::App;
use crate::db::{self, e, text, Res};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::time::{Duration, Instant};

const SHOWN: usize = 15;
/// Kernel constants on every Linux that Ubuntu ships: USER_HZ and the page size on x86 and ARM servers.
const TICKS: f64 = 100.0;
const PAGE: u64 = 4096;

/// CPU ticks used so far, seconds since boot at the start, and the process that started it.
type Stat = (u64, f64, u32);
pub type Sample = HashMap<u32, Stat>;

/// From /proc/<pid>/stat. The name goes in parentheses and can contain anything, so it counts from the last one.
fn parse_stat(stat: &str) -> Option<Stat> {
    let fields: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
    Some((fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?, fields.get(19)?.parse::<f64>().ok()? / TICKS, fields.get(1)?.parse().ok()?))
}

/// The app a process belongs to, when its user has several: PHP-FPM says it in the name of the process, workers and
/// Redis have a systemd unit each, what the panel runs carries the name of the app, and cron writes to its log.
fn app_of(command: &str, cgroup: &str, workers: &HashMap<String, String>, apps: &[App]) -> Option<String> {
    if let Some(pool) = command.strip_prefix("php-fpm: pool runlocal-") {
        return Some(pool.trim_end_matches(['\0', ' ']).into());
    }
    let unit = cgroup.trim().rsplit('/').next().and_then(|u| u.strip_suffix(".service")).unwrap_or("");
    if let Some(app) = unit.strip_prefix("runlocal-redis@") {
        return Some(app.into());
    }
    if let Some(app) = unit.strip_prefix("runlocal-w").and_then(|w| workers.get(w.split('@').next()?)) {
        return Some(app.clone());
    }
    apps.iter().find(|a| command.split('\0').any(|part| part.strip_prefix("runlocal-") == Some(&a.name)) || command.contains(&format!("{}/cron.log", a.logs()))).map(|a| a.name.clone())
}

/// Which app each process belongs to. One that does not say it itself belongs to the app of whoever started it.
/// shortcut: what somebody runs over SSH as a shared user only counts in the user.
fn owners(now: &Sample, apps: &[App]) -> Res<HashMap<u32, String>> {
    let workers = db::q("SELECT w.id, a.name FROM workers w JOIN apps a ON a.id=w.app_id", [])?.iter().map(|w| (w["id"].to_string(), text(w, "name"))).collect();
    let mut known = HashMap::new();
    let mut shared = Vec::new();
    for pid in now.keys() {
        let dir = format!("/proc/{pid}");
        let Some(uid) = fs::metadata(&dir).ok().map(|m| m.uid()) else { continue };
        let mut of_user = apps.iter().filter(|a| a.uid == uid);
        let Some(first) = of_user.next() else { continue };
        if first.has_own_user() {
            known.insert(*pid, first.name.clone());
            continue;
        }
        let read = |file: &str| String::from_utf8_lossy(&fs::read(format!("{dir}/{file}")).unwrap_or_default()).into_owned();
        match app_of(&read("cmdline"), &read("cgroup"), &workers, apps) {
            Some(app) => { known.insert(*pid, app); }
            None => shared.push(*pid),
        }
    }
    for pid in shared {
        let mut parent = now[&pid].2;
        for _ in 0..30 {
            if let Some(app) = known.get(&parent).cloned() {
                known.insert(pid, app);
                break;
            }
            let Some(next) = now.get(&parent) else { break };
            parent = next.2;
        }
    }
    Ok(known)
}

pub fn sample() -> Res<Sample> {
    Ok(fs::read_dir("/proc").map_err(e)?.flatten().filter_map(|d| {
        let pid = d.file_name().to_str()?.parse().ok()?;
        Some((pid, parse_stat(&fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)?))
    }).collect())
}

/// CPU as a share of the whole server.
#[derive(Default, Clone)]
pub struct Usage {
    pub cpu: f64,
    pub memory: u64,
    pub count: u32,
    shared: u64,
}

impl Usage {
    /// The processes of an app share a good part of their memory (PHP's code cache, libraries). Adding what each one has to
    /// itself and that part only once is close to what the app really takes; adding everything would count it many times.
    fn add(&mut self, cpu: f64, (resident, shared): (u64, u64)) {
        self.cpu += cpu;
        self.count += 1;
        self.memory += resident.saturating_sub(shared) + shared.saturating_sub(self.shared);
        self.shared = self.shared.max(shared);
    }
}

/// Resident memory of a process, and how much of it is shared.
fn memory(pid: u32) -> Option<(u64, u64)> {
    let text = fs::read_to_string(format!("/proc/{pid}/statm")).ok()?;
    let mut pages = text.split(' ').skip(1).map(|n| n.parse::<u64>().unwrap_or(0) * PAGE);
    Some((pages.next()?, pages.next()?))
}

pub fn by_app(before: &Sample, after: &Sample, seconds: f64, apps: &[App]) -> Res<HashMap<i64, Usage>> {
    let ids: HashMap<&str, i64> = apps.iter().map(|a| (a.name.as_str(), a.id)).collect();
    let capacity = (seconds * TICKS * crate::system::cores() as f64).max(1.0);
    let mut used: HashMap<i64, Usage> = HashMap::new();
    for (pid, app) in owners(after, apps)? {
        let (Some(id), Some(memory), (ticks, started, _)) = (ids.get(app.as_str()), memory(pid), after[&pid]) else { continue };
        // One that was not there before has used all of its time since then.
        let earlier = before.get(&pid).filter(|(_, s, _)| *s == started).map_or(0, |(t, _, _)| *t);
        used.entry(*id).or_default().add(100.0 * ticks.saturating_sub(earlier) as f64 / capacity, memory);
    }
    Ok(used)
}

pub fn list() -> Res<Value> {
    let (before, start) = (sample()?, Instant::now());
    std::thread::sleep(Duration::from_secs(1));
    let after = sample()?;
    let capacity = start.elapsed().as_secs_f64() * TICKS * crate::system::cores() as f64;
    let uptime: f64 = fs::read_to_string("/proc/uptime").map_err(e)?.split(' ').next().and_then(|n| n.parse().ok()).unwrap_or(0.0);
    let users: HashMap<u32, String> = fs::read_to_string("/etc/passwd").map_err(e)?.lines()
        .filter_map(|l| { let mut f = l.split(':'); Some((f.nth(2)?.parse().ok()?, l.split(':').next()?.to_string())) }).collect();
    let owners = owners(&after, &App::all()?)?;
    let mut all = Vec::new();
    let mut totals: HashMap<String, Usage> = HashMap::new();
    let mut used_by: HashMap<String, Usage> = HashMap::new();
    for (pid, (ticks, started, _)) in after {
        let dir = format!("/proc/{pid}");
        // It may have ended in the meantime. Kernel threads have no command.
        let (Ok(meta), Ok(command), Some(memory)) = (fs::metadata(&dir), fs::read(format!("{dir}/cmdline")), memory(pid)) else { continue };
        if command.is_empty() {
            continue;
        }
        let command = String::from_utf8_lossy(&command).replace('\0', " ").trim().chars().take(300).collect::<String>();
        let used = before.get(&pid).filter(|(_, s, _)| *s == started).map_or(0, |(t, _, _)| ticks.saturating_sub(*t));
        let cpu = 100.0 * used as f64 / capacity;
        let user = users.get(&meta.uid()).cloned().unwrap_or(meta.uid().to_string());
        let app = owners.get(&pid).cloned().unwrap_or_default();
        totals.entry(user.clone()).or_default().add(cpu, memory);
        if !app.is_empty() {
            used_by.entry(app.clone()).or_default().add(cpu, memory);
        }
        all.push((pid, user, cpu, memory.0, (uptime - started).max(0.0) as u64, command, app));
    }
    // Those that use the most of either.
    let mut shown = HashSet::new();
    all.sort_by(|a, b| b.3.cmp(&a.3));
    shown.extend(all.iter().take(SHOWN).map(|p| p.0));
    all.sort_by(|a, b| b.2.total_cmp(&a.2));
    shown.extend(all.iter().take(SHOWN).filter(|p| p.2 > 0.0).map(|p| p.0));
    let round = |n: f64| (n * 10.0).round() / 10.0;
    let sums = |key: &str, totals: HashMap<String, Usage>| {
        let mut list: Vec<Value> = totals.into_iter().map(|(name, u)| json!({ key: name, "cpu": round(u.cpu), "memory": u.memory, "count": u.count })).collect();
        list.sort_by_key(|u| std::cmp::Reverse(u["memory"].as_u64()));
        list
    };
    Ok(json!({ "users": sums("user", totals), "apps": sums("app", used_by), "processes": all.into_iter().filter(|p| shown.contains(&p.0))
        .map(|(pid, user, cpu, memory, seconds, command, app)| json!({ "pid": pid, "user": user, "app": app, "cpu": round(cpu), "memory": memory, "seconds": seconds, "command": command })).collect::<Vec<_>>() }))
}

#[cfg(test)]
mod tests {
    #[test]
    fn shared_memory_counts_once() {
        let mut u = super::Usage::default();
        for memory in [(50, 30), (45, 40), (42, 40)] {
            u.add(1.0, memory);
        }
        assert_eq!((u.memory, u.count), (20 + 5 + 2 + 40, 3));
    }

    #[test]
    fn tells_apps_of_the_same_user_apart() {
        let workers = [("5".to_string(), "shop".to_string())].into();
        let apps = [crate::apps::App { name: "shop".into(), ..Default::default() }];
        let app = |command, cgroup| super::app_of(command, cgroup, &workers, &apps);
        assert_eq!(app("php-fpm: pool runlocal-my-blog", "0::/system.slice/php8.3-fpm.service\n").as_deref(), Some("my-blog"));
        assert_eq!(app("bash x", "0::/system.slice/system-runlocal\\x2dw5.slice/runlocal-w5@1.service\n").as_deref(), Some("shop"));
        assert_eq!(app("redis", "0::/system.slice/x.slice/runlocal-redis@my-blog.service\n").as_deref(), Some("my-blog"));
        assert_eq!(app("bash\0-c\0sleep 9\0runlocal-shop\0", "").as_deref(), Some("shop"));
        assert_eq!(app("/bin/sh\0-c\0bash x >> /var/log/runlocal/shop/cron.log 2>&1\0", "").as_deref(), Some("shop"));
        assert!(app("runlocal web", "0::/system.slice/runlocal-web.service\n").is_none() && app("bash", "0::/user.slice\n").is_none());
    }

    #[test]
    fn a_process_name_cannot_confuse_the_reader() {
        let stat = "7 (a) R 9 9) S 1 7 7 0 -1 4194304 1 0 0 0 30 12 0 0 20 0 1 0 500 1 1";
        assert_eq!(super::parse_stat(stat), Some((42, 5.0, 1)));
        assert_eq!(super::parse_stat("x"), None);
    }
}
