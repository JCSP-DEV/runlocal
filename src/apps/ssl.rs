//! HTTPS: self-signed, Let's Encrypt and own certificates.
use super::*;

pub fn self_sign(a: &App) -> Res<()> {
    let (crt, key) = (format!("/var/lib/runlocal/ssl/{}.crt", a.name), format!("/var/lib/runlocal/ssl/{}.key", a.name));
    let san = a.domains.split(' ').map(|d| format!("DNS:{d}")).collect::<Vec<_>>().join(",");
    self_signed_cert(&crt, &key, &san)
}

pub fn self_signed_cert(crt: &str, key: &str, san: &str) -> Res<()> {
    run(&["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "825", "-subj", "/CN=RunLocal", "-addext",
        &format!("subjectAltName={san}"), "-keyout", key, "-out", crt])?;
    fs::set_permissions(key, fs::Permissions::from_mode(0o600)).map_err(e)
}

pub fn set_ssl(name: &str, body: &Value) -> Res<Value> {
    let old = App::get(name)?;
    let mut new = App { ssl: text(body, "mode"), force_https: body["force"].as_bool().unwrap_or(true) as u8, ..old.clone() };
    if new.ssl == "none" {
        new.force_https = 0;
    }
    validate(&mut new)?;
    if new.ssl == "custom" {
        return custom_certificate(&old, &new, body);
    }
    if new.ssl != "letsencrypt" {
        if new.ssl == "selfsigned" {
            self_sign(&new)?;
        }
        return commit(&old, &new).map(|_| Value::Null);
    }
    let email = db::setting("email")?;
    let all: Vec<&str> = new.domains.split(' ').collect();
    let wildcard = all.iter().any(|d| d.starts_with("*."));
    if wildcard && !Path::new(CLOUDFLARE).exists() {
        return Err("A wildcard certificate is checked through DNS: save a Cloudflare API token in Settings first, or use your own certificate.".into());
    }
    // Let's Encrypt refuses www.a.com together with *.a.com, which already covers it.
    let domains: Vec<String> = all.iter().filter(|d| !d.split_once('.').is_some_and(|(_, rest)| !d.starts_with("*.") && all.contains(&format!("*.{rest}").as_str()))).map(|d| d.to_string()).collect();
    start_job("ssl", &format!("Certificate for {}", new.name), &new.name.clone(), move |log| {
        let mut c = cmd(300, &["certbot", "certonly", "--non-interactive", "--agree-tos",
            "--keep-until-expiring", "--renew-with-new-domains", "--cert-name", &new.name]);
        if wildcard {
            c.args(["--dns-cloudflare", "--dns-cloudflare-credentials", CLOUDFLARE, "--dns-cloudflare-propagation-seconds", "30"]);
        } else {
            c.args(["--webroot", "-w", "/var/www/runlocal-acme"]);
        }
        if email.is_empty() { c.arg("--register-unsafely-without-email"); } else { c.args(["-m", &email]); }
        domains.iter().for_each(|d| { c.args(["-d", d]); });
        log.exec(c)?;
        let _lock = CONFIG.lock();
        // Other app settings may have changed while the certificate was being requested.
        let current = App::get(&new.name)?;
        commit(&current, &App { ssl: new.ssl, force_https: new.force_https, ..current.clone() })?;
        log.line("HTTPS enabled. It renews automatically.");
        Ok(())
    })
}

/// certbot reads it again on every renewal.
pub const CLOUDFLARE: &str = "/var/lib/runlocal/cloudflare.ini";

pub fn set_cloudflare(token: &str) -> Res<()> {
    let token = token.trim();
    if token.is_empty() {
        let _ = fs::remove_file(CLOUDFLARE);
        return Ok(());
    }
    if !token.chars().all(|c| c.is_ascii_alphanumeric() || "_-".contains(c)) {
        return Err("That does not look like a Cloudflare API token.".into());
    }
    write_file(CLOUDFLARE, &format!("dns_cloudflare_api_token = {token}\n"), 0o600, 0)
}

fn custom_certificate(old: &App, new: &App, body: &Value) -> Res<Value> {
    let (crt, key) = (text(body, "certificate"), text(body, "private_key"));
    let paths = cert_paths(new).ok_or("Invalid option.")?;
    // Empty: keep the saved one, for example when only the redirect changes.
    if crt.trim().is_empty() && key.trim().is_empty() && Path::new(&paths.0).exists() {
        return commit(old, new).map(|_| Value::Null);
    }
    let openssl = |argv: &[&str], input: &str| output(cmd(20, argv), Some(input.as_bytes()));
    let public = openssl(&["openssl", "x509", "-noout", "-pubkey"], &crt).map_err(|_| "The certificate is not valid. Paste it in PEM format, starting with -----BEGIN CERTIFICATE-----, followed by the intermediate ones.")?;
    let own = openssl(&["openssl", "pkey", "-pubout", "-passin", "pass:"], &key).map_err(|_| "The private key is not valid. Paste it in PEM format and without a passphrase.")?;
    if public.trim() != own.trim() {
        return Err("The private key does not belong to that certificate.".into());
    }
    if openssl(&["openssl", "x509", "-noout", "-checkend", "0"], &crt).is_err() {
        return Err("That certificate has expired.".into());
    }
    let missing: Vec<&str> = new.domains.split(' ').filter(|d| {
        let host = d.replacen('*', "any", 1);
        !openssl(&["openssl", "x509", "-noout", "-checkhost", &host], &crt).is_ok_and(|out| out.contains("does match"))
    }).collect();
    let before = [&paths.0, &paths.1].map(|p| fs::read_to_string(p).ok());
    write_file(&paths.0, &format!("{}\n", crt.trim()), 0o600, 0)?;
    write_file(&paths.1, &format!("{}\n", key.trim()), 0o600, 0)?;
    if let Err(error) = commit(old, new) {
        for (path, text) in [&paths.0, &paths.1].into_iter().zip(before) {
            match text {
                Some(text) => write_file(path, &text, 0o600, 0)?,
                None => fs::remove_file(path).map_err(e)?,
            }
        }
        let _ = reload_service("nginx");
        return Err(error);
    }
    Ok(json!({ "warning": (!missing.is_empty()).then(|| format!("Installed, but the certificate does not cover: {}", missing.join(", "))) }))
}

/// Certificates about to expire: Let's Encrypt renews 30 days before, so at 14 something is failing.
pub fn expiring_certificates() -> Res<Vec<String>> {
    Ok(App::all()?.iter().filter(|a| a.ssl == "letsencrypt" || a.ssl == "custom").filter(|a| {
        cert_paths(a).is_some_and(|(crt, _)| Path::new(&crt).exists() && run(&["openssl", "x509", "-noout", "-checkend", "1209600", "-in", &crt]).is_err())
    }).map(|a| a.name.clone()).collect())
}
