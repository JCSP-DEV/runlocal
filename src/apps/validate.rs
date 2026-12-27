//! What is accepted from a request. All of this ends up in configuration read by root.
use super::*;

pub fn valid_name(s: &str) -> bool {
    (2..=30).contains(&s.len()) && s.starts_with(|c: char| c.is_ascii_lowercase()) && !s.ends_with('-')
        && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

pub fn valid_domain(s: &str) -> bool {
    s.len() <= 253 && s.split('.').all(|l| !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-')
        && l.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'))
}

pub fn valid_path(s: &str) -> bool {
    !s.starts_with('/') && s.split('/').all(|p| p != ".." && p != ".")
        && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-/".contains(c))
}

fn valid_repo(s: &str) -> bool {
    (s.starts_with("https://") || s.starts_with("ssh://") || (s.starts_with("git@") && s.contains(':')))
        && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-/:@~+".contains(c))
}

fn valid_branch(s: &str) -> bool {
    !s.is_empty() && !s.starts_with(['-', '/']) && !s.contains("..") && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-/".contains(c))
}

/// Returns the lines clean, as they go into the pool.
fn valid_php_ini(s: &str) -> Res<String> {
    let mut out: Vec<String> = Vec::new();
    for line in s.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with([';', '#'])) {
        let (name, value) = line.split_once('=').map(|(n, v)| (n.trim(), v.trim())).ok_or(format!("PHP options: write \"name = value\" on each line. Not valid: {line}"))?;
        if !PHP_INI.contains(&name) {
            return Err(format!("PHP option not allowed: {name}. You can use: {}.", PHP_INI.join(", ")));
        }
        if value.is_empty() || !value.chars().all(|c| c.is_ascii_alphanumeric() || "._-/+:,".contains(c)) {
            return Err(format!("PHP option {name}: use only letters, numbers and . _ - / + : , in its value."));
        }
        if name == "date.timezone" && !Path::new("/usr/share/zoneinfo").join(value).is_file() {
            return Err(format!("Unknown time zone: {value}. Example: Europe/Madrid."));
        }
        out.retain(|l| !l.starts_with(&format!("{name} = "))); // the last one counts
        out.push(format!("{name} = {value}"));
    }
    Ok(out.join("\n"))
}

/// Response headers, one per line, that end up between quotes in the nginx configuration.
fn valid_headers(s: &str) -> Res<String> {
    let mut out = Vec::new();
    for line in s.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (name, value) = line.split_once(':').map(|(n, v)| (n.trim(), v.trim())).ok_or(format!("Headers: write \"Name: value\" on each line. Not valid: {line}"))?;
        if name.is_empty() || value.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            || !value.chars().all(|c| (' '..='~').contains(&c) && !"\"\\$".contains(c)) {
            return Err(format!("Header not valid: {line}. Its value cannot contain \" \\ $ or accents."));
        }
        out.push(format!("{name}: {value}"));
    }
    Ok(out.join("\n"))
}

/// Which domains redirect to which others, as (from, to).
pub fn www_redirects(a: &App) -> Vec<(String, String)> {
    let domains: Vec<&str> = a.domains.split(' ').collect();
    domains.iter().filter_map(|d| {
        let www = format!("www.{d}");
        domains.contains(&www.as_str()).then_some(())?;
        match a.www.as_str() {
            "add" => Some((d.to_string(), www)),
            "remove" => Some((www, d.to_string())),
            _ => None,
        }
    }).collect()
}

pub fn validate(a: &mut App) -> Res<()> {
    let fail = |m: &str| Err(m.to_string());
    if !valid_name(&a.name) {
        return fail("Invalid name: use 2 to 30 lowercase letters, numbers or hyphens, starting with a letter and not ending with a hyphen.");
    }
    let mut domains: Vec<String> = a.domains.to_lowercase().split([' ', ',', '\n']).filter(|d| !d.is_empty()).map(String::from).collect();
    let mut seen = std::collections::HashSet::new();
    domains.retain(|d| seen.insert(d.clone()));
    if domains.is_empty() {
        return fail("Enter at least one domain.");
    }
    if domains[0].starts_with("*.") {
        return fail("The first domain is the main one, so it cannot be a wildcard.");
    }
    if let Some(bad) = domains.iter().find(|d| !valid_domain(d.strip_prefix("*.").unwrap_or(d))) {
        return Err(format!("Invalid domain: {bad}"));
    }
    for other in db::q("SELECT name, domains FROM apps WHERE id<>?", [a.id])? {
        if let Some(d) = text(&other, "domains").split(' ').find(|d| domains.iter().any(|x| x == d)) {
            return Err(format!("Domain {d} is already used by the app \"{}\".", text(&other, "name")));
        }
    }
    a.domains = domains.join(" ");
    if !["", "add", "remove"].contains(&a.www.as_str()) || (!a.www.is_empty() && www_redirects(a).is_empty()) {
        return fail("To redirect between them, the domain has to be in the list both with and without www.");
    }
    a.headers = valid_headers(&a.headers)?;
    if a.default_app == 1 {
        if let Some(other) = db::one("SELECT name FROM apps WHERE default_app=1 AND id<>?", [a.id])? {
            return Err(format!("\"{}\" is already the default web app. Turn it off there first.", text(&other, "name")));
        }
    }
    if a.redis == 1 && !addons::has_redis() {
        return fail("Redis is not installed. Run this on the server first: sudo runlocal install redis");
    }
    if ![6, 12, 24, 168].contains(&a.backup_every) {
        return fail("Invalid backup frequency: use 6, 12, 24 or 168 hours.");
    }
    a.backup_exclude = a.backup_exclude.split([' ', ',', '\n', '\r']).map(|p| p.trim_matches('/')).filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ");
    a.backup_skip_tables = a.backup_skip_tables.split([' ', ',', '\n', '\r']).filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ");
    if !a.backup_exclude.split_whitespace().all(valid_path) || !a.backup_skip_tables.chars().all(|c| c.is_ascii_alphanumeric() || "_ ".contains(c)) {
        return fail("Backups: write the folders and tables to leave out as plain names separated by spaces.");
    }
    if a.kind != "php" {
        a.php.clear(); // it ends up in a path that root creates
    }
    a.public_path = a.public_path.trim_matches('/').into();
    if !valid_path(&a.public_path) || !a.shared.split_whitespace().all(valid_path) {
        return fail("Invalid path: use letters, numbers, dots, hyphens, underscores and slashes, without a leading / or \"..\".");
    }
    match a.kind.as_str() {
        "php" if !php_installed().contains(&a.php.as_str()) => return fail("That PHP version is not installed. Install it or choose another one."),
        "proxy" if a.port < 1024 || a.port == PANEL_PORT => return fail("Invalid app port: use 1024 or higher, and not the panel's own port."),
        "php" | "static" | "proxy" => {}
        _ => return fail("Unknown app type."),
    }
    let processes = "Idle processes";
    let ranges = [(a.post_mb, 0, 10240, "Form size"), (a.pm_start, 0, 500, processes), (a.pm_min_spare, 0, 500, processes), (a.pm_max_spare, 0, 500, processes), (a.slow_seconds, 0, 3600, "Slow requests"), (a.memory_mb, 32, 8192, "Memory"), (a.upload_mb, 1, 10240, "Upload size"), (a.max_seconds, 5, 3600, "Maximum time"),
        (a.max_children, 1, 500, "PHP processes"), (a.max_requests, 0, 100_000, "Requests per process"), (a.backup_keep, 1, 90, "Backups to keep"), (a.cache_minutes, 0, 10080, "Cache minutes")];
    if let Some((_, low, high, label)) = ranges.iter().find(|(v, low, high, _)| v < low || v > high) {
        return Err(format!("{label}: must be between {low} and {high}."));
    }
    if !["off", "detect", "block"].contains(&a.waf.as_str()) || !["none", "selfsigned", "letsencrypt", "custom"].contains(&a.ssl.as_str()) {
        return fail("Invalid option.");
    }
    if !a.repo.is_empty() && !valid_repo(&a.repo) {
        return fail("Invalid repository: use https://…, ssh://… or git@server:path.");
    }
    if !valid_branch(&a.branch) {
        return fail("Invalid branch name.");
    }
    if !a.db_name.is_empty() && !db_exists(&a.db_name)? {
        return fail("That database does not exist.");
    }
    if !["ondemand", "dynamic", "static"].contains(&a.php_pm.as_str()) {
        return fail("Invalid process manager: use ondemand, dynamic or static.");
    }
    a.php_ini = valid_php_ini(&a.php_ini)?;
    php::validate(a)?;
    if a.waf != "off" && !waf::available() {
        return fail("This system does not have the web firewall for nginx. It comes with Ubuntu 24.04 and Debian 12, and later.");
    }
    waf::validate(a)?;
    phpmyadmin::validate(a)?;
    if a.deploy_script.len() > 20_000 {
        return fail("Text too long: the limit is 20,000 characters.");
    }
    a.deploy_script = a.deploy_script.replace("\r\n", "\n");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_input_that_would_escape_into_config() {
        assert!(valid_name("my-app2") && !valid_name("My") && !valid_name("a;b") && !valid_name("../x") && !valid_name("app-"));
        assert!(valid_domain("myapp.localhost") && !valid_domain("a.com;") && !valid_domain("a..com") && !valid_domain("*.a.com") && !valid_domain("a b"));
        assert!(valid_path("public") && valid_path("") && !valid_path("../etc") && !valid_path("a/../../b") && !valid_path("a;b") && !valid_path("/etc"));
        assert!(valid_repo("git@github.com:me/app.git") && !valid_repo("ext::sh -c id") && !valid_repo("--upload-pack=x") && !valid_repo("/etc"));
        assert!(!valid_branch("--force") && !valid_branch("a b") && valid_branch("feature/x"));
        assert!(backup_path("web", "../../runlocal.db").is_err() && backup_path("..", "a.tar.gz").is_err());
    }

    #[test]
    fn php_options_cannot_escape_or_break_isolation() {
        assert_eq!(valid_php_ini(" max_input_vars = 1\ndate.timezone=Europe/Madrid\r\n; note\n\nmax_input_vars = 5000").unwrap(), "date.timezone = Europe/Madrid\nmax_input_vars = 5000");
        for bad in ["open_basedir = /", "disable_functions = x", "extension = x.so", "auto_prepend_file = /etc/passwd", "session.save_path = /tmp", "precision", "precision =", "precision = 1;", "session.name = ${HOME}", "precision] = 1"] {
            assert!(valid_php_ini(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn headers_cannot_escape_the_nginx_configuration() {
        assert_eq!(valid_headers("Content-Security-Policy:  default-src 'self'; img-src *\r\n\nX-A: b").unwrap(), "Content-Security-Policy: default-src 'self'; img-src *\nX-A: b");
        for bad in ["X-A", "X-A: ", "X A: b", "X-A: b\"; root /", "X-A: $host", "X-A: b\\", "X-A: \u{e9}"] {
            assert!(valid_headers(bad).is_err(), "{bad}");
        }
    }
}
