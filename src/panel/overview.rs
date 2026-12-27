//! What the screens about a whole server gather from all its web apps and from the system.
use crate::db::{self, text, Res};
use crate::system::{self, run};
use crate::host::security;
use serde_json::{json, Value};

/// The name the admin gave this server or, until then, its hostname.
pub fn name() -> Res<String> {
    let name = db::setting("server_name")?;
    Ok(if name.is_empty() { std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim().into() } else { name })
}

pub fn valid_name(name: &str) -> Res<&str> {
    let name = name.trim();
    let ok = (1..=60).contains(&name.chars().count()) && !name.contains(char::is_control);
    if ok { Ok(name) } else { Err("Give the server a name of up to 60 characters.".into()) }
}

/// A row in the list of servers.
pub fn summary() -> Res<Value> {
    let (mut s, up) = (system::status()?, security::updates()?);
    let pending = up["pending"].as_array().map_or(&[][..], |p| p);
    s["apps"] = db::one("SELECT COUNT(*) AS n FROM apps", [])?.map_or(0.into(), |r| r["n"].clone());
    s["down"] = db::one("SELECT COUNT(*) AS n FROM apps a JOIN app_uptime u ON u.app_id=a.id WHERE uptime=1 AND maintenance=0 AND fails>1", [])?.map_or(0.into(), |r| r["n"].clone());
    s["pending"] = pending.len().into();
    s["security"] = pending.iter().filter(|p| p["security"] == true).count().into();
    s["reboot_required"] = up["reboot_required"].clone();
    Ok(s)
}

/// The latest lines of one of the logs of the system. Only these: a free name would read any file or unit.
pub fn log(which: &str) -> Res<Value> {
    let journal = |filter: &[&str]| run(&[&["journalctl", "--no-pager", "-q", "-n", "500", "-o", "short-iso"], filter].concat());
    let out = match which {
        "system" => journal(&["-p", "warning"]),
        "nginx" => run(&["bash", "-c", "tail -qn 500 /var/log/nginx/error.log 2>/dev/null || true"]),
        "database" => journal(&["-u", "mariadb", "-u", "mysql", "-u", "postgresql*"]),
        "ssh" => journal(&["-u", "ssh"]),
        "fail2ban" => run(&["bash", "-c", "tail -qn 500 /var/log/fail2ban.log 2>/dev/null || true"]),
        "panel" => journal(&["-u", "runlocal", "-u", "runlocal-web"]),
        _ => return Err("Unknown log.".into()),
    }?;
    Ok(json!(out.lines().collect::<Vec<_>>()))
}

pub fn rename_linked(id: i64, body: &Value) -> Res<()> {
    let name = text(body, "name");
    db::one("UPDATE servers SET name=? WHERE id=? RETURNING id", rusqlite::params![valid_name(&name)?, id])
        .map_err(|_| "A server with that name already exists. Choose another name.")?.ok_or("That server is not linked.")?;
    Ok(())
}
