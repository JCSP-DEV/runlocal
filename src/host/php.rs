//! PHP versions, and the settings that every web app's PHP-FPM pool starts from.
use crate::apps::{self, App};
use crate::db::{self, e, text, Res};
use crate::system::*;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Last day with security patches from php.net, in the same order as PHP_VERSIONS: https://www.php.net/supported-versions.php
const ENDS: [&str; PHP_VERSIONS.len()] = ["2022-11-28", "2023-11-26", "2025-12-31", "2026-12-31", "2027-12-31", "2028-12-31", "2029-12-31", "2030-12-31"];

/// packages.txt has the same ones, for the version that comes with the panel.
const EXTENSIONS: [&str; 18] = ["fpm", "cli", "mysql", "pgsql", "sqlite3", "curl", "gd", "mbstring", "xml", "zip", "intl", "bcmath", "soap",
    "bz2", "gmp", "opcache", "readline", "redis"];

/// What a web app cannot call unless someone removes it from the list: running programs, leaving its folder
/// through links, signals, changing user, looking up the server's users and listening on ports.
/// Left out because apps need them in web requests: fpassthru (downloads in Laravel), ignore_user_abort and
/// set_time_limit (WordPress), tmpfile, and connecting to other servers.
pub const DISABLED: &str = "exec,passthru,shell_exec,system,proc_open,popen,proc_nice,pcntl_exec,dl,show_source,link,symlink,\
posix_kill,posix_mkfifo,posix_setegid,posix_seteuid,posix_setgid,posix_setpgid,posix_setsid,posix_setuid,\
posix_getpwuid,posix_getpwnam,posix_getgrgid,posix_getgrnam,socket_accept,socket_bind,socket_listen,socket_create_listen,stream_socket_server";

/// Written down in new apps, so that the panel shows them. Older apps keep whatever the server's php.ini says.
pub const NEW_APP: &str = "date.timezone = UTC\nmax_input_time = 60\nmax_input_vars = 1000\nsession.gc_maxlifetime = 1440\nallow_url_fopen = on\nshort_open_tag = off\ndisplay_errors = off";

// --- Versions ----------------------------------------------------------------

fn known(version: &str) -> Res<&'static str> {
    PHP_VERSIONS.into_iter().find(|v| *v == version).ok_or(format!("Available versions: {}", PHP_VERSIONS.join(", ")))
}

/// The server's version: what `php` runs on the command line, and the one new apps start with. Each app keeps its own.
pub fn cli() -> Option<String> {
    fs::canonicalize("/usr/bin/php").ok()?.file_name()?.to_str()?.strip_prefix("php").map(String::from)
}

fn used_by(version: &str) -> Res<Vec<String>> {
    Ok(db::q("SELECT name FROM apps WHERE type='php' AND php=? ORDER BY name", [version])?.iter().map(|a| text(a, "name")).collect())
}

pub fn list() -> Res<Value> {
    let (installed, cli) = (php_installed(), cli());
    PHP_VERSIONS.iter().zip(ENDS).rev().map(|(v, end)| Ok(json!({
        "version": v, "end": end, "installed": installed.contains(v), "default": cli.as_deref() == Some(v), "apps": used_by(v)?,
    }))).collect::<Res<Vec<_>>>().map(Value::from)
}

/// The agent cannot write to /usr, so the console command does the work in a unit of its own.
pub fn install(version: &str) -> Res<Value> {
    let version = known(version)?;
    start_job("php", &format!("Install PHP {version}"), "", move |log| {
        log.exec(apt(3600, &[crate::panel::server::RUNLOCAL, "php", version]))?;
        restore_cli()?;
        // There are only apps already on it when the container was recreated and lost its packages.
        let _lock = CONFIG.lock();
        App::all()?.iter().filter(|a| a.php == version).try_for_each(apps::apply)
    })
}

/// What a new container forgets: the versions that apps use, and the one chosen for the server.
pub fn reinstall_lost() -> Res<()> {
    let installed = php_installed();
    for v in db::q("SELECT php FROM apps WHERE type='php' UNION SELECT value FROM settings WHERE key='php_cli'", [])? {
        let version = text(&v, "php");
        if !installed.contains(&version.as_str()) {
            install(&version)?;
        }
    }
    let _ = restore_cli().inspect_err(|error| eprintln!("runlocal: PHP of the server: {error}")); // no reason not to start
    Ok(())
}

fn restore_cli() -> Res<()> {
    let chosen = db::setting("php_cli")?;
    if !php_installed().contains(&chosen.as_str()) || cli().as_deref() == Some(&chosen) { Ok(()) } else { set_cli(&chosen) }
}

/// Shows the output as it comes: on the console, or in the job that called it.
fn show(mut c: Command) -> Res<()> {
    if c.status().map_err(e)?.success() { Ok(()) } else { Err("Failed. The reason is above.".into()) }
}

fn sources(name: &str) -> Res<Vec<PathBuf>> {
    Ok(fs::read_dir("/etc/apt/sources.list.d").map_err(e)?.flatten().map(|f| f.path()).filter(|p| p.to_string_lossy().contains(name)).collect())
}

/// Its key comes in a package so that it can be renewed.
fn add_repository() -> Res<()> {
    println!("Adding the packages.sury.org repository...");
    show(cmd(300, &["bash", "-euc", "f=$(mktemp --suffix=.deb); trap 'rm -f \"$f\"' EXIT; curl -fsSL --proto =https -o \"$f\" https://packages.sury.org/debsuryorg-archive-keyring.deb; dpkg -i \"$f\"; . /etc/os-release
        echo \"deb [signed-by=/usr/share/keyrings/debsuryorg-archive-keyring.gpg] https://packages.sury.org/php/ $VERSION_CODENAME main\" > /etc/apt/sources.list.d/sury-php.list"]))
}

/// Older versions of RunLocal used ppa:ondrej/php, which has had no security patches since it moved to packages.sury.org.
pub fn leave_old_repository() -> Res<()> {
    let old = sources("ondrej-ubuntu-php")?;
    if old.is_empty() {
        return Ok(());
    }
    if sources("sury")?.is_empty() {
        add_repository()?;
    }
    old.iter().try_for_each(|file| fs::remove_file(file).map_err(e))
}

/// `runlocal php 8.4`. Repeating it adds the extensions that are missing.
pub fn install_now(version: &str) -> Res<()> {
    let (version, before) = (known(version)?, cli());
    if sources("sury")?.is_empty() {
        add_repository()?;
    }
    show(cmd(300, &["apt-get", "update"]))?;
    let wanted = EXTENSIONS.map(|x| format!("php{version}-{x}"));
    let mut search = vec!["apt-cache", "madison"];
    search.extend(wanted.iter().map(String::as_str));
    let found = run(&search)?;
    // The newest version takes a while to get them all, and in some an extension is already part of PHP.
    let (packages, missing): (Vec<String>, Vec<String>) = wanted.into_iter().partition(|p| found.lines().any(|l| l.split('|').next().is_some_and(|n| n.trim() == p)));
    if packages.len() < 2 || !packages[0].ends_with("-fpm") {
        return Err(format!("The repository does not have PHP {version} right now."));
    }
    apt_install(&packages)?;
    // Ubuntu makes the newest version the default, and scripts that nobody has touched would change version.
    if let Some(before) = before.filter(|b| cli().as_ref() != Some(b)) {
        set_cli(&before)?;
    }
    // Normally apt has started it already, but some system images do not let it.
    run(&["systemctl", "enable", "--now", &format!("php{version}-fpm")])?;
    if !missing.is_empty() {
        println!("Not available as packages for this version: {}", missing.join(", "));
    }
    println!("PHP {version} is ready: choose it in each web app's settings.");
    Ok(())
}

pub fn set_cli(version: &str) -> Res<()> {
    if !php_installed().contains(&version) {
        return Err("That PHP version is not installed. Install it first.".into());
    }
    // It also moves the link of the manual page, in /usr.
    output(apt(60, &["update-alternatives", "--set", "php", &format!("/usr/bin/php{version}")]), None)?;
    db::set_setting("php_cli", version)
}

fn removable(version: &str) -> Res<()> {
    let (installed, apps) = (php_installed(), used_by(version)?);
    if !installed.contains(&version) {
        return Err("That PHP version is not installed.".into());
    }
    if !apps.is_empty() {
        return Err(format!("PHP {version} is used by {}. Change their version first.", apps.join(", ")));
    }
    if installed.len() == 1 {
        return Err("It is the only PHP version on the server.".into());
    }
    if cli().as_deref() == Some(version) {
        return Err(format!("PHP {version} is the server's version. Choose another one first."));
    }
    Ok(())
}

pub fn remove(version: &str) -> Res<Value> {
    let version = known(version)?;
    removable(version)?;
    start_job("php", &format!("Remove PHP {version}"), "", move |log| {
        // Held until the end, so that no app moves to it meanwhile.
        let _lock = CONFIG.lock();
        removable(version)?;
        let all = run(&["dpkg-query", "-W", "-f", "${db:Status-Status} ${Package}\n", &format!("php{version}*")])?;
        let mut argv = vec!["apt-get", "-y", "-o", "DPkg::Lock::Timeout=300", "remove"];
        argv.extend(all.lines().filter_map(|l| l.strip_prefix("installed ")));
        log.exec(apt(900, &argv))
    })
}

/// Reloading PHP-FPM for one app restarts the processes of all of them. By default it kills them; like this, they
/// get this long to finish the request they are serving, while the new ones wait.
pub fn let_requests_finish(version: &str) -> Res<()> {
    write_file(&format!("/etc/php/{version}/fpm/pool.d/runlocal.conf"), "; Generated by RunLocal\n[global]\nprocess_control_timeout = 5s\n", 0o644, 0)
}

// --- Settings of a web app -----------------------------------------------------

/// Function names separated by commas, as they go into the pool.
fn valid_disabled(s: &str) -> Res<String> {
    let mut out: Vec<String> = Vec::new();
    for name in s.split([',', ' ', '\n', '\r', '\t']).filter(|n| !n.is_empty()).map(str::to_lowercase) {
        if name.starts_with(|c: char| c.is_ascii_digit()) || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(format!("Disabled functions: write their names separated by commas. Not valid: {name}"));
        }
        if !out.contains(&name) {
            out.push(name);
        }
    }
    let out = out.join(",");
    if out.len() > 5000 { Err("Disabled functions: the list is too long.".into()) } else { Ok(out) }
}

/// Processes in "dynamic": (at the start, fewest idle, most idle). What is 0 comes from the maximum.
fn spare(a: &App) -> (u32, u32, u32) {
    let or = |n: u32, auto: u32| if n > 0 { n } else { auto };
    let quarter = (a.max_children / 4).max(1);
    let min = or(a.pm_min_spare, quarter);
    let max = or(a.pm_max_spare, (a.max_children / 2).max(min));
    (or(a.pm_start, quarter.max(min).min(max)), min, max)
}

pub fn validate(a: &mut App) -> Res<()> {
    a.disable_functions = valid_disabled(&a.disable_functions)?;
    if a.kind != "php" {
        a.post_mb = 0; // only the upload size counts
        return Ok(());
    }
    if a.post_mb > 0 && a.post_mb < a.upload_mb {
        return Err("post_max_size has to be at least as big as upload_max_filesize: the file travels inside the form.".into());
    }
    let (start, min, max) = spare(a);
    if a.php_pm == "dynamic" && !(min <= start && start <= max && max <= a.max_children) {
        return Err(format!("Process manager: the processes at the start ({start}) must be between the fewest ({min}) and the most idle ones ({max}), and none can be over the maximum ({}).", a.max_children));
    }
    if a.redis == 1 && !Path::new(&format!("/etc/php/{}/mods-available/redis.ini", a.php)).exists() {
        return Err(format!("PHP {0} does not have the Redis extension on this server, and this web app uses it. Install PHP {0} again to add it, or choose another version.", a.php));
    }
    Ok(())
}

/// Size limit of a whole request.
pub fn body_mb(a: &App) -> u32 {
    a.post_mb.max(a.upload_mb)
}

pub fn manager(a: &App) -> String {
    let (start, min, max) = spare(a);
    match a.php_pm.as_str() {
        "dynamic" => format!("pm.start_servers = {start}\npm.min_spare_servers = {min}\npm.max_spare_servers = {max}"),
        "static" => String::new(),
        _ => "pm.process_idle_timeout = 30s".into(),
    }
}

/// What the app or its code may change goes as `value`, and what they may not as `admin_value`.
pub fn options(a: &App) -> String {
    let own: Vec<(&str, &str)> = a.php_ini.lines().filter_map(|l| l.split_once(" = ")).collect();
    // The session ones are not `admin`: PHP warns on every page of an app that sets the same thing itself.
    // Ubuntu cleans old sessions only in its own folder, which is not the one apps use: hence the last one.
    let defaults = [("display_errors", "0"), ("session.cookie_httponly", "1"), ("session.use_strict_mode", "1"), ("session.gc_probability", "1")];
    let mut out = format!("php_value[post_max_size] = {}M\n", body_mb(a));
    for (name, value) in defaults.iter().filter(|(name, _)| !own.iter().any(|(n, _)| n == name)).chain(&own) {
        // PHP itself does not let code change this one, but FPM would as a `value`.
        let kind = if *name == "allow_url_fopen" { "admin_value" } else { "value" };
        out += &format!("php_{kind}[{name}] = {value}\n");
    }
    out += "php_admin_value[expose_php] = 0\nphp_admin_value[allow_url_include] = 0\nphp_admin_value[cgi.fix_pathinfo] = 0\n";
    if !a.disable_functions.is_empty() {
        out += &format!("php_admin_value[disable_functions] = {}\n", a.disable_functions);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_comes_with_the_same_extensions() {
        for x in EXTENSIONS {
            assert!(include_str!("../../packages.txt").split_whitespace().any(|p| p == format!("php8.3-{x}")), "{x}");
        }
    }

    #[test]
    fn disabled_functions_cannot_escape_the_pool() {
        assert_eq!(valid_disabled(DISABLED).unwrap(), DISABLED);
        assert_eq!(valid_disabled(" Exec, system\r\nexec,,").unwrap(), "exec,system");
        for bad in ["exec\u{0}", "a;b", "a=b", "a]", "$x", "1x", "caf\u{e9}", "a\"b"] {
            assert!(valid_disabled(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn idle_processes_fit_in_the_maximum() {
        let app = |children, start, min, max| App { php_pm: "dynamic".into(), kind: "php".into(), max_children: children, pm_start: start, pm_min_spare: min, pm_max_spare: max, ..App::default() };
        assert_eq!(spare(&app(8, 0, 0, 0)), (2, 2, 4));
        for children in 1..40 {
            assert!(validate(&mut app(children, 0, 0, 0)).is_ok(), "{children}");
        }
        assert!(validate(&mut app(10, 0, 8, 0)).is_ok() && validate(&mut app(10, 0, 0, 1)).is_err());
        assert!(validate(&mut app(10, 9, 2, 4)).is_err() && validate(&mut app(10, 3, 2, 20)).is_err() && validate(&mut app(50, 20, 10, 30)).is_ok());
    }

    #[test]
    fn code_cannot_undo_the_limits() {
        let a = App { php_ini: "display_errors = on\nallow_url_fopen = off".into(), disable_functions: "exec".into(), upload_mb: 5, ..App::default() };
        let out = options(&a);
        assert!(out.contains("php_admin_value[disable_functions] = exec\n") && out.contains("php_admin_value[allow_url_fopen] = off\n") && out.contains("php_value[post_max_size] = 5M\n"));
        assert_eq!(out.matches("display_errors").count(), 1);
    }
}
