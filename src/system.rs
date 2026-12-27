//! Server operations: processes, jobs, services, PHP and firewall.
use crate::db::{self, data, e, Res};
use serde_json::{json, Value};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{chown, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{mpsc, Mutex, OnceLock};

pub const PHP_VERSIONS: [&str; 8] = ["7.4", "8.0", "8.1", "8.2", "8.3", "8.4", "8.5", "8.6"];
pub const PANEL_PORT: u16 = 8443;

// --- Processes -------------------------------------------------------------

/// There is never a shell involved. `timeout` also kills the children when time runs out.
pub fn cmd(seconds: u32, argv: &[&str]) -> Command {
    let mut c = Command::new("timeout");
    c.args(["-k", "5", &seconds.to_string()]).args(argv).stdin(Stdio::null());
    c
}

/// Package operations: the only ones that write to /usr, which the agent itself sees as read-only.
/// They run in a unit of their own, and always with arguments fixed in the code.
pub fn apt(seconds: u32, argv: &[&str]) -> Command {
    let limit = format!("RuntimeMaxSec={seconds}");
    let mut full = vec!["systemd-run", "--quiet", "--wait", "--pipe", "--collect", "-p", &limit, "--setenv=DEBIAN_FRONTEND=noninteractive"];
    full.extend(argv);
    cmd(seconds + 10, &full)
}

fn explain(code: Option<i32>, detail: &str) -> String {
    match code {
        Some(124) | Some(137) => "Canceled: the time limit was exceeded.".into(),
        _ if !detail.trim().is_empty() => detail.trim().chars().take(2000).collect(),
        c => format!("The command failed (exit code {}).", c.unwrap_or(-1)),
    }
}

/// Most output worth keeping in memory: the process may belong to an app and never stop writing.
const MAX_OUTPUT: u64 = 8_000_000;

/// Runs a command and returns its output; on failure, the error is whatever it printed.
/// `input` goes through a pipe: only for short text.
pub fn output(mut c: Command, input: Option<&[u8]>) -> Res<String> {
    if input.is_some() {
        c.stdin(Stdio::piped());
    }
    let mut child = c.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(e)?;
    let reader = |pipe: Option<Box<dyn Read + Send>>| {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(pipe) = pipe {
                let _ = pipe.take(MAX_OUTPUT + 1).read_to_end(&mut buf);
            }
            let _ = tx.send(buf);
        });
        rx
    };
    let stdout = reader(child.stdout.take().map(|p| Box::new(p) as _));
    let stderr = reader(child.stderr.take().map(|p| Box::new(p) as _));
    if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
        // If the process dies before reading it all, its exit code is what matters.
        let _ = stdin.write_all(text);
    }
    let status = child.wait().map_err(e)?;
    // A grandchild may still hold the pipe open: do not wait for it.
    let collect = |rx: mpsc::Receiver<Vec<u8>>| rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap_or_default();
    let (stdout, stderr) = (collect(stdout), collect(stderr));
    if stdout.len() as u64 > MAX_OUTPUT {
        return Err("The command produced too much output.".into());
    }
    let (stdout, stderr) = (String::from_utf8_lossy(&stdout), String::from_utf8_lossy(&stderr));
    if !status.success() {
        return Err(explain(status.code(), if stderr.trim().is_empty() { &stdout } else { &stderr }));
    }
    Ok(stdout.into_owned())
}

pub fn run(argv: &[&str]) -> Res<String> {
    output(cmd(120, argv), None)
}

/// Atomic write. Only for directories owned by root.
pub fn write_file(path: &str, text: &str, mode: u32, gid: u32) -> Res<()> {
    let path = Path::new(path);
    let dir = path.parent().ok_or("Invalid path")?;
    fs::create_dir_all(dir).map_err(e)?;
    let tmp = dir.join(format!(".{}.tmp", path.file_name().unwrap_or_default().to_string_lossy()));
    let _ = fs::remove_file(&tmp);
    let mut f = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp).map_err(e)?;
    f.write_all(text.as_bytes()).map_err(e)?;
    chown(&tmp, Some(0), Some(gid)).map_err(e)?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(mode)).map_err(e)?;
    fs::rename(&tmp, path).map_err(e)
}

pub fn group_id(group: &str) -> Res<u32> {
    run(&["getent", "group", group])?.split(':').nth(2).and_then(|x| x.parse().ok()).ok_or(format!("Group {group} is missing"))
}

pub fn random_hex() -> String {
    let mut b = [0u8; 24];
    getrandom::fill(&mut b).expect("the system provides no random numbers");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

// --- Background jobs -------------------------------------------------------

pub struct Log(File);

impl Log {
    pub fn line(&mut self, text: &str) {
        let _ = writeln!(self.0, "{text}");
    }
    /// The process writes straight to the job log.
    pub fn exec(&mut self, mut c: Command) -> Res<()> {
        let out = self.0.try_clone().map_err(e)?;
        self.exec_to(&mut c, out)
    }
    /// Same, but the output goes to `out` and only the errors to the log.
    pub fn exec_to(&mut self, c: &mut Command, out: File) -> Res<()> {
        let status = c.stdout(out).stderr(self.0.try_clone().map_err(e)?).status().map_err(e)?;
        if status.success() { Ok(()) } else { Err(explain(status.code(), "")) }
    }
    /// To give it to a process that runs at the same time as another one.
    pub fn share(&self) -> Res<File> {
        self.0.try_clone().map_err(e)
    }
}

type Task = Box<dyn FnOnce() + Send>;
static QUEUE: OnceLock<Mutex<mpsc::Sender<Task>>> = OnceLock::new();

/// Configuring nginx, users, etc. from two places at once would break the rollback.
pub static CONFIG: Mutex<()> = Mutex::new(());

pub fn start_queue() -> Res<()> {
    // Whatever was unfinished when the panel stopped will never finish now.
    let lost = db::q("SELECT id, title, status FROM jobs WHERE status IN ('queued','running')", [])?;
    for job in &lost {
        let why = if job["status"] == "queued" { "RunLocal stopped before this began, so nothing was done. Start it again." }
            else { "RunLocal or the server stopped in the middle of this, so it may be half done. Repeat it or, if it saved a backup first, restore that one." };
        if let Ok(file) = job_log(job["id"].as_i64().unwrap_or(0)) {
            Log(file).line(&format!("ERROR: {why}"));
        }
        db::exec("UPDATE jobs SET status='error', finished=CURRENT_TIMESTAMP WHERE id=?", [job["id"].as_i64()])?;
    }
    if !lost.is_empty() {
        let titles: Vec<String> = lost.iter().map(|j| db::text(j, "title")).collect();
        std::thread::spawn(move || crate::monitor::notify(&format!("RunLocal stopped before finishing: {}.", titles.join(", "))));
    }
    tidy()?;
    let (tx, rx) = mpsc::channel::<Task>();
    // shortcut: one job at a time, so two apt runs or two deployments never collide; extend if the queue gets long
    std::thread::spawn(move || rx.into_iter().for_each(|task| task()));
    QUEUE.set(Mutex::new(tx)).map_err(|_| "The queue is already running".into())
}

/// `which` is SQL written in the code.
pub fn forget_jobs(which: &str, params: impl rusqlite::Params) -> Res<()> {
    for old in db::q(&format!("SELECT id FROM jobs WHERE {which}"), params)? {
        let _ = fs::remove_file(data(&format!("jobs/{}.log", old["id"])));
        db::exec("DELETE FROM jobs WHERE id=?", [old["id"].as_i64()])?;
    }
    Ok(())
}

/// Forgets old jobs and events. Every hour, because the agent can go for months without a restart.
pub fn tidy() -> Res<()> {
    forget_jobs("id IN (SELECT id FROM jobs ORDER BY id DESC LIMIT -1 OFFSET 500)", [])?;
    db::exec("DELETE FROM events WHERE id <= (SELECT MAX(id) FROM events) - 5000", []).map(|_| ())
}

fn job_log(id: i64) -> Res<File> {
    OpenOptions::new().create(true).append(true).mode(0o600).open(data(&format!("jobs/{id}.log"))).map_err(e)
}

fn job_done(id: i64, ok: bool) {
    let _ = db::exec("UPDATE jobs SET status=?, finished=CURRENT_TIMESTAMP WHERE id=?", rusqlite::params![if ok { "ok" } else { "error" }, id]);
}

/// A job that does not wait in the queue: for the commands of the console, which are another process.
pub fn logged_job(kind: &str, title: &str, app: &str, f: impl FnOnce(&mut Log) -> Res<()>) -> Res<()> {
    let id = db::exec("INSERT INTO jobs (kind,title,app,status) VALUES (?,?,?,'running')", [kind, title, app])?;
    let mut log = Log(job_log(id)?);
    let result = f(&mut log).inspect_err(|error| log.line(&format!("ERROR: {error}")));
    job_done(id, result.is_ok());
    result
}

pub fn start_job(kind: &str, title: &str, app: &str, f: impl FnOnce(&mut Log) -> Res<()> + Send + 'static) -> Res<Value> {
    let id = db::exec("INSERT INTO jobs (kind,title,app) VALUES (?,?,?)", [kind, title, app])?;
    let file = job_log(id)?;
    let title = title.to_string();
    let task = move || {
        let _ = db::exec("UPDATE jobs SET status='running' WHERE id=?", [id]);
        let mut log = Log(file);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&mut log)))
            .unwrap_or_else(|_| Err("Internal panel error. Check `journalctl -u runlocal`.".into()));
        if let Err(error) = &result {
            log.line(&format!("ERROR: {error}"));
            crate::monitor::notify(&format!("Failed: {title}\n{error}"));
        }
        job_done(id, result.is_ok());
    };
    if kind == "server" {
        // Installing another server takes minutes and touches nothing here: it does not hold up the rest.
        std::thread::spawn(task);
        return Ok(json!({ "job": id }));
    }
    let queue = QUEUE.get().ok_or("The job queue is not running. Restart the panel with `systemctl restart runlocal`.")?;
    queue.lock().unwrap_or_else(|p| p.into_inner()).send(Box::new(task)).map_err(e)?;
    Ok(json!({ "job": id }))
}

pub fn job(id: i64) -> Res<Value> {
    let mut row = db::one("SELECT * FROM jobs WHERE id=?", [id])?.ok_or("That job does not exist.")?;
    row["log"] = tail(&data(&format!("jobs/{id}.log")).to_string_lossy(), 100_000).into();
    Ok(row)
}

pub fn tail(path: &str, bytes: u64) -> String {
    let read = || -> std::io::Result<String> {
        let mut f = File::open(path)?;
        let len = f.metadata()?.len();
        f.seek(SeekFrom::Start(len.saturating_sub(bytes)))?;
        let mut buf = Vec::new();
        f.read_to_end(&mut buf)?;
        Ok(String::from_utf8_lossy(&buf).into_owned())
    };
    read().unwrap_or_default()
}

// --- Status and services ---------------------------------------------------

pub fn cores() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// Percentage of the time between two readings that the server was busy.
pub fn busy(before: (u64, u64), after: (u64, u64)) -> f64 {
    let share = 1.0 - after.1.saturating_sub(before.1) as f64 / after.0.saturating_sub(before.0).max(1) as f64;
    (share * 1000.0).round() / 10.0
}

fn meminfo(key: &str) -> u64 {
    let info = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    info.lines().find(|l| l.starts_with(key)).and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok()).unwrap_or(0) * 1024
}

pub fn memory_total() -> u64 {
    meminfo("MemTotal:")
}

pub fn cpu_times() -> (u64, u64) {
    let stat = fs::read_to_string("/proc/stat").unwrap_or_default();
    let v: Vec<u64> = stat.lines().next().unwrap_or("").split_whitespace().skip(1).take(8).filter_map(|x| x.parse().ok()).collect();
    (v.iter().sum(), v.iter().skip(3).take(2).sum())
}

pub fn status() -> Res<Value> {
    // Nothing measured yet in the first seconds after starting.
    let cpu = crate::monitor::usage::server_cpu().unwrap_or_else(|| {
        let before = cpu_times();
        std::thread::sleep(std::time::Duration::from_millis(250));
        busy(before, cpu_times())
    });
    let (free, total) = (meminfo("MemAvailable:"), memory_total());
    let df = run(&["df", "-B1", "--output=used,avail", "/home"])?;
    let disk: Vec<u64> = df.lines().nth(1).unwrap_or("").split_whitespace().filter_map(|x| x.parse().ok()).collect();
    let (used, avail) = (disk.first().copied().unwrap_or(0), disk.get(1).copied().unwrap_or(0));
    let first = |path: &str, n: usize| -> Vec<f64> {
        fs::read_to_string(path).unwrap_or_default().split_whitespace().take(n).filter_map(|x| x.parse().ok()).collect()
    };
    let release = fs::read_to_string("/etc/os-release").unwrap_or_default();
    let os = release.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=")).unwrap_or("").trim_matches('"');
    Ok(json!({
        "os": os,
        "hostname": fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim(),
        "cpu": cpu,
        "cores": cores(),
        "load": first("/proc/loadavg", 3),
        "uptime": first("/proc/uptime", 1).first(),
        "mem_used": total.saturating_sub(free), "mem_total": total,
        "disk_used": used, "disk_total": used + avail,
    }))
}

/// Otherwise it is Ubuntu.
pub fn is_debian() -> bool {
    std::fs::read_to_string("/etc/os-release").is_ok_and(|os| os.lines().any(|l| l == "ID=debian"))
}

pub fn php_installed() -> Vec<&'static str> {
    PHP_VERSIONS.into_iter().filter(|v| Path::new(&format!("/usr/sbin/php-fpm{v}")).exists()).collect()
}

pub fn services() -> Res<Vec<Value>> {
    let mut names = vec!["nginx".to_string()];
    names.extend(crate::host::database::service());
    names.extend(php_installed().iter().map(|v| format!("php{v}-fpm")));
    names.extend(crate::db::q("SELECT name FROM apps WHERE redis=1", [])?.iter().map(|a| format!("runlocal-redis@{}", crate::db::text(a, "name"))));
    names.extend(["cron", "ssh", "fail2ban"].map(String::from));
    let mut list = Vec::new();
    for name in names {
        let show = run(&["systemctl", "show", &name, "-p", "LoadState,ActiveState,MemoryCurrent"])?;
        let get = |key: &str| show.lines().find_map(|l| l.strip_prefix(key)).unwrap_or("");
        if get("LoadState=") == "loaded" {
            // Without memory accounting, systemd returns "[not set]" or u64::MAX.
            let memory = get("MemoryCurrent=").parse::<u64>().ok().filter(|m| *m != u64::MAX);
            list.push(json!({ "name": name, "active": get("ActiveState="), "memory": memory }));
        }
    }
    Ok(list)
}

pub fn service_action(name: &str, action: &str) -> Res<()> {
    if !["start", "stop", "restart"].contains(&action) || !services()?.iter().any(|s| s["name"] == name) {
        return Err("Invalid service or action.".into());
    }
    run(&["systemctl", action, name]).map(|_| ())
}

pub fn reload_service(name: &str) -> Res<()> {
    // While building the Docker image, systemd is not running and there is nothing to reload.
    if !Path::new("/run/systemd/system").is_dir() {
        return Ok(());
    }
    run(&["systemctl", "reload-or-restart", name]).map(|_| ())
}

/// Only for console commands: it shows what it does.
pub fn apt_install(packages: &[String]) -> Res<()> {
    let mut argv = vec!["env", "DEBIAN_FRONTEND=noninteractive", "apt-get", "install", "-y", "--no-install-recommends", "-o", "DPkg::Lock::Timeout=300"];
    argv.extend(packages.iter().map(String::as_str));
    let status = cmd(1800, &argv).status().map_err(e)?;
    if status.success() { Ok(()) } else { Err(explain(status.code(), "")) }
}

/// Directory with a `php` of this version, to put first in each app's PATH.
pub fn php_path(version: &str) -> Res<String> {
    if version.is_empty() {
        return Ok(String::new());
    }
    // What `check` receives has not always been validated, and this is a path that root creates.
    if !PHP_VERSIONS.contains(&version) {
        return Err("That PHP version does not exist.".into());
    }
    let dir = format!("/etc/runlocal/php/{version}");
    fs::create_dir_all(&dir).map_err(e)?;
    let link = format!("{dir}/php");
    if fs::symlink_metadata(&link).is_err() {
        std::os::unix::fs::symlink(format!("/usr/bin/php{version}"), link).map_err(e)?;
    }
    Ok(dir + ":")
}

// --- Firewall --------------------------------------------------------------

fn ufw_rules() -> Res<Vec<String>> {
    Ok(run(&["ufw", "show", "added"])?.lines().filter_map(|l| l.strip_prefix("ufw ")).map(String::from).collect())
}

pub fn firewall() -> Res<Value> {
    Ok(json!({ "active": run(&["ufw", "status"])?.contains("Status: active"), "rules": ufw_rules()? }))
}

pub fn firewall_toggle(on: bool) -> Res<()> {
    if !on {
        return run(&["ufw", "disable"]).map(|_| ());
    }
    // If the SSH port cannot be determined, better not to enable it than to lock someone out of their server.
    fs::create_dir_all("/run/sshd").map_err(e)?;
    let sshd = run(&["sshd", "-T"])?;
    let mut ports: Vec<String> = sshd.lines().filter_map(|l| l.strip_prefix("port ")).map(String::from).collect();
    ports.extend(["80".into(), "443".into(), PANEL_PORT.to_string()]);
    for port in ports {
        run(&["ufw", "allow", &format!("{port}/tcp")])?;
    }
    run(&["ufw", "--force", "enable"]).map(|_| ())
}

pub fn firewall_add(action: &str, port: u16, proto: &str, source: &str) -> Res<()> {
    if !["allow", "deny"].contains(&action) || !["tcp", "udp"].contains(&proto) {
        return Err("Invalid rule: use allow or deny, and tcp or udp.".into());
    }
    let port_s = port.to_string();
    if source.is_empty() {
        return run(&["ufw", action, &format!("{port}/{proto}")]).map(|_| ());
    }
    let ip = source.split('/').next().unwrap_or("");
    if ip.parse::<std::net::IpAddr>().is_err() || source.split('/').nth(1).is_some_and(|m| m.parse::<u8>().is_err()) {
        return Err("The source must be an IP address or a network, for example 203.0.113.0/24.".into());
    }
    run(&["ufw", action, "from", source, "to", "any", "port", &port_s, "proto", proto]).map(|_| ())
}

pub fn firewall_delete(rule: &str) -> Res<()> {
    if !ufw_rules()?.iter().any(|r| r == rule) {
        return Err("That rule no longer exists.".into());
    }
    let mut argv = vec!["ufw", "--force", "delete"];
    argv.extend(rule.split_whitespace());
    run(&argv).map(|_| ())
}
