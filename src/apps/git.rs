//! GitHub and GitLab: with one access token, lists the repositories and prepares each web app's deployment.
use crate::apps::{self, App};
use crate::db::{self, text, Res};
use crate::panel::remote::curl;
use crate::system::*;
use serde_json::{json, Value};

const PROVIDERS: [&str; 2] = ["github", "gitlab"];
/// Pages of 100 repositories, the most recently used first.
const PAGES: usize = 5;

struct Account {
    github: bool,
    api: String,
    token: String,
}

impl Account {
    fn new(provider: &str, url: &str, token: &str) -> Account {
        let github = provider == "github";
        let api = if !github { format!("{url}/api/v4") } else if url == "https://github.com" { "https://api.github.com".into() } else { format!("{url}/api/v3") };
        Account { github, api, token: token.into() }
    }

    fn get(provider: &str) -> Res<Account> {
        let saved: Value = serde_json::from_str(&db::setting(&format!("git_{provider}"))?).map_err(|_| "Connect that account in Settings first.")?;
        Ok(Account::new(provider, &text(&saved, "url"), &text(&saved, "token")))
    }

    fn call(&self, method: &str, path: &str, body: &Value) -> Res<Value> {
        let (url, auth) = (format!("{}/{path}", self.api), format!("Authorization: Bearer {}", self.token));
        let data = body.to_string();
        let mut options = vec![("url", url.as_str()), ("request", method), ("header", &auth), ("header", "User-Agent: runlocal"), ("header", "Accept: application/json"), ("write-out", "\n%{http_code}")];
        if !body.is_null() {
            options.extend([("header", "Content-Type: application/json"), ("data-binary", &data)]);
        }
        let (c, _config) = curl(30, &options)?;
        let out = output(c, None)?;
        let (body, code) = out.rsplit_once('\n').unwrap_or(("", &out));
        let answer: Value = serde_json::from_str(body).unwrap_or_default();
        if code.starts_with('2') {
            return Ok(answer);
        }
        let who = if self.github { "GitHub" } else { "GitLab" };
        // GitHub explains itself in errors[].message; GitLab, in message or error, which can be objects.
        let detail: Vec<String> = [&answer["message"], &answer["error"], &answer["errors"]].into_iter().filter(|v| !v.is_null()).map(|v| v.as_str().map_or(v.to_string(), String::from)).collect();
        Err(match code {
            "401" => format!("{who} rejected the token: it is wrong or has expired."),
            "403" | "404" => format!("{who} did not allow it: check that the token has access to that repository and the permissions listed in Settings. {}", detail.join(" ")),
            _ => format!("{who} answered with error {code}. {}", detail.join(" ").chars().take(400).collect::<String>()),
        })
    }

    fn repo(&self, name: &str) -> String {
        if self.github { format!("repos/{name}") } else { format!("projects/{}", name.replace('/', "%2F")) }
    }
    fn keys(&self, name: &str) -> String {
        format!("{}/{}", self.repo(name), if self.github { "keys" } else { "deploy_keys" })
    }
    fn hooks(&self, name: &str) -> String {
        format!("{}/hooks", self.repo(name))
    }
}

pub fn accounts() -> Res<Value> {
    let mut all = json!({});
    for p in PROVIDERS {
        let saved: Value = serde_json::from_str(&db::setting(&format!("git_{p}"))?).unwrap_or_default();
        all[p] = saved["url"].clone();
    }
    Ok(all)
}

/// Checks the token before saving it. An empty one disconnects the account.
pub fn set_account(body: &Value) -> Res<()> {
    let (provider, token) = (text(body, "provider"), text(body, "token").trim().to_string());
    if !PROVIDERS.contains(&provider.as_str()) {
        return Err("Choose GitHub or GitLab.".into());
    }
    let key = format!("git_{provider}");
    if token.is_empty() {
        return db::set_setting(&key, "");
    }
    let mut url = text(body, "url").trim().trim_end_matches('/').to_string();
    if url.is_empty() {
        url = format!("https://{provider}.com");
    }
    let valid = url.strip_prefix("https://").is_some_and(|h| !h.is_empty() && h.chars().all(|c| c.is_ascii_alphanumeric() || ".-:/_".contains(c)));
    if !valid || !token.chars().all(|c| c.is_ascii_graphic()) {
        return Err("The address must start with https:// and the token cannot have spaces.".into());
    }
    Account::new(&provider, &url, &token).call("GET", "user", &Value::Null)?;
    db::set_setting(&key, &json!({ "url": url, "token": token }).to_string())
}

pub fn repositories() -> Res<Value> {
    let mut list = Vec::new();
    for provider in PROVIDERS {
        let Ok(account) = Account::get(provider) else { continue };
        for page in 1..=PAGES {
            // Maintainers and owners: the only ones who can add keys and webhooks.
            let path = if account.github { format!("user/repos?per_page=100&sort=pushed&page={page}") }
                else { format!("projects?membership=true&min_access_level=40&simple=true&order_by=last_activity_at&per_page=100&page={page}") };
            let answer = account.call("GET", &path, &Value::Null)?;
            let repos = answer.as_array().ok_or("Unreadable list of repositories.")?;
            list.extend(repos.iter().filter(|r| !account.github || r["permissions"]["admin"] != false)
                .map(|r| json!({ "id": format!("{provider}:{}", text(r, if account.github { "full_name" } else { "path_with_namespace" })), "branch": r["default_branch"] })));
            if repos.len() < 100 {
                break;
            }
        }
    }
    Ok(list.into())
}

fn hook_url(a: &App) -> String {
    format!("{}://{}/.runlocal/hook/{}", if a.ssl == "none" { "http" } else { "https" }, a.domains.split(' ').next().unwrap_or(""), a.hook_token)
}

fn same_key(a: &str, b: &str) -> bool {
    let material = |k: &str| k.split_whitespace().nth(1).map(String::from);
    material(a).is_some() && material(a) == material(b)
}

/// Gives the app read access to a repository and makes each push to its branch deploy it.
pub fn connect(name: &str, body: &Value) -> Res<Value> {
    let a = App::get(name)?;
    let link = text(body, "repo");
    let (provider, repo) = link.split_once(':').ok_or("Choose a repository from the list.")?;
    if !PROVIDERS.contains(&provider) || !repo.contains('/') || repo.starts_with('/') || !apps::valid_path(repo) {
        return Err("Choose a repository from the list.".into());
    }
    let account = Account::get(provider)?;
    let found = account.call("GET", &account.repo(repo), &Value::Null)?;
    let url = text(&found, if account.github { "ssh_url" } else { "ssh_url_to_repo" });
    let mut branch = text(body, "branch").trim().to_string();
    if branch.is_empty() {
        branch = text(&found, "default_branch");
    }
    // Saved first: it checks the branch and the address before anything changes outside.
    let old = a.clone();
    // The rest waits for the provider: only this needs the server's configuration.
    let patch = |body: &Value| { let _lock = CONFIG.lock(); apps::patch(name, body) };
    patch(&json!({ "repo": url, "branch": branch }))?;
    // A key can only be in one GitHub repository, and an old webhook would keep deploying.
    disconnect(&old);
    let key = a.quick("head -c 2000 .ssh/id_ed25519.pub", &[], None)?;
    let title = format!("RunLocal: {name}");
    let added = if account.github { json!({ "title": title, "key": key.trim(), "read_only": true }) } else { json!({ "title": title, "key": key.trim(), "can_push": false }) };
    if let Err(error) = account.call("POST", &account.keys(repo), &added) {
        patch(&json!({ "repo": old.repo, "branch": old.branch }))?;
        let before = if old.repo_link.is_empty() { "nothing was changed".into() } else { format!("{name} is no longer connected to {}", old.repo_link) };
        return Err(format!("The deploy key could not be added: {before}. {error}"));
    }
    {
        let _lock = CONFIG.lock();
        db::exec("UPDATE apps SET repo_link=? WHERE id=?", rusqlite::params![link, a.id])?;
    }
    let check = a.ssl != "selfsigned";
    let hook = if account.github {
        json!({ "name": "web", "active": true, "events": ["push"], "config": { "url": hook_url(&a), "content_type": "json", "insecure_ssl": if check { "0" } else { "1" } } })
    } else {
        json!({ "url": hook_url(&a), "push_events": true, "push_events_branch_filter": branch, "enable_ssl_verification": check })
    };
    let hooked = account.call("POST", &account.hooks(repo), &hook);
    Ok(json!({ "warning": hooked.err().map(|x| format!("Connected, but it will not deploy by itself on each push: the webhook could not be created. {x}")) }))
}

/// Takes this app's key and webhook out of its repository. If the provider does not answer, they stay
/// there: the key can only read, and the webhook leads nowhere.
pub fn disconnect(a: &App) {
    let Some((provider, repo)) = a.repo_link.split_once(':') else { return };
    let result = Account::get(provider).and_then(|account| {
        let key = a.quick("head -c 2000 .ssh/id_ed25519.pub", &[], None)?;
        for (list, mine) in [(account.keys(repo), &(|x: &Value| same_key(&text(x, "key"), &key)) as &dyn Fn(&Value) -> bool),
            // The token in the address tells it apart, even if the domain has changed since.
            (account.hooks(repo), &|x: &Value| [&x["config"]["url"], &x["url"]].iter().any(|u| u.as_str().is_some_and(|u| u.ends_with(&format!("/.runlocal/hook/{}", a.hook_token)))))] {
            for item in account.call("GET", &format!("{list}?per_page=100"), &Value::Null)?.as_array().into_iter().flatten().filter(|x| mine(x)) {
                account.call("DELETE", &format!("{list}/{}", item["id"]), &Value::Null)?;
            }
        }
        db::exec("UPDATE apps SET repo_link='' WHERE id=?", [a.id])
    });
    if let Err(error) = result {
        eprintln!("runlocal: could not disconnect {} from {repo}: {error}", a.name);
    }
}

/// Whether a webhook delivery is for this branch. Providers also announce new webhooks and other branches.
pub fn wants(body: &[u8], branch: &str) -> bool {
    let Ok(v) = serde_json::from_slice::<Value>(body) else { return true };
    v.get("zen").is_none() && v["ref"].as_str().is_none_or(|r| r == format!("refs/heads/{branch}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_pushes_to_the_branch_deploy() {
        assert!(wants(b"", "main") && wants(b"{}", "main") && wants(br#"{"ref":"refs/heads/main"}"#, "main"));
        assert!(!wants(br#"{"ref":"refs/heads/dev"}"#, "main") && !wants(br#"{"ref":"refs/tags/main"}"#, "main") && !wants(br#"{"zen":"x","hook_id":1}"#, "main"));
    }

    #[test]
    fn keys_are_compared_without_their_comment() {
        assert!(same_key("ssh-ed25519 AAA me@x", "ssh-ed25519 AAA") && !same_key("ssh-ed25519 AAA", "ssh-ed25519 BBB") && !same_key("", ""));
    }
}
