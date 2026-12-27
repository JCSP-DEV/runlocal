//! The nginx configs that an admin adds to a web app. Each one has a type, which decides where it goes in the
//! generated site (see `apps::vhost`), as in RunCloud.
use crate::apps::{self, App};
use crate::apps::check::{self, Problem};
use crate::db::{self, text, Res};
use rusqlite::params;
use serde::Serialize;
use serde_json::{json, Value};

/// Type, kinds of app that have that place, and what it is for.
pub const TYPES: [(&str, &str, &str); 9] = [
    ("location.http", "php static proxy", "Outside the site, just before its server block: map, geo, upstream and limit zones. All the sites share this level, so start the names with {{webapp_var}}."),
    ("headers", "php static proxy", "In the server block, after the headers of the panel. One with the same name replaces the panel's."),
    ("location.main-before", "php static proxy", "In the server block, before the location blocks of the panel. Between regular expressions the first match wins, so rules here come first."),
    ("location.root", "php static proxy", "Inside location /, which receives everything that no other block takes. What you set here replaces the same setting of the panel, try_files for example."),
    ("location.favicon", "php static proxy", "Inside a block only for /favicon.ico, created when there is a config of this type."),
    ("location.html", "php static proxy", "Inside a block only for .html files, created when there is a config of this type."),
    ("location.static", "php static proxy", "Inside a block only for styles, scripts, images, fonts and other static files, created when there is a config of this type."),
    ("location.proxy", "php proxy", "Inside the blocks that hand the request to PHP or to the port of your app: buffers, timeouts and the like. What you set here replaces the same setting of the panel."),
    ("location.main", "php static proxy", "In the server block, after the location blocks of the panel. The place for most things."),
];
/// The blocks that only exist when there is something to put in them.
pub const OPTIONAL: [(&str, &str); 3] = [("location.favicon", "= /favicon.ico"), ("location.html", r"~* \.html?$"),
    ("location.static", r"~* \.(css|js|mjs|map|jpe?g|png|gif|webp|avif|svg|ico|bmp|woff2?|ttf|otf|eot|mp3|mp4|webm|ogg|pdf|wasm|zip|gz|rar)$")];
/// What can go outside the server block. Anything else there would change every site.
const HTTP: [&str; 7] = ["map", "geo", "split_clients", "upstream", "limit_req_zone", "limit_conn_zone", "log_format"];
const LOGIN_LIMIT: &str = "limit_req zone=runlocal_login burst=20 nodelay;";
const LIMIT: usize = 20_000;

#[derive(Clone, Default, Serialize)]
pub struct Config {
    pub id: i64,
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub text: String,
    pub enabled: bool,
    /// Empty: now, when it is stored.
    pub updated: String,
}

impl Config {
    fn read(v: &Value, old: Config) -> Config {
        let or = |key: &str, old: String| v[key].as_str().map_or(old, String::from);
        Config { id: old.id, name: or("name", old.name).trim().into(), kind: or("type", old.kind), text: or("text", old.text).replace("\r\n", "\n"),
            enabled: v["enabled"].as_bool().or(v["enabled"].as_i64().map(|n| n != 0)).unwrap_or(old.enabled), updated: String::new() }
    }
    pub fn title(&self) -> String {
        format!("{}.{}", self.kind, self.name)
    }
    fn marker(&self) -> String {
        format!("# Config {}", self.title())
    }
}

// --- Reading nginx's own syntax ----------------------------------------------------

struct Directive {
    line: usize,
    depth: usize,
    args: Vec<String>,
}

impl Directive {
    fn name(&self) -> &str {
        &self.args[0]
    }
    fn arg(&self, n: usize) -> &str {
        self.args.get(n).map_or("", String::as_str)
    }
    /// Two directives with the same key cannot be in the same block, or the second one replaces the first.
    fn key(&self) -> String {
        match self.name() {
            "add_header" | "proxy_set_header" | "fastcgi_param" | "include" => format!("{} {}", self.name(), self.arg(1).to_lowercase()),
            name => name.into(),
        }
    }
}

/// Splits the text into directives just as nginx does (ngx_conf_read_token), so that a `}` in a comment or between
/// quotes does not count and one that would close the site's own block is found.
fn parse(text: &str) -> Result<Vec<Directive>, Problem> {
    let fail = |line: usize, what: &str| Err(Problem { line: Some(line), text: what.into() });
    let (mut out, mut args, mut open): (Vec<Directive>, Vec<String>, Vec<usize>) = (vec![], vec![], vec![]);
    let (mut line, mut start) = (1, 1);
    let mut chars = text.chars().peekable();
    while let Some(&c) = chars.peek() {
        if args.is_empty() {
            start = line;
        }
        match c {
            '\n' => { line += 1; chars.next(); }
            ' ' | '\t' | '\r' => { chars.next(); }
            '#' => while chars.next_if(|c| *c != '\n').is_some() {},
            ';' | '{' => {
                chars.next();
                if args.is_empty() {
                    return fail(line, &format!("There is a {c} with nothing before it."));
                }
                out.push(Directive { line: start, depth: open.len(), args: std::mem::take(&mut args) });
                if c == '{' {
                    open.push(start);
                }
            }
            '}' => {
                chars.next();
                if !args.is_empty() {
                    return fail(start, "A ; is missing at the end of this directive.");
                }
                if open.pop().is_none() {
                    return fail(line, "This } closes a block that was not opened here. It would end the site's own block.");
                }
            }
            '"' | '\'' => {
                let (from, mut word) = (line, String::new());
                chars.next();
                loop {
                    let Some(next) = chars.next() else { return fail(from, "These quotes are never closed.") };
                    line += (next == '\n') as usize;
                    match next {
                        '\\' => { word.push(next); if let Some(after) = chars.next() { line += (after == '\n') as usize; word.push(after); } }
                        _ if next == c => break,
                        _ => word.push(next),
                    }
                }
                args.push(word);
                if chars.peek().is_some_and(|c| !" \t\r\n;{)".contains(*c)) {
                    return fail(line, "After closing quotes there has to be a space or a ;");
                }
            }
            _ => {
                let (mut word, mut variable) = (String::new(), false);
                while let Some(&c) = chars.peek() {
                    if " \t\r\n;".contains(c) || (c == '{' && !variable) {
                        break;
                    }
                    word.push(c);
                    chars.next();
                    if c == '\\' {
                        if let Some(after) = chars.next() {
                            line += (after == '\n') as usize;
                            word.push(after);
                        }
                    }
                    variable = c == '$' || (c == '{' && variable);
                }
                args.push(word);
            }
        }
    }
    if !args.is_empty() {
        return fail(start, "A ; is missing at the end of this directive.");
    }
    if let Some(from) = open.pop() {
        return fail(from, "The block that starts here is never closed: a } is missing.");
    }
    Ok(out)
}

/// The texts were checked before they were stored, except those that come from an older version.
fn top(text: &str) -> Vec<Directive> {
    parse(text).unwrap_or_default().into_iter().filter(|d| d.depth == 0).collect()
}

// --- Generating the site -----------------------------------------------------------

/// Written in the config as they are, and replaced in the generated site: clones and changes of domain just work.
pub fn variables(a: &App) -> [(&'static str, String); 5] {
    [("{{webapp_name}}", a.name.clone()), ("{{webapp_var}}", a.name.replace('-', "_")), ("{{webapp_path}}", a.path.clone()),
        ("{{domain}}", a.domains.split(' ').next().unwrap_or("").into()), ("{{port}}", a.port.to_string())]
}

fn expand(text: &str, a: &App) -> String {
    variables(a).iter().fold(text.to_string(), |text, (name, value)| text.replace(name, value))
}

pub struct Site<'a> {
    a: &'a App,
    configs: &'a [Config],
}

impl<'a> Site<'a> {
    pub fn new(a: &'a App, configs: &'a [Config]) -> Self {
        Site { a, configs }
    }
    fn of(&self, kinds: &'a [&str]) -> impl Iterator<Item = &'a Config> + use<'a> {
        self.configs.iter().filter(move |c| c.enabled && kinds.contains(&c.kind.as_str()))
    }
    pub fn has(&self, kind: &str) -> bool {
        self.configs.iter().any(|c| c.enabled && c.kind == kind)
    }
    /// The configs of these types, whole and on their own lines, so that each line can be found again in an error.
    pub fn insert(&self, kinds: &'a [&str]) -> String {
        self.of(kinds).map(|c| format!("    {}\n{}\n", c.marker(), expand(&c.text, self.a).trim_end())).collect()
    }
    fn keys(&self, kinds: &'a [&str]) -> Vec<String> {
        self.of(kinds).flat_map(|c| top(&expand(&c.text, self.a))).map(|d| d.key()).collect()
    }
    /// Names in lower case of the headers that the configs send from the server block.
    pub fn headers(&self) -> Vec<String> {
        self.keys(&["headers", "location.main-before", "location.main"]).iter().filter_map(|k| Some(k.strip_prefix("add_header ")?.to_string())).collect()
    }
    /// The add_header lines of the configs in the server block.
    pub fn server_headers(&self) -> String {
        let quote = |s: &String| if s.contains('"') { format!(" '{s}'") } else { format!(" \"{s}\"") };
        self.of(&["headers", "location.main-before", "location.main"]).flat_map(|c| top(&expand(&c.text, self.a))).filter(|d| d.name() == "add_header")
            .map(|d| format!("    add_header{};\n", d.args[1..].iter().map(quote).collect::<String>())).collect()
    }
    /// nginx forgets the limits of the outer level when there is one in the server block, and that includes ours on sign-in forms.
    pub fn login_limit(&self) -> String {
        let kinds = &["headers", "location.main-before", "location.main"];
        if self.keys(kinds).iter().any(|k| k == "limit_req") && !self.of(kinds).any(|c| c.text.contains("runlocal_login")) { format!("    {LOGIN_LIMIT}\n") } else { String::new() }
    }
    /// A block of the panel with the configs of some types inside. `own` has one directive per line.
    pub fn block(&self, place: &str, kinds: &'a [&str], own: &str, headers: &str) -> String {
        let keys = self.keys(kinds);
        let kept: String = own.lines().filter(|l| !top(l).first().is_some_and(|d| keys.contains(&d.key()))).map(|l| format!("        {}\n", l.trim())).collect();
        // A single add_header in a block makes nginx forget all those of the server block, so they are repeated.
        let sent: Vec<&str> = keys.iter().filter_map(|k| k.strip_prefix("add_header ")).collect();
        let repeated: String = if sent.is_empty() { String::new() } else { headers.lines().filter(|l| !top(l).first().is_some_and(|d| keys.contains(&d.key()))).map(|l| format!("    {l}\n")).collect() };
        format!("    location {place} {{\n{kept}{repeated}{}    }}\n", self.insert(kinds))
    }
}

/// Turns nginx's error about the generated site into one about what the user wrote: which config and which line.
pub fn problem(error: &str, path: &str, site: &str, configs: &[Config]) -> (Option<usize>, Problem) {
    let line = error.lines().find(|l| l.contains("[emerg]")).unwrap_or(error).trim();
    let what = line.split_once("[emerg] ").map_or(line, |(_, w)| w).trim_start_matches(|c: char| c.is_ascii_digit() || "#: ".contains(c)); // the process number
    let Some((what, after)) = what.rsplit_once(&format!(" in {path}:")) else { return (None, Problem { line: None, text: what.into() }) };
    let Ok(number) = after.trim().parse::<usize>() else { return (None, Problem { line: None, text: what.into() }) };
    for (i, c) in configs.iter().enumerate().filter(|(_, c)| c.enabled) {
        // Some types appear in more than one block.
        for (at, _) in site.lines().enumerate().filter(|(_, l)| l.trim() == c.marker()) {
            if let Some(n) = number.checked_sub(at + 1).filter(|n| (1..=c.text.trim_end().lines().count()).contains(n)) {
                return (Some(i), Problem { line: Some(n), text: what.into() });
            }
        }
    }
    (None, Problem { line: None, text: what.into() })
}

// --- Checking ----------------------------------------------------------------------

/// Variables that a config creates for every site of the server.
fn created(directives: &[Directive]) -> impl Iterator<Item = &Directive> {
    directives.iter().filter(|d| d.depth == 0 && ["map", "geo", "split_clients"].contains(&d.name()))
}

/// What nginx would accept and still harm this site or the others.
fn rules(a: &App, c: &Config) -> Result<Vec<Directive>, Problem> {
    let fail = |line, text: String| Err(Problem { line, text });
    if c.text.trim().is_empty() || c.text.len() > LIMIT {
        return fail(None, "Write some directives, up to 20,000 characters.".into());
    }
    if let Some(n) = c.text.lines().position(|l| l.chars().any(|c| c.is_control() && c != '\t')) {
        return fail(Some(n + 1), "This line has characters that cannot be seen.".into());
    }
    let whole = expand(&c.text, a);
    if let Some((n, _)) = whole.lines().enumerate().find(|(_, l)| l.contains("{{")) {
        return fail(Some(n + 1), format!("Unknown variable. You can use: {}.", variables(a).map(|(name, _)| name).join(", ")));
    }
    let directives = parse(&whole)?;
    if directives.is_empty() {
        return fail(None, "There are only comments here.".into());
    }
    for d in &directives {
        let what = match (d.name(), c.kind.as_str()) {
            (name, "location.http") if d.depth == 0 && !HTTP.contains(&name) => format!("{name} cannot go outside the site, where it would affect all the others. Only these can: {}.", HTTP.join(", ")),
            ("listen" | "server_name", _) => format!("{} belongs to the panel: domains are changed in General and HTTPS in its own page.", d.name()),
            ("location", _) if d.depth == 0 && d.args[1..] == ["/"] && !in_block(&c.kind) => "The site already has a location / block. Use the type location.root to add to it.".into(),
            _ => continue,
        };
        return fail(Some(d.line), what);
    }
    if c.kind == "location.http" {
        if let Some(d) = created(&directives).find(|d| d.args[d.args.len() - 1].starts_with("$runlocal_")) {
            return fail(Some(d.line), "Variables that start with $runlocal_ belong to the panel.".into());
        }
    }
    Ok(directives)
}

fn in_block(kind: &str) -> bool {
    !["location.http", "headers", "location.main-before", "location.main"].contains(&kind)
}

/// Things that work and are probably not what was meant.
fn warnings(a: &App, c: &Config, directives: &[Directive]) -> Vec<Problem> {
    let mut out = vec![];
    for (i, d) in directives.iter().enumerate() {
        let inside = || directives[i + 1..].iter().take_while(|x| x.depth > d.depth);
        let what = match d.name() {
            "add_header" if d.depth > 0 => "An add_header inside a block cancels there the security headers of the site. A config of type headers does not.",
            "limit_req" if (d.depth > 0 || in_block(&c.kind)) && !c.text.contains("runlocal_login") => "A limit_req inside a block cancels there the limit that the panel puts on sign-in forms. In the server block (location.main) it does not.",
            "disable_symlinks" => "This changes what stops the site from showing files of other users through links.",
            "location" if a.kind == "php" && d.arg(1) == "^~" && !inside().any(|x| ["fastcgi_pass", "proxy_pass", "return", "rewrite", "deny", "internal", "location"].contains(&x.name())) =>
                "With ^~, the .php files in here are not run: visitors would download their code.",
            _ => continue,
        };
        out.push(Problem { line: Some(d.line), text: what.into() });
    }
    out
}

/// Problems and warnings, each with the position in `all` of its config.
type Found = Vec<(Option<usize>, Problem)>;

fn review(a: &App, all: &[Config], changed: &[usize]) -> Res<(Found, Found)> {
    let (mut problems, mut notes): (Found, Found) = (vec![], vec![]);
    let others = db::q("SELECT c.text, a.name FROM nginx_configs c JOIN apps a ON a.id=c.app_id WHERE c.type='location.http' AND c.app_id<>?", [a.id])?;
    let mut taken: Vec<(String, String)> = vec![];
    for row in &others {
        let owner = App::get(&text(row, "name"))?;
        taken.extend(created(&parse(&expand(&text(row, "text"), &owner)).unwrap_or_default()).map(|d| (d.args[d.args.len() - 1].clone(), owner.name.clone())));
    }
    for &i in changed {
        let c = &all[i];
        let mut bad = |line, text: String| problems.push((Some(i), Problem { line, text }));
        if c.name.is_empty() || c.name.len() > 60 || !c.name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_-".contains(c)) {
            bad(None, "Invalid name: use up to 60 lowercase letters, numbers, hyphens and underscores.".into());
        }
        if !TYPES.iter().any(|(t, kinds, _)| *t == c.kind && kinds.contains(&a.kind)) {
            bad(None, "This web app has no place for that type of config.".into());
        }
        if all.iter().enumerate().any(|(j, o)| j != i && o.title() == c.title()) {
            bad(None, format!("There is already a config called {}. Choose another name.", c.title()));
        }
        if !c.enabled {
            continue;
        }
        match rules(a, c) {
            Err(problem) => problems.push((Some(i), problem)),
            Ok(directives) => {
                // nginx would not complain: the last one would win, on both sites.
                if let Some((d, owner)) = created(&directives).filter(|_| c.kind == "location.http").find_map(|d| Some((d, &taken.iter().find(|(v, _)| *v == d.args[d.args.len() - 1])?.1))) {
                    bad(Some(d.line), format!("{} already exists in the web app {owner}. Start its name with {{{{webapp_var}}}}.", d.args[d.args.len() - 1]));
                }
                notes.extend(warnings(a, c, &directives).into_iter().map(|p| (Some(i), p)));
            }
        }
    }
    if problems.is_empty() {
        problems.extend(check::nginx(a, all)?);
    }
    Ok((problems, notes))
}

fn explain(all: &[Config], (config, problem): &(Option<usize>, Problem)) -> String {
    match (config, problem.line) {
        (Some(i), Some(n)) => format!("{}, line {n}: {}", all[*i].title(), problem.text),
        (Some(i), None) => format!("{}: {}", all[*i].title(), problem.text),
        _ => problem.text.clone(),
    }
}

/// For the changes in other options of the app, which can clash with a config.
pub fn review_app(a: &App) -> Res<Option<Problem>> {
    let all = load(a.id)?;
    Ok(check::nginx(a, &all)?.map(|found| Problem { line: None, text: explain(&all, &found) }))
}

// --- Data and routes ---------------------------------------------------------------

pub fn load(app: i64) -> Res<Vec<Config>> {
    let rows = db::q("SELECT * FROM nginx_configs WHERE app_id=? ORDER BY name", [app])?;
    Ok(rows.iter().map(|r| Config { updated: text(r, "updated"), ..Config::read(r, Config { id: r["id"].as_i64().unwrap_or(0), ..Config::default() }) }).collect())
}

/// Stores the whole list and applies it; if nginx rejects it, puts back the previous one.
fn save(a: &App, all: &[Config]) -> Res<()> {
    let before = load(a.id)?;
    let store = |all: &[Config]| db::transaction(|t| {
        t.execute("DELETE FROM nginx_configs WHERE app_id=?", [a.id])?;
        for c in all {
            t.execute("INSERT INTO nginx_configs (id,app_id,name,type,text,enabled,updated) VALUES (NULLIF(?,0),?,?,?,?,?,COALESCE(NULLIF(?,''),CURRENT_TIMESTAMP))",
                params![c.id, a.id, c.name, c.kind, c.text, c.enabled, c.updated])?;
        }
        Ok(())
    });
    store(all)?;
    apps::write_vhost(a).inspect_err(|_| { let _ = store(&before); })
}

pub fn list(name: &str) -> Res<Value> {
    let a = App::get(name)?;
    let fits = |kinds: &str| kinds.contains(&a.kind);
    Ok(json!({
        "configs": load(a.id)?,
        "types": TYPES.iter().filter(|(_, kinds, _)| fits(kinds)).map(|(t, _, help)| json!({ "type": t, "help": help })).collect::<Vec<_>>(),
        "variables": variables(&a).iter().filter(|(name, _)| *name != "{{port}}" || a.kind == "proxy").collect::<Vec<_>>(),
        "templates": templates().into_iter().filter(|t| fits(&t.kinds)).collect::<Vec<_>>(),
        "saved": db::q("SELECT * FROM nginx_templates ORDER BY name", [])?,
    }))
}

/// The list as it would be: with the new configs of the request, or with its changes to the one that has `id`.
fn proposed(a: &App, id: Option<i64>, body: &Value) -> Res<(Vec<Config>, Vec<usize>)> {
    let mut all = load(a.id)?;
    if let Some(id) = id {
        let i = all.iter().position(|c| c.id == id).ok_or("That config does not exist.")?;
        all[i] = Config::read(body, all[i].clone());
        return Ok((all, vec![i]));
    }
    let new = body["configs"].as_array().filter(|l| (1..=5).contains(&l.len())).ok_or("Send between 1 and 5 configs.")?;
    let from = all.len();
    all.extend(new.iter().map(|v| Config::read(v, Config { enabled: true, ..Config::default() })));
    if all.len() > 100 {
        return Err("Too many configs: the limit is 100.".into());
    }
    let changed = (from..all.len()).collect();
    Ok((all, changed))
}

/// `POST apps/{app}/nginx/check`: the same as creating or, with an `id`, changing, but nothing is applied.
pub fn test(name: &str, body: &Value) -> Res<Value> {
    let a = App::get(name)?;
    let (all, changed) = proposed(&a, body["id"].as_i64(), body)?;
    let (problems, warnings) = review(&a, &all, &changed)?;
    let show = |list: Found| list.into_iter().map(|(i, p)| {
        // Position among those sent. An error in another one is explained in the text.
        let own = i.and_then(|i| changed.iter().position(|c| *c == i));
        json!({ "config": own, "line": own.and(p.line), "text": if own.is_some() { p.text } else { explain(&all, &(i, p)) } })
    }).collect::<Vec<_>>();
    Ok(json!({ "problems": show(problems), "warnings": show(warnings) }))
}

pub fn change(name: &str, id: Option<i64>, body: &Value) -> Res<Value> {
    let a = App::get(name)?;
    let (all, changed) = proposed(&a, id, body)?;
    if let Some(found) = review(&a, &all, &changed)?.0.first() {
        return Err(format!("Nothing was changed. {}", explain(&all, found)));
    }
    save(&a, &all).map(|_| Value::Null)
}

pub fn delete(name: &str, id: i64) -> Res<Value> {
    let a = App::get(name)?;
    let mut all = load(a.id)?;
    all.retain(|c| c.id != id);
    if let Some(found) = check::nginx(&a, &all)? {
        return Err(format!("Nothing was deleted, because another config needs it. {}", explain(&all, &found)));
    }
    save(&a, &all).map(|_| Value::Null)
}

/// For a clone. If the copies clash with the originals they arrive turned off, and the answer says so.
pub fn copy(from: &App, to: &App) -> Res<bool> {
    let mut all: Vec<Config> = load(from.id)?.into_iter().map(|c| Config { id: 0, ..c }).collect();
    if all.is_empty() || save(to, &all).is_ok() {
        return Ok(true);
    }
    all.iter_mut().for_each(|c| c.enabled = false);
    save(to, &all).map(|_| false)
}

/// The configs that were saved with a backup, checked like new ones.
pub fn restore(a: &App, saved: &[Value]) -> Res<()> {
    let all: Vec<Config> = saved.iter().map(|v| Config::read(v, Config::default())).collect();
    if all.is_empty() {
        return Ok(());
    }
    if let Some(found) = review(a, &all, &(0..all.len()).collect::<Vec<_>>())?.0.first() {
        return Err(explain(&all, found));
    }
    save(a, &all)
}

pub fn save_template(body: &Value) -> Res<Value> {
    let (name, kind, body) = (text(body, "name").trim().to_string(), body["type"].as_str().unwrap_or("location.main").to_string(), text(body, "text").trim().to_string());
    if name.is_empty() || name.len() > 60 || body.is_empty() || body.len() > LIMIT {
        return Err("A template needs a name (up to 60 characters) and some directives (up to 20,000).".into());
    }
    if !TYPES.iter().any(|(t, ..)| *t == kind) {
        return Err("Unknown type of config.".into());
    }
    db::exec("INSERT INTO nginx_templates (name,type,text) VALUES (?1,?2,?3) ON CONFLICT(name) DO UPDATE SET type=?2, text=?3", [name, kind, body]).map(|_| Value::Null)
}

// --- Templates ---------------------------------------------------------------------

#[derive(Default, Serialize)]
pub struct Template {
    group: String,
    title: String,
    #[serde(skip)]
    kinds: String,
    help: String,
    configs: Vec<Part>,
}

#[derive(Default, Serialize)]
struct Part {
    #[serde(rename = "type")]
    kind: String,
    name: String,
    text: String,
}

/// `#@ group | title | kinds of app`, `#: explanation` and, for each config, `#> type name` and its text.
fn templates() -> Vec<Template> {
    let mut out: Vec<Template> = vec![];
    for line in include_str!("nginx-templates.conf").lines() {
        if let Some(head) = line.strip_prefix("#@ ") {
            let mut parts = head.split(" | ").map(String::from);
            let mut next = || parts.next().unwrap_or_default();
            out.push(Template { group: next(), title: next(), kinds: next(), ..Template::default() });
            continue;
        }
        let Some(t) = out.last_mut() else { continue };
        if let Some(help) = line.strip_prefix("#: ") {
            t.help = format!("{} {help}", t.help).trim().into();
        } else if let Some((kind, name)) = line.strip_prefix("#> ").and_then(|l| l.split_once(' ')) {
            t.configs.push(Part { kind: kind.into(), name: name.into(), text: String::new() });
        } else if let Some(part) = t.configs.last_mut() {
            part.text += &format!("{line}\n");
        }
    }
    for part in out.iter_mut().flat_map(|t| &mut t.configs) {
        part.text = format!("{}\n", part.text.trim());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(kind: &str) -> App {
        App { name: "my-app".into(), kind: kind.into(), domains: "a.com b.com".into(), port: 3000, ..App::default() }
    }
    fn config(kind: &str, text: &str) -> Config {
        Config { name: "x".into(), kind: kind.into(), text: text.into(), enabled: true, ..Config::default() }
    }

    #[test]
    fn text_cannot_escape_its_place() {
        let line = |text: &str| rules(&app("php"), &config("location.main", text)).err().map(|p| p.line);
        assert_eq!(line("location /x {\n  return 204;\n}\n# }\nif ($uri ~ \"}\") { return 403; }"), None);
        assert_eq!(line("location ~ ^/a${uri}\\{ { deny all; }"), None);
        assert_eq!(line("charset utf-8;\n}\nserver {\n"), Some(Some(2)));
        assert_eq!(line("location /x {\n"), Some(Some(1)));
        assert_eq!(line("location /x {\n return 204\n}"), Some(Some(2)));
        assert_eq!(line("\ncharset utf-8"), Some(Some(2)));
        assert_eq!(line("return 200 'a\n;"), Some(Some(1)));
        assert_eq!(line("return 200 \"a\"b;"), Some(Some(1)));
        assert_eq!(line("return 200 'a\\'}';"), None);
        assert_eq!(line("return 200 'a\n}\n';\n}"), Some(Some(4)));
        assert_eq!(line("location /x {}\nlocation / {}"), Some(Some(2)));
        assert_eq!(line("server_name b.com;"), Some(Some(1)));
        assert_eq!(line("return 200 {{nope}};"), Some(Some(1)));
        assert_eq!(line("return 200 {{domain}};"), None);
        assert_eq!(line("# nothing"), Some(None));
        assert_eq!(line("return 200 'a\0';"), Some(Some(1)));
    }

    #[test]
    fn what_is_shared_by_all_sites_is_limited() {
        let ok = |text: &str| rules(&app("php"), &config("location.http", text)).is_ok();
        assert!(ok("map $uri ${{webapp_var}}_x { default 0; }\nupstream my { server 127.0.0.1:3000; }"));
        assert!(!ok("gzip off;") && !ok("server { return 204; }") && !ok("map $uri $runlocal_nocache { default 0; }") && !ok("include /etc/x;"));
    }

    #[test]
    fn configs_replace_what_the_panel_sets() {
        let a = app("static");
        let configs = [config("location.root", "try_files $uri /index.html;\nadd_header X-A b;")];
        let block = Site::new(&a, &configs).block("/", &["location.root"], "try_files $uri =404;\nexpires 1d;", "    add_header X-B c;\n    add_header X-A z;\n");
        assert!(!block.contains("=404") && block.contains("expires 1d;") && block.contains("X-B c") && !block.contains("X-A z") && block.contains("/index.html"), "{block}");
        let off = [Config { enabled: false, ..configs[0].clone() }];
        let block = Site::new(&a, &off).block("/", &["location.root"], "try_files $uri =404;", "    add_header X-B c;\n");
        assert!(block.contains("=404") && !block.contains("X-B") && !block.contains("X-A"));
        let limited = [config("location.main", "limit_req zone=x;")];
        assert!(Site::new(&a, &limited).login_limit().contains("runlocal_login") && Site::new(&a, &off).login_limit().is_empty());
    }

    #[test]
    fn errors_point_to_the_config_and_line() {
        let configs = [config("location.main", "\nfoo on;\nbar;\n")];
        let site = format!("server {{\n    listen 80;\n{}}}\n", Site::new(&app("php"), &configs).insert(&["location.main"]));
        let at = |n| { let (i, p) = problem(&format!("nginx: [emerg] 778#778: unknown directive \"bar\" in /c/x.conf:{n}\nnginx: configuration file /c failed"), "/c/x.conf", &site, &configs); (i, p.line, p.text) };
        assert_eq!(at(6), (Some(0), Some(3), "unknown directive \"bar\"".into()));
        assert_eq!(at(2), (None, None, "unknown directive \"bar\"".into()));
        assert_eq!(at(7).0, None);
    }

    #[test]
    fn warns_about_common_traps() {
        let count = |text: &str| { let (a, c) = (app("php"), config("location.main", text)); warnings(&a, &c, &rules(&a, &c).unwrap()).len() };
        assert_eq!(count("location /x { add_header A b; }"), 1);
        assert_eq!(count("location ^~ /files/ { expires 1d; }"), 1);
        assert_eq!(count("location ^~ /files/ { deny all; }\nadd_header A b;"), 0);
        assert_eq!(count("location /x { limit_req zone=a; }"), 1);
    }

    #[test]
    fn templates_are_well_formed() {
        let all = templates();
        assert!(all.len() > 30);
        for t in &all {
            assert!(!t.help.is_empty() && !t.configs.is_empty() && !t.kinds.is_empty(), "{}", t.title);
            for kind in t.kinds.split(' ') {
                for part in &t.configs {
                    let (a, c) = (app(kind), config(&part.kind, &part.text));
                    assert!(TYPES.iter().any(|(k, kinds, _)| *k == part.kind && kinds.contains(kind)), "{}: {}", t.title, part.kind);
                    let directives = rules(&a, &c).unwrap_or_else(|p| panic!("{}: {p}", t.title));
                    assert!(warnings(&a, &c, &directives).is_empty(), "{}", t.title);
                }
            }
        }
    }
}
