# RunLocal

A free, self-hosted control panel for web servers: an open alternative to services such as RunCloud. It turns an Ubuntu or Debian machine into a place to host PHP, WordPress, Laravel, static, Node.js and Python sites, with no monthly fee and no third party holding your keys.

![The summary of a server: its usage, web apps, services and how to connect](docs/panel.png)

- **Web apps**: PHP from 7.4 up, chosen for each one, WordPress and Laravel ready to use, phpMyAdmin, and Node.js or Python programs kept running.
- **Deployment**: from Git on each push, with your own script, zero-downtime releases and one click to go back.
- **HTTPS** with Let's Encrypt, wildcards included, and your own nginx configs, tested before they are applied.
- **Backups** of files and database, on the server and in any S3-compatible storage, with staging copies and clones.
- **Security**: automatic patches, firewall, fail2ban, web firewall (WAF), and a review of what is left to improve.
- **Several servers** from one panel, users with roles, monitoring with alerts, a web console, an API and an MCP server for AI assistants.
- **In your language**: English, Spanish, French, German, Italian and Portuguese.

One Rust program is both the panel and the agent. It has not been through an outside security audit: treat it as a beta.

## Install

It needs a **clean** server or virtual machine with Ubuntu 22.04, 24.04 or 26.04, or Debian 12 or 13, on x86-64 or ARM (aarch64), and a user with sudo.

### On a server

```bash
curl -fsSL https://github.com/JCSP-DEV/runlocal/releases/latest/download/runlocal.tar.gz | tar -xz
cd runlocal && sudo ./install.sh
```

1. It asks which database to install: MariaDB, MySQL or PostgreSQL. To choose without being asked, `sudo ./install.sh postgresql` (or the variable `DATABASE`). There is one per server and it cannot be changed later. WordPress needs MariaDB or MySQL.
2. After a few minutes it prints the address of the panel, `https://<your server>:8443`, and the password of the user `admin`.
3. Open that address. The browser warns about the certificate because it is self-signed: go on. If the page does not load, open TCP port 8443 in the firewall of your provider, and also 80 and 443 for the sites.

Two things are missing in some systems: Debian does not have MySQL (choose MariaDB, which is compatible), and Ubuntu 22.04 does not have the web firewall (WAF).

### On your own computer

With Docker, on Linux, macOS or Windows:

```bash
git clone https://github.com/JCSP-DEV/runlocal.git && cd runlocal
docker compose up -d --build
docker compose exec runlocal runlocal passwd     # creates the admin user
```

Open <https://localhost:8443>. Create apps with domains such as `mysite.localhost`, which browsers resolve to your computer without editing anything. It comes with MariaDB; for another database, put `DATABASE=mysql` or `DATABASE=postgresql` before the second command, starting with empty volumes. The container runs privileged, because it holds a whole system with its own firewall: use it for local work, not to host public sites.

### From the source code

```bash
git clone https://github.com/JCSP-DEV/runlocal.git && cd runlocal
sudo ./install.sh
```

It compiles the panel first, which takes a few minutes and about 2 GB of RAM.

### Update

Repeat the same steps: your web apps, settings and database stay as they are. With Docker, `git pull && docker compose up -d --build`. Lost the password? `sudo runlocal passwd`, or `sudo runlocal passwd <user>`.

## Languages

The panel starts in the language of your browser. Choose another one when signing in or in **My account**. Alerts, logs and the command line are in English.

To correct a translation, edit `ui/lang/<language>.json`: each English text with its translation, where `{1}` and `{2}` stand for names and numbers. For a new language, copy one of those files, and add it to `LANGUAGES` in `ui/lang.js` and in `src/panel/server.rs`. `cargo test` checks that no text is missing in one of them.

## Add servers

Open **Servers → Add server** in the panel. The new server has to be a clean one with any of the systems above, and its TCP port 8443 must be open to the panel. You choose the database it gets.

- **Over SSH**: enter the IP, the user, and a password or a private key (with its passphrase if it has one). The user can be root or anyone with sudo. The panel installs the agent and links the server. The credentials are used once and never saved.
- **With a command**: the panel gives you a line to paste on the server. It works once, for one hour, and the server must be able to reach the panel.
- **Another processor**: a panel installed from a release can add both x86-64 and ARM servers. One compiled from this repository only has the program for its own type.
- **Already installed**: paste what `sudo runlocal link` prints there.

## Users

| Role | Can do |
| --- | --- |
| Admin | Everything, including the server, its security, other servers and the users |
| Manager | All web apps and databases |
| Developer | Deploy and work on the web apps assigned to them: code, files, logs, tasks, backups, keys |
| Viewer | See the web apps assigned to them and their logs |

The NGINX configs of the web apps are only for admins: nginx starts as root, so they are as powerful as root. Only admins can manage linked servers.

## Finding your way

The panel has three levels, and the address, the links above each title and the menu always say where you are:

- **Panel**: the list of servers, each with its state, usage, web apps and pending updates. Also the users, saved SSH keys, API tokens, panel settings and the record of what everyone has done.
- **Server**: its summary, web apps, databases, services, cron jobs and background workers (Supervisor) of all its web apps, who can connect over SSH, activity, security, logs and settings, such as its name, alerts and backup storage. The list next to **Servers** changes to another one and stays in the same section.
- **Web app**: its files, domains, HTTPS, deployment, backups, nginx, firewall, PHP and the rest.

Managers start at the server of the panel, and developers and viewers at their web apps.

**Ctrl K** goes to any page, server or web app, and also creates a web app or adds a server. A new web app opens on its own page with what it still needs (code, HTTPS, an SSH key, automatic backups), its folder and the exact `ssh` and `sftp` commands, ready to copy. Passwords that the panel makes are shown once, together with everything else needed to use them. Nothing you have written is lost without asking first, not even when the session ends.

## SSH keys

In **SSH keys**, give each key an alias and choose who signs in with it: root, `runlocal` or another system user, for good or for 12 hours. The list also shows the keys added by hand on the server; the alias is the comment of the key in `authorized_keys`. **Saved keys** keeps your team's keys to use them on other servers: deleting one from there does not take away the access already given.

## System users

Web apps belong to a Linux user of the server. `runlocal` is always there and is the default one; add others in **System users**. The files of an app are in `/home/<user>/webapps/<app>`, and what it needs besides them (releases, shared paths, sessions, its deploy key) in `/home/<user>/.runlocal/<app>`. These users have no password, only SSH keys.

**Web apps of the same user are not isolated.** PHP keeps each one in its own folder, but cron jobs, workers, deployments and SSH reach everything the user has, and so does a developer who is assigned just one of them. To keep apps apart, such as those of different customers, give each one its own system user.

Apps created before system users existed keep their own user and stay in `/home/<app>/app`. Deleting one of them deletes its user; deleting any other app never does.

To change the user of an app, go to its **Settings > System user**. The app is backed up, visitors see the maintenance page while its files are copied, and its releases, cron jobs, workers and deploy key go with it. The originals are deleted only when everything works; if something fails, the app stays as it was. SSH keys do not move. This also takes apps of older versions to `webapps`: their old user stays in **System users**, with anything else that was in its folder, until you delete it.

## Security updates

RunLocal does not look for vulnerabilities itself. The security team of Ubuntu or Debian does, and publishes the fixed packages in its security repository. On each server:

1. The system's `apt-daily` timer downloads the list of packages every day.
2. `apt-daily-upgrade` runs `unattended-upgrades` the next morning, which installs those that come from the security repository (or all of them, if you choose so in **Security**).
3. `needrestart` restarts the services that were still using the old library, so there is a cut of about a second.
4. A new kernel needs a reboot: RunLocal tells you, or does it at the time you choose.

If a patch is still missing after two days, or the daily search itself stops working, RunLocal shows it in **Security** and sends an alert.

**Apply security patches** in the panel does the same at once. This covers the packages of the system and the extra PHP versions, which come from [packages.sury.org](https://packages.sury.org). It does not cover what your apps bring along, such as Composer or npm dependencies. WordPress plugins and themes are updated from each site's **WordPress** tab, when you ask.

## When a site stops working

Every 5 minutes each server opens the front page of its web apps, and every minute while one fails. An error 5xx or no answer in 20 seconds counts as a failure; a 404 or a password prompt does not. The list of web apps shows it after two failures in a row, and the alert goes out after three, together with the other sites that fail at the same time. Web apps in maintenance, being deployed or that have never worked yet do not alert. Turn it off for one of them in its **Settings**.

These visits do not appear in the access log or in the statistics. They are made from inside the server, so they do not notice a wrong DNS record, a closed port or the whole server being down. For the last one, the panel checks its linked servers every minute and uses its own alerts, set in the **Settings** of the server of the panel. Nobody watches that one: use an outside service if you need it.

## Redis and Node.js

PHP versions are the only software that the panel installs. These are added from the server's console:

```bash
sudo runlocal install redis      # then turn it on in the settings of each app
sudo runlocal install node 24    # from deb.nodesource.com
sudo runlocal install python     # venv and pip, from Ubuntu: only for Python apps with a requirements.txt
```

Redis data is not part of the backups.

When the Docker container is created again, the PHP versions that apps use, Redis (if an app uses it) and Node.js are installed again by themselves, in the background.

## What it does

| Area | Features |
| --- | --- |
| Web apps | PHP, WordPress (installed and closed to strangers from the start), Laravel (a new project or your repository, with its database, `.env`, migrations, scheduler and queue worker), phpMyAdmin, Node.js and Python (with their program running, restarted after each deployment, on a port the panel chooses and passes in `$PORT`), static, and proxy to a local port. Each app has its own folder, PHP-FPM pool and logs, and runs as the system user you choose. Maintenance mode, a default app for unknown domains, and www redirects. |
| Staging | Clone an app, then copy files, the database or some tables in either direction. The other side is backed up first and put back if the copy fails. WordPress content gets the new domain. |
| PHP | 7.4 to 8.6 side by side, installed and removed from **Services > PHP and extras** (or with `sudo runlocal php 8.4`), all with the same extensions. Per-app version, process manager, limits and options such as time zone or `max_input_vars`. Dangerous functions are blocked from the start with a `disable_functions` list that admins and managers can edit; the command line (deployments, cron, workers) keeps them |
| Deployment | Git with deploy keys, a deploy script with templates and variables that is checked when you save it, deploy on push, GitHub and GitLab repositories connected from a list (the key and the webhook are added for you), optional zero-downtime releases with rollback, by hand or by itself when a site that worked stops answering |
| WordPress | Update the core, plugins and themes, with a backup first and an automatic way back if the site breaks. Sign in as an administrator without the password. Debug mode. |
| Checks | Before saving, and without touching what is running: scripts, cron and worker commands, nginx, headers, PHP options and the PHP, shell and JSON files you edit, with the line that fails and the programs that are missing. **Services** checks the whole server |
| Logs | Requests over time, and search by text, status, method and period in the access, error, PHP and cron logs, including past weeks |
| HTTPS | Let's Encrypt with automatic renewal (wildcards too, if the domain uses Cloudflare's DNS), your own certificate, or self-signed for local use. HSTS. |
| phpMyAdmin | Installed from its official site with its checksum verified, behind a visitor password, with root refused, a limit of sign-in attempts and only its public files reachable. Updated with one button, going back if it stops answering. It needs MySQL or MariaDB, and the web firewall stays off for it because its job is to send SQL. |
| Redis and Node.js | Optional. One private Redis per app, not shared; Node.js to build front ends, which Laravel deployments do by themselves |
| Databases | MariaDB, MySQL or PostgreSQL, chosen when the server is installed. Databases with their collation, users and who can use what; import and export. Imports and restores run with access to that database only, and an import that fails or is cut off leaves the database as it was |
| NGINX config | Per-app files with your own directives, each with a type that says where it goes (`location.http`, `headers`, `location.main-before`, `location.root`, `location.favicon`, `location.html`, `location.static`, `location.proxy`, `location.main`). They start from more than 40 predefined configs (WordPress, WooCommerce, Laravel, Symfony, Drupal, Joomla, Magento, PrestaShop, CORS, redirects, rate limits…), your own templates or nothing, and are tested before they are applied. Also response headers, blocking of SEO crawlers and scanners and a view of the generated file |
| Code editor | Line numbers, colours, indentation, matching brackets and the line of each error, for the NGINX configs, the deploy script, the PHP options and the file manager |
| Tasks | Cron jobs, with common schedules, “Run now” and how the last run went. Always-running workers (systemd) with their copies, folder, automatic start and restart, stop signal and time, and live log |
| Laravel tools | State (migrations, failed jobs, maintenance, caches), a fixed list of artisan commands, scheduler and queue worker in one click, and a `.env` editor that keeps the old file if Laravel does not start with the new one |
| Files | Browse (hidden files only when you ask), search, sort, edit, upload, download, move, compress, extract and change permissions, several at once (in a folder of more than 20,000 files, only part of them); SFTP with SSH keys |
| Backups | Files and database together, manual or automatic from every 6 hours to weekly, leaving out folders or tables if you want. Restore on the same app, another one or a new one. Optional copy to S3-compatible storage, from which they can be restored even if the server is lost, with as many copies there as you choose. The panel itself too, encrypted. An alert when an automatic backup fails or stops being made |
| Performance | Per-app nginx page cache with purge |
| Security | A review of what is worth changing, automatic security patches, scheduled reboots, firewall (on from the start on new servers), fail2ban, which blocks repeat offenders for longer each time, a limit of sign-in attempts on every app, the real address of visitors behind Cloudflare, SSH hardening, alerts when someone signs in over SSH and who is connected, per-app WAF (ModSecurity + OWASP rules) with its strictness, exceptions for WordPress and others, and what it has caught, password-protected sites |
| Services | Start, stop and restart. The ones that crash are started again by themselves, with an alert |
| Processes | What each app and each process is using right now |
| Monitoring | CPU, memory and disk history of the server; for each web app, its CPU, memory, disk and requests in the last hour, day and week, with its most visited pages, who visits most, the status codes and the slow PHP requests with the function they were stuck in (over 5 seconds, or what you set in its **PHP** settings). An alert when a web app or a linked server stops working and another when it is back. Server alerts with a threshold for each resource, alerts by email or to Slack, Discord or Telegram, also when a security patch stays uninstalled for two days, automatic backups stop or a certificate is about to expire |
| Several servers | Added over SSH or with one command, all managed from one panel |
| Access | Users with roles, shared SSH keys, for good or for 12 hours, optional list of allowed addresses, record of who did what |
| Console | A terminal of any of your servers in the browser, as root or as a system user. Only for admins, who write their password again |
| Automation | Everything the interface does is a [JSON API](docs/API.md) with tokens, and an MCP server for AI assistants |

Not included: Apache or OpenLiteSpeed, email hosting, DNS management, and two-factor sign-in.

## Good to know

- **Limit who can reach the panel.** Set your addresses in **Panel settings**, or use a VPN or an SSH tunnel. If you lock yourself out: `sudo runlocal allow-any`.
- Backups stay on the same disk until you set up external storage in the **Settings** of each server.
- **If you lose a server**, install RunLocal on another one, save the same storage in **Settings > Backup storage**, and restore each web app from the list below it. It comes back with its settings, files, database, cron jobs, workers and nginx configs. What does not travel: certificates (it gets a self-signed one until you issue another), the deploy key and webhook, SSH keys, and Redis data. Backups made before this existed do not have the settings: create a web app with the same name and restore them from its **Backups**.
- **If you lose the panel**, its users, linked servers, saved SSH keys, tokens and settings come back from a copy of the panel. Turn it on in **Settings > Backup storage > The panel itself**: with external storage there is one every day, and without it you can download one. It is encrypted with a password of yours, and without it nobody can open it, so keep it somewhere else. On the new server bring back the web apps first and then the panel, so that people keep their access to them.
- If several servers share a bucket, give each one a folder (`bucket/server-1`). Whoever can write to it decides what is restored, nginx configs included. RunLocal only deletes there the oldest automatic backups, and only if you choose how many to keep.
- Deleting an app keeps its database and backups. Restore it from **Settings > Cleanup**.
- In PostgreSQL everything in a database belongs to a role of its own called `<database>:o`, and its users act as it, so they can all change every table. Databases created outside the panel are listed, but their users are managed with `psql`. Copying single tables between staging and live fails, without changing anything, if a view or another table depends on them: copy the whole database.
- Backups of MariaDB and MySQL can be loaded on each other in the usual cases. PostgreSQL ones only on PostgreSQL.
- Linking a server gives the panel full control over it. Revoke it under **API tokens** in that server's own panel.

## API and AI assistants

Everything the panel does is a JSON API: see [docs/API.md](docs/API.md). Create a token in **API tokens**.

RunLocal is also an MCP server, so assistants such as Claude can look at your servers and work on them. They have three tools: read the reference, read data, and change things. Changing is a separate tool, so your assistant can ask you before each use.

The simplest way needs neither tokens nor certificates, because it goes through Docker or SSH. With Claude Code:

```bash
claude mcp add runlocal -- docker exec -i <container> runlocal mcp      # on your own computer; `docker compose ps` says its name
claude mcp add runlocal -- ssh root@your-server runlocal mcp            # on a server
```

It can also be reached over HTTPS, at `https://your-server:8443/mcp` with the header `Authorization: Bearer TOKEN`, but most assistants reject the self-signed certificate of the panel.

An assistant connected like this can do everything an admin can, on this server and on the linked ones. Logs, files and visits contain text written by strangers that may try to give it orders: do not let it make changes without asking you.

## How it works

State lives in SQLite (`/var/lib/runlocal`) and RunLocal generates the nginx, PHP-FPM, cron and systemd configuration from it. `runlocal sync` regenerates everything. Nginx changes are tested first and undone if nginx rejects them. Anything that touches an app's files runs as that app's user, never as root.

It runs as two processes:

- `runlocal-web` faces the network. It runs as the user `runlocal-web`, which has no permissions: it cannot read the database, become root or write to the disk. All it can do is pass requests to the agent.
- `runlocal`, the agent, checks who is asking and what they may do. It needs root to create users and configure services, but systemd takes away what it does not need, and it sees `/usr` and `/boot` as read-only. It only installs updates of what is already there: adding software is done from the server's console. The console of the browser is the exception: it runs outside those limits, as the user you choose.

That lowers the risk without removing it: the agent is still a root process, passwords and sessions pass through `runlocal-web`, and whoever signs in as an admin controls the server.

```
src/main.rs      commands of the `runlocal` program
src/db.rs        the database of the panel          src/system.rs   processes, jobs and services
src/panel/       web (faces the network, no privileges), server (API routes and transfers), access (users and
                 roles), remote (linked servers), enroll (adding servers), overview, backup (copies of the panel),
                 console (terminal), mcp (AI assistants)
src/apps/        web apps: lifecycle (create, change, clone, delete), validate, config (what is generated),
                 deploy, ssl, backups, storage (S3), moving, staging, tasks (cron and workers), nginx, waf,
                 files, logs, git, check, and wordpress, laravel, phpmyadmin, programs (Node.js and Python)
src/host/        the server: setup, security, users, keys, php, database, addons (Redis, Node.js, Python)
src/monitor/     history and alerts, usage of each web app, uptime, processes
src/scripts/     what runs as the user of a web app or on a new server, by task
docs/API.md      reference of the API, which the MCP server also gives
ui/              interface: core.js (what all pages use), lang.js and lang/ (translations), pages/, editor.js, vendor/ (the terminal), style.css, and app.js (menus and
                 addresses). src/panel/server.rs joins them, in order, into one file
tests/           against real servers in containers
packages.txt     what the server needs, for install.sh and the Dockerfile
```

## Tests

```bash
cargo test
node tests/lang.js                            # how the panel translates
tests/e2e.py <container> <password>           # against a disposable container
tests/e2e_network.py <container> <password>   # WordPress, Laravel, Redis, Node.js and PHP installs
tests/e2e_enroll.py <container> <password> <image>   # adding servers over SSH and with the command
tests/e2e_update.py <container> <password> <new binary>   # from a version without system users
```

## Security problems

Do not open an issue for them, because everyone can read it. Use **Security > Report a vulnerability** in this repository, which is private.

## License

[AGPL-3.0](LICENSE): use it, change it and share it for free. Whoever offers a changed version to others, also over the network, has to give them its source code. The terminal in `ui/vendor` is [xterm.js](https://github.com/xtermjs/xterm.js), with [its own MIT license](ui/vendor/LICENSE).
