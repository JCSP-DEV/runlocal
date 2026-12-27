//! phpMyAdmin as a web app: installation, updates and what nginx lets through.
use crate::apps::{self, App};
use crate::db::{text, Res};
use crate::panel::remote;
use crate::system::*;
use crate::apps::wordpress::address;
use serde_json::{json, Value};
use std::fs;
use std::path::Path;

const NAME: &str = "phpmyadmin";
const VERSIONS: &str = "https://www.phpmyadmin.net/home_page/version.json";
const HTPASSWD: &str = "/etc/nginx/runlocal";

pub fn is(a: &App) -> bool {
    a.program == NAME
}

/// It only speaks to MySQL and MariaDB. The one place that decides whether this server can have it.
pub fn available() -> bool {
    ["/usr/sbin/mariadbd", "/usr/sbin/mysqld"].iter().any(|server| Path::new(server).exists())
}

/// Where its files are: the same folder that nginx publishes.
fn folder(a: &App) -> String {
    a.path.clone()
}

/// The defaults of a new one: closed to strangers and with room to import a database.
pub fn prepare(a: &mut App, body: &Value) -> Res<()> {
    if !available() {
        return Err("phpMyAdmin needs MySQL or MariaDB, and this server has neither.".into());
    }
    (a.program, a.kind, a.public_path) = (NAME.into(), "php".into(), String::new());
    (a.upload_mb, a.memory_mb, a.max_seconds) = (256, 512, 300);
    a.php_ini = "max_input_vars = 5000".into(); // rows with many columns are edited in one form
    a.headers = "X-Robots-Tag: noindex, nofollow".into();
    apps::set_visitor_password(a, &text(body, "auth_user"), &text(body, "auth_password"))
}

pub fn validate(a: &App) -> Res<()> {
    if !is(a) {
        return Ok(());
    }
    if a.waf != "off" {
        return Err("The web firewall cannot be used with phpMyAdmin: its job is to send SQL, which is what the firewall blocks. Protect it with a visitor password instead.".into());
    }
    if a.cache_minutes > 0 {
        return Err("The page cache cannot be used with phpMyAdmin: it could show one person the data of another.".into());
    }
    if !a.repo.is_empty() || a.atomic == 1 || !a.public_path.is_empty() {
        return Err("phpMyAdmin is updated from its own page: it cannot have a Git repository, releases or another public folder.".into());
    }
    Ok(())
}

// --- nginx -----------------------------------------------------------------------

/// What goes outside the server block.
pub fn zone(a: &App) -> String {
    if !is(a) || a.auth_user.is_empty() { return String::new(); }
    format!("limit_req_zone $runlocal_guess zone=runlocal_guess_{}:1m rate=20r/m;\n", a.name)
}

/// Guessing the visitor password: 20 requests a minute from each address, except for browsers that already got
/// in, which carry a cookie that nobody else can know. Without it, one page of phpMyAdmin would use them all.
pub fn guard(a: &App) -> String {
    if !is(a) || a.auth_user.is_empty() { return String::new(); }
    let pass = remote::hash(&format!("{}:{}", a.hook_token, a.auth_hash));
    // The first limit is the one every site has: a site with its own does not inherit it.
    format!("    set $runlocal_guess $binary_remote_addr;
    set $runlocal_pass \"runlocal_pass={pass}; Path=/; HttpOnly; SameSite=Lax\";
    if ($cookie_runlocal_pass = \"{pass}\") {{ set $runlocal_guess \"\"; set $runlocal_pass \"\"; }}
    limit_req zone=runlocal_login burst=20 nodelay;
    limit_req zone=runlocal_guess_{} burst=20 nodelay;
    add_header Set-Cookie $runlocal_pass;\n", a.name)
}

/// Only what a browser asks for. The libraries, the configuration and the temporary files do not exist for visitors.
pub fn only_public(a: &App) -> &'static str {
    if !is(a) { return ""; }
    "    location ~ ^/(?!$|(index|url|show_config_errors|js/messages)\\.php$|(js|themes)/|(favicon\\.ico|robots\\.txt)$) { return 404; }\n"
}

// --- Versions ----------------------------------------------------------------------

fn numbers(version: &str) -> Vec<u32> {
    version.split('.').map(|n| n.parse().unwrap_or(0)).collect()
}

/// The newest release that works with that PHP, from what phpmyadmin.net publishes.
/// shortcut: only 5.x, because 6 moves its public files to another folder; adapt `only_public` when it is out.
fn newest(published: &Value, php: &str) -> Option<String> {
    let fits = |range: &str| range.split(',').all(|limit| match (limit.strip_prefix(">="), limit.strip_prefix('<')) {
        (Some(low), _) => numbers(php) >= numbers(low),
        (_, Some(high)) => numbers(php) < numbers(high),
        _ => true,
    });
    // It ends up in an address and in a folder name.
    let clean = |v: &String| v.starts_with("5.") && v.len() < 20 && v.split('.').all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    published["releases"].as_array()?.iter().filter(|r| fits(&text(r, "php_versions"))).map(|r| text(r, "version")).filter(clean).max_by_key(|v| numbers(v))
}

fn latest(a: &App) -> Res<String> {
    let out = output(a.command(20, &["curl", "-fsSL", "--proto", "=https", "--proto-redir", "=https", VERSIONS])?, None).map_err(|x| format!("phpmyadmin.net does not answer: {x}"))?;
    newest(&serde_json::from_str(&out).map_err(|_| "phpmyadmin.net sent an unreadable answer.")?, &a.php)
        .ok_or(format!("There is no phpMyAdmin 5 for PHP {}. Choose another PHP version.", a.php))
}

fn installed(a: &App) -> Res<String> {
    Ok(a.quick("cd \"$1\" && ls | sed -n 's/^RELEASE-DATE-//p' | head -n 1", &[&folder(a)], None)?.trim().into())
}

fn get(name: &str) -> Res<App> {
    let a = App::get(name)?;
    if is(&a) { Ok(a) } else { Err("This web app is not phpMyAdmin.".into()) }
}

pub fn info(name: &str) -> Res<Value> {
    let a = get(name)?;
    let (version, latest) = (installed(&a)?, latest(&a));
    Ok(json!({ "version": version, "problem": latest.as_ref().err(), "new": latest.ok().filter(|l| numbers(l) > numbers(&version)) }))
}

// --- Installation and updates --------------------------------------------------------

/// Whether the sign-in page comes out, asked the way a visitor would.
fn answers(a: &App) -> Res<bool> {
    let _lock = CONFIG.lock();
    let path = format!("{HTPASSWD}/{}.htpasswd", a.name);
    // Only the hash of the visitor password is known, so another one works during the question.
    let (user, password, saved) = (random_hex(), random_hex(), fs::read_to_string(&path).ok());
    let write = |text: &str| write_file(&path, text, 0o640, group_id("www-data")?);
    if let Some(text) = &saved {
        write(&format!("{user}:{{PLAIN}}{password}\n{text}"))?;
    }
    let ask = cmd(70, &["curl", "-skL", "--max-time", "60", "--noproxy", "*", "--connect-to", "::127.0.0.1:", "--location-trusted", "-K", "-", &format!("{}/", address(a))]);
    let page = output(ask, Some(format!("user = \"{user}:{password}\"\n").as_bytes()));
    if let Some(text) = &saved {
        write(text)?;
    }
    Ok(page.is_ok_and(|p| p.contains("name=\"pma_username\"")))
}

fn put(a: &App, version: &str, log: &mut Log) -> Res<()> {
    let mut c = a.bash(include_str!("../scripts/phpmyadmin/install.sh"), &[&folder(a), version])?;
    c.env("RUNLOCAL_CONFIG", include_str!("../scripts/phpmyadmin/config.php"));
    log.exec(c)?;
    // PHP looks for changes in the files it remembers every two seconds.
    std::thread::sleep(std::time::Duration::from_secs(3));
    Ok(())
}

const FORGET_OLD: &str = "rm -rf \"$1.old\"";

pub fn start(a: App) -> Res<Value> {
    start_job(NAME, &format!("Install phpMyAdmin on {}", a.name), &a.name.clone(), move |log| {
        let mut install = || -> Res<()> {
            let version = latest(&a)?;
            put(&a, &version, log)?;
            a.quick(FORGET_OLD, &[&folder(&a)], None)?;
            if !answers(&a)? {
                return Err("phpMyAdmin was installed but does not answer.".into());
            }
            log.line(&format!("phpMyAdmin {version} is ready. Sign in with a user from Databases."));
            Ok(())
        };
        install().inspect_err(|_| {
            log.line("Rolling back what was created…");
            let _ = a.quick(FORGET_OLD, &[&folder(&a)], None);
            let _lock = CONFIG.lock();
            let _ = apps::destroy(&a);
        })
    })
}

/// Replaces the program and keeps its configuration. If it stops answering, the previous one comes back.
pub fn update(name: &str) -> Res<Value> {
    get(name)?;
    let name = name.to_string();
    start_job("phpmyadmin", &format!("Update phpMyAdmin on {name}"), &name.clone(), move |log| {
        let a = get(&name)?; // it may have waited in the queue: read the current data
        let (from, to) = (installed(&a)?, latest(&a)?);
        if numbers(&to) <= numbers(&from) {
            log.line(&format!("phpMyAdmin {from} is already the newest."));
            return Ok(());
        }
        let before = answers(&a)?;
        put(&a, &to, log)?;
        if before && !answers(&a)? {
            log.line("It stopped answering after the update: putting back what was there.");
            a.quick("rm -rf \"$1\" && mv \"$1.old\" \"$1\"", &[&folder(&a)], None)?;
            return Err(format!("phpMyAdmin {to} does not work here, so {from} is back."));
        }
        a.quick(FORGET_OLD, &[&folder(&a)], None)?;
        log.line(&format!("Updated from {from} to {to}."));
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chooses_the_newest_release_that_works() {
        let release = |v: &str, php: &str| json!({ "version": v, "php_versions": php });
        let list = json!({ "releases": [release("6.0.1", ">=8.2"), release("5.2.9", ">=7.2,<8.7"), release("5.2.10", ">=7.2,<8.7"), release("5.3.0", ">=8.1"), release("5.9/../x", ">=5"), release("5.9.0-rc1", ">=5"), release("4.9.11", ">=5.5,<8.0")] });
        assert_eq!(newest(&list, "8.3").as_deref(), Some("5.3.0"));
        assert_eq!(newest(&list, "7.4").as_deref(), Some("5.2.10"));
        assert_eq!(newest(&list, "5.6"), None);
        assert_eq!(newest(&Value::Null, "8.3"), None);
    }

    #[test]
    fn only_phpmyadmin_gets_its_rules() {
        let mut a = App { name: "my-pma".into(), kind: "php".into(), waf: "off".into(), auth_user: "me".into(), auth_hash: "$6$x".into(), hook_token: "t".into(), ..App::default() };
        assert!(zone(&a).is_empty() && guard(&a).is_empty() && only_public(&a).is_empty() && validate(&App { waf: "block".into(), ..a.clone() }).is_ok());
        a.program = NAME.into();
        let config = apps::vhost(&a, &[], false);
        assert!(config.contains("zone=runlocal_guess_my-pma:1m") && config.contains("limit_req zone=runlocal_login") && config.find("return 404").unwrap() < config.find("fastcgi_pass").unwrap(), "{config}");
        assert!(guard(&a) != guard(&App { auth_hash: "$6$y".into(), ..a.clone() }), "a new password makes the old cookies useless");
        assert!(validate(&a).is_ok() && validate(&App { waf: "detect".into(), ..a.clone() }).is_err() && validate(&App { cache_minutes: 1, ..a }).is_err());
    }
}
