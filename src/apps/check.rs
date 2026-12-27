//! Checks scripts and configuration before they are saved. Everything is tested on copies:
//! nothing here changes what is running.
use crate::apps::{self, App};
use crate::db::{e, text, Res};
use crate::apps::nginx::{self, Config};
use crate::system::{cmd, output, php_installed, php_path, random_hex, run, write_file};
use serde_json::{json, Value};
use std::fs;
use std::path::Path;

const NGINX: &str = "/etc/nginx/nginx.conf";
const SITES: &str = "/etc/nginx/sites-enabled/";

#[derive(Debug, PartialEq)]
pub struct Problem {
    pub line: Option<usize>,
    pub text: String,
}

impl Problem {
    fn json(&self) -> Value {
        json!({ "line": self.line, "text": self.text })
    }
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self.line {
            Some(n) => write!(f, "Line {n}: {}", self.text),
            None => f.write_str(&self.text),
        }
    }
}

/// `POST apps/{app}/check`: the same fields as a PATCH, or a `command`, or a `file` name with its `text`.
pub fn app(name: &str, body: &Value) -> Res<Value> {
    let old = App::get(name)?;
    let (mut problems, mut warnings) = (vec![], vec![]);
    let mut a = apps::merge(&old, body)?;
    if let Err(error) = apps::validate(&mut a) {
        problems.push(Problem { line: None, text: error });
    } else {
        if ["headers", "hsts"].iter().any(|k| body.get(k).is_some()) {
            problems.extend(nginx::review_app(&a)?);
        }
        if ["php_ini", "disable_functions"].iter().any(|k| body.get(k).is_some()) && a.kind == "php" {
            problems.extend(fpm(&a)?);
        }
    }
    for key in ["deploy_script", "command"] {
        if let Some(script) = body[key].as_str() {
            problems.extend(shell(&a, script)?);
            warnings.extend(missing(&a, script)?);
        }
    }
    if body["file"].is_string() {
        problems.extend(file(&a, &text(body, "file"), &text(body, "text"))?);
    }
    let list = |l: Vec<Problem>| l.iter().map(Problem::json).collect::<Vec<_>>();
    Ok(json!({ "problems": list(problems), "warnings": list(warnings) }))
}

/// Splits "… line 3: what is wrong" as bash and PHP write it.
fn located(error: &str) -> Problem {
    let line = error.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    let number = |after: &str| after.chars().take_while(char::is_ascii_digit).collect::<String>().parse().ok();
    if let Some((what, after)) = line.rsplit_once(" in Standard input code on line ") {
        return Problem { line: number(after), text: what.trim_start_matches("PHP ").into() };
    }
    if let Some((_, after)) = line.split_once("line ").filter(|_| line.starts_with("bash: ")) {
        if let Some((_, what)) = after.split_once(": ") {
            return Problem { line: number(after), text: what.into() };
        }
    }
    Problem { line: None, text: line.into() }
}

/// `bash -n` reads the script without running any of it.
pub fn shell(a: &App, script: &str) -> Res<Option<Problem>> {
    Ok(a.quick("LC_ALL=C bash -n", &[], Some(script)).err().map(|error| located(&error)))
}

/// Programs that the script calls and the server does not have.
fn missing(a: &App, script: &str) -> Res<Vec<Problem>> {
    let words = programs(script);
    if words.is_empty() {
        return Ok(vec![]);
    }
    let path = format!("{}/usr/local/bin:/usr/bin:/bin", php_path(&a.php)?);
    let mut args = vec![path.as_str()];
    args.extend(words.iter().map(|(_, w)| *w));
    let out = a.quick("PATH=$1; shift; for w; do type -t -- \"$w\" > /dev/null || echo \"$w\"; done", &args, None)?;
    let gone: Vec<&str> = out.lines().collect();
    Ok(words.iter().filter(|(_, w)| gone.contains(w)).map(|(n, w)| Problem { line: Some(*n), text: format!("{w} is not installed on this server.") }).collect())
}

/// First word of each command, once each, with its line.
/// shortcut: it is not a shell parser and stops at the first heredoc or text of several lines, so it only gives warnings; parse properly if they should ever block.
fn programs(script: &str) -> Vec<(usize, &str)> {
    let mut found: Vec<(usize, &str)> = vec![];
    let mut continues = false;
    for (n, line) in script.lines().enumerate() {
        let line = line.trim();
        let skip = std::mem::replace(&mut continues, line.ends_with('\\'));
        if line.starts_with('#') || skip {
            continue;
        }
        let quoted = line.contains(['"', '\'', '`']);
        if line.contains("<<") || line.matches('"').count() % 2 == 1 || line.matches('\'').count() % 2 == 1 {
            break;
        }
        let commands: Vec<&str> = if quoted { vec![line] } else { line.split(['&', '|', ';']).collect() };
        for command in commands {
            let word = command.split_whitespace().find(|w| !["if", "then", "else", "elif", "while", "until", "do", "!", "{", "time", "exec"].contains(w) && !w.contains('='));
            let Some(word) = word.filter(|w| w.starts_with(|c: char| c.is_ascii_alphabetic()) && w.chars().all(|c| c.is_ascii_alphanumeric() || "._-+".contains(c))) else { continue };
            // Functions of the script itself, and programs whose absence it already deals with.
            let known = [format!("{word}()"), format!("{word} ()"), format!("function {word}"), format!("command -v {word}")].iter().any(|k| script.contains(k));
            if !known && !found.iter().any(|(_, w)| *w == word) {
                found.push((n + 1, word));
            }
        }
    }
    found
}

/// Tests the site next to all the others, in a copy of the main configuration that nobody loads.
/// The number is the position in `configs` of the one that has the problem.
pub fn nginx(a: &App, configs: &[Config]) -> Res<Option<(Option<usize>, Problem)>> {
    let main = fs::read_to_string(NGINX).map_err(e)?;
    let id = random_hex();
    // Next to the real one, because relative includes start from its folder.
    let (conf, dir) = (format!("/etc/nginx/runlocal-check-{id}.conf"), format!("/etc/nginx/runlocal-check-{id}"));
    let copy = main.replace(SITES, &format!("{dir}/"));
    if copy == main {
        return Err(format!("{NGINX} does not load {SITES}, so the configuration cannot be checked."));
    }
    let own = format!("runlocal-{}.conf", a.name);
    // As it will be when maintenance ends: until then most of the configs are not in the file.
    let site = apps::vhost(&App { maintenance: 0, ..a.clone() }, configs, Path::new("/proc/net/if_inet6").exists());
    let test = || -> Res<Option<(Option<usize>, Problem)>> {
        fs::create_dir(&dir).map_err(e)?;
        for entry in fs::read_dir(SITES).map_err(e)? {
            let entry = entry.map_err(e)?;
            if entry.file_name() != own.as_str() {
                std::os::unix::fs::symlink(entry.path(), Path::new(&dir).join(entry.file_name())).map_err(e)?;
            }
        }
        write_file(&format!("{dir}/{own}"), &site, 0o600, 0)?;
        write_file(&conf, &copy, 0o600, 0)?;
        Ok(run(&["nginx", "-t", "-c", &conf]).err().map(|error| nginx::problem(&error, &format!("{dir}/{own}"), &site, configs)))
    };
    let result = test();
    let _ = fs::remove_file(&conf);
    let _ = fs::remove_dir_all(&dir);
    result
}

/// Tests the app's PHP pool on its own.
pub fn fpm(a: &App) -> Res<Option<Problem>> {
    let path = format!("/etc/runlocal/check-{}.conf", random_hex());
    write_file(&path, &format!("[global]\nerror_log = /dev/null\n{}", apps::pool(a)), 0o600, 0)?;
    let result = run(&[&format!("php-fpm{}", a.php), "-t", "-y", &path]);
    let _ = fs::remove_file(&path);
    Ok(result.err().map(|error| Problem {
        line: None,
        text: error.lines().filter(|l| l.contains("ERROR")).map(|l| l.split_once("ERROR: ").map_or(l, |(_, w)| w).replace(&path, "the PHP configuration")).next().unwrap_or(error),
    }))
}

fn file(a: &App, name: &str, body: &str) -> Res<Option<Problem>> {
    match name.rsplit_once('.').map_or("", |(_, ext)| ext).to_lowercase().as_str() {
        "php" | "phtml" => {
            let version = if a.php.is_empty() { php_installed().first().copied().unwrap_or_default().to_string() } else { a.php.clone() };
            if version.is_empty() {
                return Ok(None);
            }
            Ok(a.quick("\"php$1\" -n -d display_errors=stderr -d log_errors=0 -l > /dev/null", &[&version], Some(body)).err().map(|error| located(&error)))
        }
        "sh" | "bash" => shell(a, body),
        "json" => Ok(serde_json::from_str::<serde::de::IgnoredAny>(body).err().map(|error| {
            let text = error.to_string();
            Problem { line: Some(error.line()).filter(|n| *n > 0), text: text.split_once(" at line ").map_or(text.as_str(), |(t, _)| t).into() }
        })),
        _ => Ok(None),
    }
}

/// `GET checks`: what each service would say if it were restarted now.
pub fn server() -> Res<Value> {
    let mut tests = vec![("nginx".to_string(), vec!["nginx".to_string(), "-t".into()]), ("ssh".into(), vec!["sshd".into(), "-t".into()]), ("fail2ban".into(), vec!["fail2ban-client".into(), "-t".into()])];
    tests.extend(php_installed().iter().map(|v| (format!("php{v}-fpm"), vec![format!("php-fpm{v}"), "-t".into()])));
    Ok(tests.iter().map(|(name, argv)| {
        let error = output(cmd(30, &argv.iter().map(String::as_str).collect::<Vec<_>>()), None).err();
        json!({ "name": name, "error": error })
    }).collect::<Vec<_>>().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(line: usize, text: &str) -> Problem {
        Problem { line: Some(line), text: text.into() }
    }

    #[test]
    fn errors_are_located() {
        assert_eq!(located("bash: line 3: syntax error near unexpected token `fi'\nbash: line 3: `fi'"), at(3, "syntax error near unexpected token `fi'"));
        assert_eq!(located("\nPHP Parse error:  syntax error, unexpected end of file in Standard input code on line 12"), at(12, "Parse error:  syntax error, unexpected end of file"));
        assert_eq!(located("Took too long"), Problem { line: None, text: "Took too long".into() });
    }

    #[test]
    fn programs_of_a_script() {
        let words = |s| programs(s).into_iter().map(|(n, w)| format!("{n}{w}")).collect::<Vec<_>>().join(" ");
        assert_eq!(words("# npm\ncomposer install && npm ci\nAPP=1 php x \\\n  nothing\n./run\n$HOME/x"), "2composer 2npm 3php");
        assert_eq!(words("build() {\n  make\n}\nbuild\nif command -v yarn; then yarn; fi"), "2make 5command 5fi"); // bash knows `fi`
        assert_eq!(words("php -r 'echo 1; ls'\ncat << EOF\nhello\nEOF"), "1php");
        assert_eq!(words("php -r '\nhello\n'"), "");
    }
}
