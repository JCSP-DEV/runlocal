//! Usage history and alerts by email or to Slack, Discord or Telegram.
pub mod processes;
pub mod uptime;
pub mod usage;

use crate::db::{self, Res};
use crate::panel::remote::{curl, Secret};
use crate::system::*;
use rusqlite::params;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::{Duration, Instant};

const MINUTES_BEFORE_ALERT: u32 = 5;
/// Times an hour that a crashed service is started again. After that, someone has to look at it.
const REVIVALS: usize = 3;

/// To every channel that is set up. One that fails does not stop the other.
pub fn send(message: &str) -> Res<()> {
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    let (host, message) = (host.trim(), message.chars().take(1500).collect::<String>());
    let mut failed = Vec::new();
    let url = db::setting("alert_url")?;
    if !url.is_empty() {
        failed.extend(send_webhook(&url, &format!("[RunLocal · {host}] {message}")).err());
    }
    let mail: Value = serde_json::from_str(&db::setting("mail")?).unwrap_or_default();
    if mail.is_object() {
        failed.extend(send_mail(&mail, host, &message).err().map(|x| format!("Email: {x}")));
    }
    if failed.is_empty() { Ok(()) } else { Err(failed.join("\n")) }
}

pub fn test() -> Res<()> {
    if db::setting("alert_url")?.is_empty() && db::setting("mail")?.is_empty() {
        return Err("Set up an alert address or email first.".into());
    }
    send("Test alert: it works.")
}

/// A single body all three understand: Slack and Telegram read `text`; Discord reads `content`.
fn send_webhook(url: &str, message: &str) -> Res<()> {
    let body = json!({ "text": message, "content": message }).to_string();
    let (c, _config) = curl(20, &[("url", url), ("header", "Content-Type: application/json"), ("data", &body), ("fail", "")])?;
    output(c, None).map(|_| ())
}

fn send_mail(mail: &Value, host: &str, message: &str) -> Res<()> {
    let [server, user, password, from, to] = ["host", "user", "password", "from", "to"].map(|k| db::text(mail, k));
    let port = mail["port"].as_u64().unwrap_or(587);
    let date = run(&["date", "-R"])?;
    let content = Secret::new(&format!("From: RunLocal <{from}>\r\nTo: {}\r\nSubject: RunLocal alert on {host}\r\nDate: {}\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\n{}\r\n",
        to.replace(' ', ", "), date.trim(), message.replace("\r", "").replace('\n', "\r\n")))?;
    let url = format!("{}://{server}:{port}", if port == 465 { "smtps" } else { "smtp" });
    let login = format!("{user}:{password}");
    // Never in the clear over the network; a mail server on this same machine may not have a certificate.
    let secure = if ["localhost", "127.0.0.1"].contains(&server.as_str()) { "ssl" } else { "ssl-reqd" };
    let mut options = vec![("url", url.as_str()), ("proto", "=smtp,smtps"), ("noproxy", "*"), (secure, ""), ("mail-from", &from), ("upload-file", content.path())];
    options.extend(to.split(' ').map(|t| ("mail-rcpt", t)));
    if !user.is_empty() {
        options.push(("user", &login));
    }
    let (c, _config) = curl(30, &options)?;
    output(c, None).map(|_| ())
}

/// The email settings without the password.
pub fn mail() -> Res<Value> {
    let mut mail: Value = serde_json::from_str(&db::setting("mail")?).unwrap_or(json!({}));
    if let Some(m) = mail.as_object_mut() {
        m.remove("password");
    }
    Ok(mail)
}

/// Saved only if a test message gets through. An empty server turns it off.
pub fn set_mail(body: &Value) -> Res<()> {
    let [host, user, from, to] = ["host", "user", "from", "to"].map(|k| db::text(body, k).split([' ', ',']).filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" "));
    if host.is_empty() {
        return db::set_setting("mail", "");
    }
    let port = body["port"].as_u64().filter(|p| (1..=65535).contains(p)).ok_or("Invalid port: usually 587 or 465.")?;
    let address = |a: &str| a.split_once('@').is_some_and(|(name, domain)| !name.is_empty() && !domain.is_empty()) && a.chars().all(|c| c.is_ascii_alphanumeric() || "@._+-".contains(c)) && !a.starts_with('-');
    if !host.chars().all(|c| c.is_ascii_alphanumeric() || ".-".contains(c)) {
        return Err("Invalid server: write only its name, for example smtp.example.com.".into());
    }
    if !address(&from) || to.is_empty() || !to.split(' ').all(address) {
        return Err("Invalid sender or recipient address.".into());
    }
    let mut password = db::text(body, "password");
    if password.is_empty() {
        let saved: Value = serde_json::from_str(&db::setting("mail")?).unwrap_or_default();
        if saved["host"] == host.as_str() && saved["user"] == user.as_str() {
            password = db::text(&saved, "password");
        }
    }
    let mail = json!({ "host": host, "port": port, "user": user, "password": password, "from": from, "to": to });
    let name = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    send_mail(&mail, name.trim(), "Email alerts are set up.").map_err(|x| format!("The test message was not sent, so nothing was saved: {x}"))?;
    db::set_setting("mail", &mail.to_string())
}

/// Percentages above which each resource alerts. 0: never.
pub fn limits() -> Res<Value> {
    let old = db::setting("alert_percent")?.parse::<u32>().unwrap_or(90);
    let get = |key: &str| -> Res<u32> { Ok(db::setting(key)?.parse().unwrap_or(old)) };
    Ok(json!({ "cpu": get("alert_cpu")?, "memory": get("alert_memory")?, "disk": get("alert_disk")? }))
}

pub fn set_limits(body: &Value) -> Res<()> {
    let keys = ["alert_cpu", "alert_memory", "alert_disk"];
    if keys.iter().any(|k| !body[k].as_u64().is_some_and(|p| p == 0 || (10..=100).contains(&p))) {
        return Err("Each alert threshold must be between 10 and 100, or 0 to turn it off.".into());
    }
    for key in keys {
        db::set_setting(key, &body[key].to_string())?;
    }
    Ok(())
}

/// An alert that does not arrive must not break whatever was being done.
pub fn notify(message: &str) {
    if let Err(error) = send(message) {
        eprintln!("runlocal: could not send the alert: {error}");
    }
}

pub fn run_forever() {
    let mut streak: HashMap<String, u32> = HashMap::new();
    let mut revived = HashMap::new();
    let mut minutes = 0;
    let mut cpu = cpu_times();
    std::thread::sleep(Duration::from_secs(5)); // so that the first sample has something to compare with
    loop {
        if minutes % 60 == 5 { // not while the server is still starting
            if let Err(error) = hourly() {
                eprintln!("runlocal: monitoring: {error}");
            }
        }
        minutes += 1;
        if let Err(error) = sample(&mut streak, &mut revived, &mut cpu) {
            eprintln!("runlocal: monitoring: {error}");
        }
        std::thread::sleep(Duration::from_secs(60));
    }
}

fn sample(streak: &mut HashMap<String, u32>, revived: &mut HashMap<String, Vec<Instant>>, before: &mut (u64, u64)) -> Res<()> {
    let s = status()?;
    // The average since the last sample: a moment says little about a minute.
    let times = cpu_times();
    let cpu = busy(std::mem::replace(before, times), times);
    let percent = |used: &str, total: &str| 100.0 * s[used].as_f64().unwrap_or(0.0) / s[total].as_f64().unwrap_or(1.0).max(1.0);
    let (mem, disk) = (percent("mem_used", "mem_total"), percent("disk_used", "disk_total"));
    db::exec("INSERT OR REPLACE INTO metrics VALUES (unixepoch(),?,?,?,?)", params![cpu, mem, disk, s["load"][0].as_f64().unwrap_or(0.0)])?;
    db::exec("DELETE FROM metrics WHERE at < unixepoch()-7*86400", [])?;

    for login in crate::host::security::new_logins()? {
        notify(&login);
    }
    let limits = limits()?;
    let over = |key: &str, value: f64| limits[key].as_f64().is_some_and(|limit| limit > 0.0 && value >= limit);
    let mut checks = vec![
        ("CPU".to_string(), over("cpu", cpu), format!("{cpu:.0}%")),
        ("Memory".into(), over("memory", mem), format!("{mem:.0}%")),
        ("Disk".into(), over("disk", disk), format!("{disk:.0}%")),
    ];
    for service in services()? {
        let (name, mut state) = (db::text(&service, "name"), db::text(&service, "active"));
        // Only what crashed: something stopped on purpose is "inactive".
        if state == "failed" && db::setting("heal")? != "off" && revive(&name, revived.entry(name.clone()).or_default()) {
            state = "active".into();
        }
        checks.push((format!("Service {name}"), state == "failed", state));
    }
    for (name, bad, detail) in checks {
        let count = streak.entry(name.clone()).or_default();
        if bad {
            *count += 1;
            if *count == MINUTES_BEFORE_ALERT {
                notify(&format!("{name}: {detail} for the last {MINUTES_BEFORE_ALERT} minutes."));
            }
        } else {
            if *count >= MINUTES_BEFORE_ALERT {
                notify(&format!("{name}: back to normal ({detail})."));
            }
            *count = 0;
        }
    }
    Ok(())
}

/// Starts a crashed service, unless it keeps crashing.
fn revive(name: &str, tries: &mut Vec<Instant>) -> bool {
    tries.retain(|t| t.elapsed() < Duration::from_secs(3600));
    if tries.len() >= REVIVALS {
        return false;
    }
    tries.push(Instant::now());
    // systemd refuses to start what has crashed several times in a row until its count is cleared.
    let _ = run(&["systemctl", "reset-failed", name]);
    if let Err(error) = run(&["systemctl", "start", name]) {
        eprintln!("runlocal: could not start {name}: {error}");
        return false;
    }
    let _ = db::exec("INSERT INTO events (ip,user,action) VALUES ('','RunLocal',?)", [format!("{name} had crashed: started again")]);
    notify(&format!("{name} had crashed. RunLocal has started it again."));
    true
}

/// What nobody would notice until it is too late. `watch` remembers since when each problem exists.
fn hourly() -> Res<()> {
    tidy()?;
    crate::apps::sweep_backups();
    let now = db::one("SELECT unixepoch() AS t", [])?.map_or(0, |r| r["t"].as_i64().unwrap_or(0));
    let mut problems: Vec<(String, i64)> = crate::host::security::missing_patches()?.into_iter().map(|p| (p, 48)).collect();
    problems.extend(crate::apps::expiring_certificates()?.into_iter().map(|a| (format!("The certificate of {a} expires in less than 14 days"), 0)));
    problems.extend(crate::apps::late_backups()?);
    let (watch, late) = overdue(&serde_json::from_str(&db::setting("watch")?).unwrap_or_default(), problems, now);
    db::set_setting("watch", &json!(watch).to_string())?;
    db::set_setting("late", &json!(late).to_string())?;
    let told = db::setting("late_told")?.parse().unwrap_or(0);
    if late.is_empty() {
        db::set_setting("late_told", "0")?;
    } else if now - told >= 24 * 3600 {
        notify(&format!("Needs attention:\n{}", late.join("\n")));
        db::set_setting("late_told", &now.to_string())?;
    }
    Ok(())
}

/// Each problem comes with the hours it is given to go away by itself.
fn overdue(before: &HashMap<String, i64>, problems: Vec<(String, i64)>, now: i64) -> (HashMap<String, i64>, Vec<String>) {
    let mut watch = HashMap::new();
    let mut late = Vec::new();
    for (problem, hours) in problems {
        let since = before.get(&problem).copied().unwrap_or(now);
        if now - since >= hours * 3600 {
            late.push(problem.clone());
        }
        watch.insert(problem, since);
    }
    (watch, late)
}

pub fn late() -> Value {
    db::setting("late").ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(json!([]))
}

/// One point every 10 minutes is enough for a 24-hour chart.
pub fn history() -> Res<Vec<Value>> {
    db::q("SELECT at/600*600 AS at, round(avg(cpu),1) AS cpu, round(avg(mem),1) AS mem, round(avg(disk),1) AS disk, round(avg(load),2) AS load
        FROM metrics WHERE at > unixepoch()-86400 GROUP BY at/600 ORDER BY 1", [])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_patch_is_late_after_two_days_and_forgotten_once_installed() {
        let patch = || vec![("openssl".to_string(), 48)];
        let (watch, late) = overdue(&HashMap::new(), patch(), 1000);
        assert!(late.is_empty());
        let (watch, late) = overdue(&watch, patch(), 1000 + 47 * 3600);
        assert!(late.is_empty());
        assert_eq!(overdue(&watch, patch(), 1000 + 48 * 3600).1, ["openssl"]);
        let (watch, _) = overdue(&watch, vec![], 1000 + 48 * 3600);
        assert!(watch.is_empty());
        assert_eq!(overdue(&watch, vec![("certificate".into(), 0)], 5).1, ["certificate"]);
    }
}
