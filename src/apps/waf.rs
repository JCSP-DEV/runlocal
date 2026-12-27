//! The web firewall of each app: how strict it is, what it leaves out and what it has caught.
use crate::apps::App;
use crate::db::Res;
use crate::system::tail;
use serde_json::{json, Value};

/// Apps that the OWASP rules know, with exceptions so that their admin pages work.
const KNOWN: [&str; 6] = ["", "wordpress", "drupal", "nextcloud", "dokuwiki", "xenforo"];
/// These add up what the others found: they are not a reason by themselves.
const TOTALS: [&str; 4] = ["949110", "959100", "980130", "980140"];

pub fn validate(a: &mut App) -> Res<()> {
    if !(1..=4).contains(&a.waf_level) || !KNOWN.contains(&a.waf_app.as_str()) {
        return Err("Invalid web firewall option.".into());
    }
    let mut ids: Vec<&str> = a.waf_exclude.split([' ', ',', '\n', '\r']).filter(|x| !x.is_empty()).collect();
    ids.sort();
    ids.dedup();
    if let Some(bad) = ids.iter().find(|id| id.len() != 6 || !id.bytes().all(|b| b.is_ascii_digit())) {
        return Err(format!("Rules are numbers with six digits: {bad} is not one."));
    }
    if ids.iter().any(|id| TOTALS.contains(id)) {
        return Err("That rule is the one that blocks: without it the firewall does nothing. Choose “Log only” instead.".into());
    }
    if ids.len() > 100 {
        return Err("Too many ignored rules: the limit is 100.".into());
    }
    a.waf_exclude = ids.join(" ");
    Ok(())
}

pub fn nginx(a: &App) -> String {
    let mut rules = vec![format!("SecAction \"id:900000,phase:1,nolog,pass,t:none,setvar:tx.paranoia_level={}\"", a.waf_level)];
    if !a.waf_app.is_empty() {
        rules.push(format!("SecAction \"id:900130,phase:1,nolog,pass,t:none,setvar:tx.crs_exclusions_{}=1\"", a.waf_app));
    }
    // The defaults reject any upload over 13 MB and any long text: here nginx is the one that sets the limit.
    // The first value that ModSecurity reads wins, so this goes before the file.
    let limit = (u64::from(a.upload_mb) + 1) * 1024 * 1024;
    rules.push(format!("SecRequestBodyLimit {limit}\n        SecRequestBodyNoFilesLimit {limit}"));
    // It reads the inside of uploaded files as if they were requests, and blocks some of them by chance.
    rules.push("SecRule REQUEST_HEADERS:Content-Type \"@beginsWith multipart/form-data\" \"id:900991,phase:1,nolog,pass,t:none,t:lowercase,ctl:ruleRemoveTargetById=921110;REQUEST_BODY\"".into());
    if !a.waf_exclude.is_empty() {
        rules.push(format!("SecRuleRemoveById {}", a.waf_exclude));
    }
    format!("    modsecurity on;\n    modsecurity_rules '\n        {}\n    ';\n    modsecurity_rules_file /etc/nginx/runlocal/waf-{}.conf;\n", rules.join("\n        "), a.waf)
}

/// Ubuntu 22.04 does not have the module for nginx.
pub fn available() -> bool {
    std::path::Path::new("/usr/share/nginx/modules-available/mod-http-modsecurity.conf").exists()
}

/// The rules that requests to this app have matched lately, the most frequent first.
pub fn matches(app: &str) -> Res<Value> {
    let a = App::get(app)?;
    Ok(parse(&tail("/var/log/runlocal/waf.log", 4_000_000), &a.domains).into())
}

/// ModSecurity writes each request as parts between lines such as `---aB3dE5gH---H--`. The visitor writes
/// some of them, but cannot know the code in the middle.
fn parse(log: &str, domains: &str) -> Vec<Value> {
    let ours = |host: &str| {
        let host = host.split(':').next().unwrap_or("").to_lowercase();
        domains.split(' ').any(|d| d == host || d.strip_prefix('*').is_some_and(|end| host.ends_with(end)))
    };
    let mut rules: Vec<Value> = vec![];
    let (mut code, mut part, mut at, mut request, mut host) = ("", "", "", "", "");
    let mut found: Vec<(&str, &str)> = vec![];
    for line in log.lines() {
        let mark = line.strip_prefix("---").and_then(|l| l.strip_suffix("--")).and_then(|l| l.split_once("---")).filter(|(c, p)| p.len() == 1 && (*c == code || (code.is_empty() && *p == "A")));
        if let Some((c, p)) = mark {
            (code, part) = (c, p);
            if p == "Z" {
                let blocked = found.iter().any(|(id, _)| TOTALS.contains(id));
                for (id, msg) in found.drain(..).filter(|(id, _)| ours(host) && !TOTALS.contains(id)) {
                    let i = rules.iter().position(|r| r["rule"] == id).unwrap_or_else(|| {
                        rules.push(json!({ "rule": id, "count": 0 }));
                        rules.len() - 1
                    });
                    let count = rules[i]["count"].as_u64().unwrap_or(0) + 1;
                    let short: String = request.chars().take(200).collect();
                    rules[i] = json!({ "rule": id, "count": count, "message": msg, "last": at, "request": short, "attack": blocked });
                }
                (code, at, request, host) = ("", "", "", "");
            }
            continue;
        }
        match part {
            "A" if at.is_empty() => at = line.split(['[', ']']).nth(1).unwrap_or(""),
            "B" if request.is_empty() => request = line.strip_suffix(" HTTP/1.1").unwrap_or(line),
            "B" if host.is_empty() => if let Some((_, value)) = line.split_once(": ").filter(|(name, _)| name.eq_ignore_ascii_case("host")) {
                host = value;
            },
            "H" if line.starts_with("ModSecurity: ") => {
                // From the end: what comes before includes text from the visitor.
                let Some((start, rest)) = line.rsplit_once("\"] [rev \"") else { continue };
                let id = start.rsplit_once("[id \"").map_or("", |x| x.1);
                let msg = rest.split_once("[msg \"").and_then(|x| x.1.split_once("\"]")).map_or("", |x| x.0);
                if !id.is_empty() && !found.iter().any(|(f, _)| *f == id) {
                    found.push((id, msg));
                }
            }
            _ => {}
        }
    }
    rules.sort_by_key(|r| std::cmp::Reverse(r["count"].as_u64()));
    rules.truncate(50);
    rules
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_what_the_firewall_caught() {
        let entry = |code: &str, host: &str| format!("---{code}---A--\n[22/Dec/2026:22:13:51 +0000] 1.2 127.0.0.1 1 127.0.0.1 80\n---{code}---B--\nGET /?id=1 HTTP/1.1\nHost: {host}\n---{code}---C--\n---forged00---H--\nModSecurity: Warning. [id \"999999\"] [rev \"\"] [msg \"No\"]\n---{code}---H--\nModSecurity: Warning. x [id \"942100\"] [rev \"\"] [msg \"SQL Injection\"] [data \"y\"]\nModSecurity: Access denied [id \"949110\"] [rev \"\"] [msg \"Total\"]\n---{code}---Z--\n\n");
        let log = entry("aaaaaaaa", "a.com") + &entry("bbbbbbbb", "b.com") + &entry("cccccccc", "A.com:80");
        let rules = super::parse(&log, "www.a.com a.com");
        assert_eq!(rules.len(), 1);
        assert!(rules[0]["rule"] == "942100" && rules[0]["count"] == 2 && rules[0]["message"] == "SQL Injection" && rules[0]["request"] == "GET /?id=1" && rules[0]["attack"] == true, "{}", rules[0]);
        assert_eq!(super::parse(&log, "*.com").len(), 1);
        assert!(super::parse(&log, "c.com").is_empty());
    }
}
