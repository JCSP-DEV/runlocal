//! Searching the logs of a web app, including the compressed ones from past weeks.
use crate::apps::App;
use crate::db::{e, Res};
use crate::system::{cmd, run};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

const MATCHES: usize = 300;
/// An app writes its own logs: a line without an end must not fill the memory.
const LONGEST_LINE: u64 = 16_384;
const LONGEST_SEARCH: Duration = Duration::from_secs(20);

const BARS: i64 = 60;

#[derive(Default)]
pub struct Filter {
    pub text: String,
    /// The rest only apply to the access log.
    pub status: String,
    pub method: String,
    pub from: i64,
    pub to: i64,
}

pub fn search(a: &App, which: &str, f: &Filter) -> Res<Value> {
    let text = f.text.to_lowercase();
    let minutes: RefCell<BTreeMap<i64, [u32; 3]>> = RefCell::default();
    let wanted = |line: &str| {
        if !text.is_empty() && !line.to_lowercase().contains(&text) {
            return false;
        }
        if which != "access" {
            return true;
        }
        let Some((at, method, status)) = request(line) else { return false };
        let fits = status.starts_with(&f.status) && (f.method.is_empty() || method == f.method) && at >= f.from && (f.to == 0 || at < f.to);
        if fits {
            let class = match status.as_bytes().first() { Some(b'4') => 1, Some(b'5') => 2, _ => 0 };
            minutes.borrow_mut().entry(at / 60).or_default()[class] += 1;
        }
        fits
    };
    let mut found: Vec<String> = Vec::new();
    let mut complete = true;
    let base = format!("{}/{which}.log", a.logs());
    let deadline = Instant::now() + LONGEST_SEARCH;
    // From the newest file to the oldest: .log, .log.1, .log.2.gz...
    for path in std::iter::once(base.clone()).chain((1..=8).flat_map(|n| [format!("{base}.{n}"), format!("{base}.{n}.gz")])).filter(|p| Path::new(p).exists()) {
        let (mut older, done) = scan(&path, MATCHES - found.len(), deadline, &wanted)?;
        older.extend(found);
        found = older;
        complete = done;
        if !done || found.len() >= MATCHES {
            break;
        }
    }
    let full = found.len() >= MATCHES;
    Ok(if which == "access" {
        json!({ "rows": found.iter().rev().filter_map(|l| parse(l)).collect::<Vec<_>>(), "full": full, "complete": complete, "chart": chart(&minutes.borrow(), f.from, f.to) })
    } else {
        json!({ "lines": found, "full": full, "complete": complete })
    })
}

/// The last `max` matching lines of a file, and whether there was time to read all of it.
fn scan(path: &str, max: usize, deadline: Instant, wanted: &dyn Fn(&str) -> bool) -> Res<(Vec<String>, bool)> {
    let file = File::open(path).map_err(e)?;
    let mut child = None;
    let mut reader: Box<dyn BufRead> = if path.ends_with(".gz") {
        let mut c = cmd(30, &["gzip", "-cd"]).stdin(file).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(e)?;
        let out = c.stdout.take().ok_or("gzip has no output")?;
        child = Some(c);
        Box::new(BufReader::new(out))
    } else {
        Box::new(BufReader::new(file))
    };
    let mut last = VecDeque::new();
    let mut line = Vec::new();
    let mut done = true;
    while { line.clear(); reader.by_ref().take(LONGEST_LINE).read_until(b'\n', &mut line).map_err(e)? > 0 } {
        let text = String::from_utf8_lossy(&line);
        if wanted(text.trim_end()) {
            if last.len() == max {
                last.pop_front();
            }
            last.push_back(text.trim_end().to_string());
        }
        if Instant::now() > deadline {
            done = false;
            break;
        }
    }
    drop(reader); // gzip ends if there was something left to read
    if let Some(mut c) = child {
        let _ = c.wait();
    }
    Ok((last.into(), done))
}

/// Requests over time in up to BARS bars: [answered, 4xx, 5xx] each.
fn chart(minutes: &BTreeMap<i64, [u32; 3]>, from: i64, to: i64) -> Value {
    let (Some((first, _)), Some((last, _))) = (minutes.first_key_value(), minutes.last_key_value()) else { return Value::Null };
    let first = if from > 0 { from / 60 } else { *first };
    let last = if to > 0 { (to - 1) / 60 } else { *last };
    let span = last - first + 1;
    let step = [1, 2, 5, 10, 15, 30, 60, 120, 180, 360, 720].into_iter().find(|s| span / s < BARS).unwrap_or((span / BARS / 1440 + 1) * 1440);
    let start = first / step * step;
    let mut bars = vec![[0u32; 3]; ((last - start) / step + 1) as usize];
    for (minute, counts) in minutes.range(start..=last) {
        for (total, n) in bars[((minute - start) / step) as usize].iter_mut().zip(counts) {
            *total += n;
        }
    }
    json!({ "from": start * 60, "step": step * 60, "bars": bars })
}

/// Time, method and status of an access log line, without copying anything: it runs for every line.
fn request(line: &str) -> Option<(i64, &str, &str)> {
    let mut parts = line.split('"');
    let (client, request, result) = (parts.next()?, parts.next()?, parts.next()?);
    Some((moment(client.split_once('[')?.1)?, request.split(' ').next()?, result.split_whitespace().next()?))
}

/// Seconds since 1970 of "22/Dec/2026:20:00:01 +0000", taking the server's local time as if it were UTC.
fn moment(at: &str) -> Option<i64> {
    let n = |a: usize, b: usize| at.get(a..b)?.parse::<i64>().ok();
    let month = "JanFebMarAprMayJunJulAugSepOctNovDec".find(at.get(3..6)?)? as i64 / 3 + 1;
    let (day, year) = (n(0, 2)?, n(7, 11)?);
    // Years start in March, so that the leap day is the last one.
    let (y, m) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = 365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + day - 1 - 719_468;
    Some(days * 86400 + n(12, 14)? * 3600 + n(15, 17)? * 60 + n(18, 20)?)
}

/// nginx's "combined" format. It writes any quote inside a value as \x22, so quotes always separate.
fn parse(line: &str) -> Option<Value> {
    let parts: Vec<&str> = line.split('"').collect();
    let [client, request, result, referer, _, agent, ..] = parts[..] else { return None };
    let mut result = result.split_whitespace();
    let mut request = request.splitn(2, ' ');
    let method = request.next()?;
    let path = request.next().unwrap_or("");
    Some(json!({ "ip": client.split(' ').next()?, "at": client.split_once('[')?.1.trim_end().trim_end_matches(']'), "method": method,
        "path": path.rsplit_once(" HTTP/").map_or(path, |(p, _)| p), "status": result.next()?, "bytes": result.next()?.parse::<u64>().ok()?, "referer": referer, "agent": agent }))
}

// --- What Monitoring shows of a web app ------------------------------------------

/// Different pages or addresses that are counted. A robot can make up as many as it wants, and they must not fill the memory.
const DIFFERENT: usize = 10_000;
const TOP: usize = 10;
/// How much of the end of a log of slow requests is read.
const SLOW_BYTES: u64 = 1 << 20;
/// Parts of a page, and not pages.
const PARTS: [&str; 18] = ["css", "js", "mjs", "map", "png", "jpg", "jpeg", "gif", "svg", "webp", "avif", "ico", "woff", "woff2", "ttf", "mp4", "mp3", "webmanifest"];

fn period(hours: i64) -> i64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |t| t.as_secs() as i64);
    now - 3600 * if [1, 24, 168].contains(&hours) { hours } else { 24 }
}

/// The files of a log that can have something later than `from`, from the newest to the oldest.
fn since(base: &str, from: i64) -> impl Iterator<Item = String> + '_ {
    std::iter::once(base.to_string()).chain((1..=8).flat_map(move |n| [format!("{base}.{n}"), format!("{base}.{n}.gz")]))
        .filter(move |p| std::fs::metadata(p).is_ok_and(|m| std::os::unix::fs::MetadataExt::mtime(&m) >= from))
}

/// Real seconds since 1970, unlike `moment`.
fn epoch(at: &str) -> Option<i64> {
    let (sign, zone) = at.get(21..26)?.split_at(1);
    let ahead = zone.get(..2)?.parse::<i64>().ok()? * 3600 + zone.get(2..)?.parse::<i64>().ok()? * 60;
    Some(moment(at)? - if sign == "-" { -ahead } else { ahead })
}

#[derive(Default)]
struct Visits {
    pages: HashMap<String, [u64; 2]>, // requests, and those answered with an error
    visitors: HashMap<String, [u64; 2]>,
    statuses: BTreeMap<String, u64>,
}

impl Visits {
    fn count(&mut self, line: &str, from: i64) {
        let mut parts = line.split('"');
        let (Some(client), Some(request), Some(result)) = (parts.next(), parts.next(), parts.next()) else { return };
        let (Some(at), Some(ip), Some(status)) = (client.split_once('[').and_then(|c| epoch(c.1)), client.split(' ').next(), result.split_whitespace().next()) else { return };
        if at < from {
            return;
        }
        let bad = status.starts_with(['4', '5']);
        let add = |to: &mut HashMap<String, [u64; 2]>, key: &str| {
            if let Some(n) = to.get_mut(key) {
                *n = [n[0] + 1, n[1] + bad as u64];
            } else if to.len() < DIFFERENT {
                to.insert(key.into(), [1, bad as u64]);
            }
        };
        add(&mut self.visitors, ip);
        // Without what goes after the question mark.
        let page = request.split(' ').nth(1).and_then(|p| p.split('?').next()).unwrap_or("");
        let part = page.rsplit_once('.').is_some_and(|(_, end)| PARTS.iter().any(|p| end.eq_ignore_ascii_case(p)));
        if page.starts_with('/') && !part {
            add(&mut self.pages, page.get(..200).unwrap_or(page));
        }
        *self.statuses.entry(status.into()).or_default() += 1;
    }
}

/// Most visited pages, who visits and how the site answers. Counted when somebody looks, not all the time.
pub fn visits(a: &App, hours: i64) -> Res<Value> {
    let from = period(hours);
    let counted = RefCell::new(Visits::default());
    let deadline = Instant::now() + LONGEST_SEARCH;
    let mut complete = true;
    for path in since(&format!("{}/access.log", a.logs()), from) {
        complete = scan(&path, 0, deadline, &|line| { counted.borrow_mut().count(line, from); false })?.1;
        if !complete {
            break;
        }
    }
    let v = counted.into_inner();
    let top = |all: HashMap<String, [u64; 2]>| -> Value {
        let mut all: Vec<_> = all.into_iter().collect();
        all.sort_by(|(a, x), (b, y)| y[0].cmp(&x[0]).then(a.cmp(b)));
        all.into_iter().take(TOP).map(|(name, [n, bad])| json!({ "name": name, "requests": n, "errors": bad })).collect()
    };
    Ok(json!({ "different": v.visitors.len(), "many": v.visitors.len() == DIFFERENT, "complete": complete, "pages": top(v.pages), "visitors": top(v.visitors),
        "statuses": v.statuses.iter().map(|(s, n)| json!({ "name": s, "requests": n })).collect::<Vec<_>>() }))
}

/// Where the slow PHP requests were when PHP-FPM looked at them, the most repeated places first.
pub fn slow(a: &App, hours: i64) -> Res<Value> {
    let (from, zone) = (period(hours), run(&["date", "+%z"])?);
    let mut found: Vec<Slow> = Vec::new();
    for path in since(&format!("{}/slow.log", a.logs()), from).filter(|p| !p.ends_with(".gz")) {
        let mut file = File::open(&path).map_err(e)?;
        let size = file.metadata().map_err(e)?.len();
        file.seek(SeekFrom::Start(size.saturating_sub(SLOW_BYTES))).map_err(e)?;
        let mut text = Vec::new();
        file.take(SLOW_BYTES).read_to_end(&mut text).map_err(e)?;
        group(&mut found, &String::from_utf8_lossy(&text), zone.trim(), from);
    }
    found.sort_by_key(|s| std::cmp::Reverse((s.count, s.last)));
    let total: u64 = found.iter().map(|s| s.count).sum();
    let releases = format!("{}/releases/", a.private());
    let short = |place: &str| place.strip_prefix(&format!("{}/", a.path)).or_else(|| place.strip_prefix(&releases)?.split_once('/').map(|x| x.1)).unwrap_or(place).to_string();
    Ok(json!({ "total": total, "places": found.iter().take(50).map(|s| json!({ "count": s.count, "last": s.last, "function": s.stack[0].0, "place": short(&s.stack[s.own].1), "script": short(&s.script),
        "stack": s.stack.iter().map(|(function, place)| format!("{function}  {}", short(place))).collect::<Vec<_>>() })).collect::<Vec<_>>() }))
}

struct Slow {
    count: u64,
    last: i64,
    script: String,
    /// Function and place, from the innermost.
    stack: Vec<(String, String)>,
    /// The first one that is code of the site, and not of WordPress or of its dependencies.
    own: usize,
}

/// Each request is a line with the time, another with the script and then the functions, up to an empty line.
fn group(found: &mut Vec<Slow>, text: &str, zone: &str, from: i64) {
    for entry in text.split("\n\n") {
        let mut lines = entry.trim_start().lines();
        let Some(at) = lines.next().and_then(|l| l.strip_prefix('[')?.get(..20)) else { continue };
        let Some(at) = epoch(&format!("{} {zone}", at.replace('-', "/").replacen(' ', ":", 1))).filter(|at| *at >= from) else { continue };
        let script = lines.next().and_then(|l| l.strip_prefix("script_filename = ")).unwrap_or("").to_string();
        let stack: Vec<(String, String)> = lines.filter_map(|l| l.split_once("] ")?.1.rsplit_once(' ')).map(|(f, p)| (f.into(), p.into())).collect();
        if stack.is_empty() {
            continue; // the process ended before it could be looked at
        }
        let own = stack.iter().position(|(_, place)| !["/wp-includes/", "/wp-admin/", "/vendor/"].iter().any(|d| place.contains(d))).unwrap_or(0);
        match found.iter_mut().find(|s| s.stack[0].0 == stack[0].0 && s.stack[s.own].1 == stack[own].1) {
            Some(same) if same.last > at => same.count += 1,
            Some(same) => *same = Slow { count: same.count + 1, last: at, script, stack, own },
            None => found.push(Slow { count: 1, last: at, script, stack, own }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_pages_visitors_and_answers() {
        let mut v = Visits::default();
        for (ip, path, status, at) in [("1.1.1.1", "/a?x=1", 200, "22/Dec/2026:20:00:01 +0000"), ("1.1.1.1", "/a", 500, "22/Dec/2026:22:00:01 +0200"), ("2.2.2.2", "/style.CSS?v=2", 200, "22/Dec/2026:15:00:01 -0500"), ("3.3.3.3", "/old", 200, "22/Dec/2026:20:00:01 +0100")] {
            v.count(&format!("{ip} - - [{at}] \"GET {path} HTTP/1.1\" {status} 1 \"-\" \"A\""), 1_797_969_601);
        }
        v.count("nonsense", 0);
        assert_eq!((v.pages, v.visitors.len(), v.visitors["1.1.1.1"]), (HashMap::from([("/a".to_string(), [2, 1])]), 2, [2, 1]));
        assert_eq!(v.statuses, BTreeMap::from([("200".to_string(), 2), ("500".to_string(), 1)]));
    }

    #[test]
    fn groups_slow_requests_by_where_they_wait() {
        let entry = |time: &str, line: u32| format!("[22-Dec-2026 {time}]  [pool runlocal-web] pid 7\nscript_filename = /w/index.php\n[0x00007f] curl_exec() /w/wp-includes/http.php:9\n[0x00007f] fetch() /w/wp-content/plugins/p/p.php:{line}\n[0x00007f] [INCLUDE_OR_EVAL]() /w/index.php:3\n\n");
        let mut found = Vec::new();
        group(&mut found, &format!("cut] by the start\n\n{}{}{}{}[22-Dec-2026 20:00:09]  [pool runlocal-web] pid 8\n", entry("20:00:01", 5), entry("20:00:07", 5), entry("20:00:02", 8), entry("19:59:59", 5)), "+0000", 1_797_969_601);
        assert_eq!(found.iter().map(|s| (s.count, s.last, s.own)).collect::<Vec<_>>(), [(2, 1_797_969_607, 1), (1, 1_797_969_602, 1)]);
        assert_eq!((found[0].script.as_str(), found[0].stack[0].0.as_str(), found[0].stack[1].1.as_str(), found[0].stack[2].0.as_str()), ("/w/index.php", "curl_exec()", "/w/wp-content/plugins/p/p.php:5", "[INCLUDE_OR_EVAL]()"));
    }

    #[test]
    fn reads_the_access_log() {
        let r = parse(r#"10.0.0.1 - - [22/Dec/2026:20:00:01 +0000] "GET /a b?x=\x22 HTTP/1.1" 404 12 "-" "Mozilla (X)""#).unwrap();
        assert_eq!((r["ip"].as_str(), r["at"].as_str(), r["path"].as_str()), (Some("10.0.0.1"), Some("22/Dec/2026:20:00:01 +0000"), Some("/a b?x=\\x22")));
        assert!(r["status"] == "404" && r["bytes"] == 12 && r["agent"] == "Mozilla (X)");
        assert_eq!(parse(r#"1.1.1.1 - - [x] "\x16\x03" 400 0 "-" "-""#).unwrap()["method"], "\\x16\\x03");
        assert!(parse("").is_none() && parse("nonsense \" \"").is_none());
    }

    #[test]
    fn counts_requests_over_time() {
        assert_eq!(moment("01/Jan/1970:00:01:01 +0000"), Some(61));
        assert_eq!(moment("29/Feb/2024:12:00:00 +0100"), Some(1_709_208_000));
        assert_eq!(moment("22/Dec/2026:20:00:01 +0000"), Some(1_797_969_601));
        assert!(moment("ñ").is_none() && moment("99").is_none());
        let minutes = BTreeMap::from([(100, [1, 0, 0]), (101, [2, 1, 0]), (100 + 60 * 24, [0, 0, 5])]);
        let c = chart(&minutes, 0, 0);
        assert_eq!((c["from"].as_i64(), c["step"].as_i64()), (Some(90 * 60), Some(30 * 60)));
        assert_eq!((&c["bars"][0], c["bars"].as_array().unwrap().last().unwrap()), (&json!([3, 1, 0]), &json!([0, 0, 5])));
        assert_eq!(chart(&minutes, 6000, 6060)["bars"], json!([[1, 0, 0]]));
        assert!(chart(&BTreeMap::new(), 0, 0).is_null());
        let years = chart(&BTreeMap::from([(0, [1; 3]), (4_000_000, [1; 3])]), 0, 0);
        assert!(years["bars"].as_array().unwrap().len() <= 61);
    }

    #[test]
    fn keeps_only_the_last_matches() {
        let path = std::env::temp_dir().join(format!("runlocal-scan-{}", std::process::id()));
        std::fs::write(&path, format!("a1\nb\na2\na3\n{}", "a".repeat(40_000))).unwrap();
        let (lines, done) = scan(path.to_str().unwrap(), 4, Instant::now() + LONGEST_SEARCH, &|l| l.starts_with('a')).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(done && lines.len() == 4 && lines[0] == "a3" && lines[1].len() == LONGEST_LINE as usize);
    }
}
