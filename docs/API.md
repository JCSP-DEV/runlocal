# RunLocal API

Everything the panel does goes through this API. It is JSON over HTTPS on port 8443, under `/api/`.

- **Token**: create one in **API tokens** and send it as `Authorization: Bearer TOKEN`. It can do everything an admin can, including acting as root. Revoke it on the same page.
- **Answers**: `{"ok": …}` when it works, `{"error": "why"}` when it does not (400; 401 without a valid token, 403 from an address that is not allowed).
- **Linked servers**: the routes of the server are the same on each one. `/api/apps` is the server of the panel and `/api/@3/apps` the linked server with ID 3, from `GET servers`.
- **Jobs**: what takes long answers `{"job": 12}`. Read `GET jobs/12` until `status` is `ok` or `error`; `log` says what happened.
- **Certificate**: the panel's is self-signed. With curl, use `-k` only on your own computer; elsewhere, `--pinnedpubkey` with the last part of what `sudo runlocal link` prints (which also contains a token: do not share it).

```bash
curl -sk -H "Authorization: Bearer $TOKEN" https://localhost:8443/api/apps
curl -sk -H "Authorization: Bearer $TOKEN" https://localhost:8443/api/apps/shop/deploy -d '{}'
```

In the tables, `{app}` is the name of a web app, other names in braces are IDs or names from the lists, and fields marked with * are required. Yes or no fields are `true` or `false`.

## Server

| Route | What it does |
| --- | --- |
| `GET me` | Who you are, version of RunLocal, installed PHP versions, database engine and what else the server has |
| `GET status` | CPU, memory, disk, load and system |
| `GET summary` | Web apps, updates and warnings of the server |
| `GET metrics` | History of CPU, memory and disk |
| `GET usage` | What each web app uses |
| `GET processes` | What is running, by web app |
| `GET checks` | Whether nginx, PHP and the rest have a valid configuration |
| `GET services` | Services and their state |
| `POST services/{name}` | `action`*: start, stop or restart |
| `GET healing` | Whether services that crash are started again |
| `POST healing` | `on`* |
| `POST reboot` | Restarts the server |
| `GET jobs?app={app}` | The last 50 jobs, of one web app or of all of them |
| `GET jobs/{id}` | State and log of a job |
| `GET events` | The last 200 things done, by whom and from where |
| `GET server-logs/{log}` | `system`, `nginx`, `database`, `ssh`, `fail2ban` or `panel` |
| `GET crons` | Cron jobs of all web apps |
| `GET workers` | Workers of all web apps |

## Web apps

| Route | What it does |
| --- | --- |
| `GET apps` | All web apps |
| `POST apps` | Creates one. `name`* (lowercase, digits and dashes), `type`*: php, static, proxy, node, python, wordpress, laravel or phpmyadmin, `domains`* (separated by spaces), `owner` (system user, `runlocal` by default), `php`, `public_path`. For proxy: `port`*. For node, python and laravel: `repo`, `branch`. For node and python: `command`, `directory`, `port`, `deploy_script`. For laravel: `scheduler`, `queue`. For wordpress: `wp_title`*, `wp_user`*, `wp_email`*, `wp_password`*. For phpmyadmin: `auth_user`*, `auth_password`* |
| `GET apps/{app}` | Everything about one: settings, cron jobs, workers, SSH keys, deploy key and webhook |
| `PATCH apps/{app}` | Changes only the fields sent. See [Settings of a web app](#settings-of-a-web-app) |
| `DELETE apps/{app}` | `confirm`*: its name. `backup`: make one first (yes by default). Its database and backups stay |
| `POST apps/{app}/check` | Checks without saving. Settings such as `headers` or `php_ini`, a script in `deploy_script` or `command`, or a `file` with its `text` |
| `POST apps/{app}/clone` | `name`*, `domains`*, `owner`, `backup` (name of one, to clone from it), `port` (for apps with a port of their own), `hide_user` and `hide_password` (to ask visitors for them) |
| `POST apps/{app}/owner` | `owner`*: moves it to another system user |
| `POST apps/{app}/ssl` | `mode`*: none, selfsigned, letsencrypt or custom. `force`: redirect HTTP to HTTPS. For custom: `certificate`*, `private_key`* |
| `GET apps/{app}/config` | The nginx and PHP-FPM configuration generated |
| `POST apps/{app}/purge` | Empties its page cache |
| `POST apps/{app}/keys` | `key`*: SSH public key for its system user. `name`, `temporary` (12 hours) |
| `DELETE apps/{app}/keys` | `key`* |
| `GET apps/{app}/usage?hours={hours}` | CPU, memory, disk and requests |
| `GET apps/{app}/visits?hours={hours}` | Most visited pages, visitors and status codes |
| `GET apps/{app}/slow?hours={hours}` | Slow PHP requests and where they were stuck |
| `GET apps/{app}/waf` | Rules of the web firewall matched lately |
| `GET apps/{app}/logs/{log}` | `access`, `error`, `php`, `cron` or `worker-ID`. Filters: `q` (text), `status`, `method`, `from` and `to` (seconds since 1970) |

### Settings of a web app

| Field | Meaning |
| --- | --- |
| `domains`, `www` (add or remove), `public_path`, `port`, `default_app` | Where it answers |
| `php`, `memory_mb`, `upload_mb`, `post_mb`, `max_seconds`, `php_ini` (lines of `name = value`), `disable_functions`, `slow_seconds` | PHP |
| `php_pm` (ondemand, dynamic or static), `max_children`, `max_requests`, `pm_start`, `pm_min_spare`, `pm_max_spare` | PHP processes |
| `repo`, `branch`, `deploy_script`, `atomic` (zero-downtime releases), `shared` (paths that survive them) | Deployment |
| `db_name`, `redis`, `cache_minutes` | Database, Redis and page cache |
| `backup_daily` (automatic backups), `backup_every` (6, 12, 24 or 168 hours), `backup_keep`, `backup_exclude`, `backup_skip_tables` | Backups |
| `waf` (off, detect or block), `waf_level` (1 to 4), `waf_app`, `waf_exclude`, `block_bots` | Protection |
| `hsts`, `headers` (lines of `Name: value`), `auth_user` with `auth_password` (asks visitors for them; empty to stop), `maintenance`, `uptime` (alert when it does not answer) | Visitors |

## Deployment and tasks

| Route | What it does |
| --- | --- |
| `POST apps/{app}/deploy` | Deploys from Git. `force`: discards changes made on the server |
| `GET apps/{app}/releases` | Releases kept, with zero-downtime deployments |
| `POST apps/{app}/rollback` | `release`*: goes back to it |
| `GET git/repositories` | Repositories of the connected GitHub and GitLab accounts |
| `POST apps/{app}/connect` | `repo`*: `github:owner/name` or `gitlab:group/name`. `branch`. Adds the deploy key and the webhook there |
| `POST apps/{app}/crons` | `schedule`* (five fields), `command`* |
| `PATCH apps/{app}/crons/{id}` | The same two |
| `POST apps/{app}/crons/{id}` | Runs it now |
| `DELETE apps/{app}/crons/{id}` | Deletes it |
| `POST apps/{app}/workers` | `command`*, `procs`, `directory`, `auto_start`, `auto_restart`, `stop_signal`, `stop_seconds` |
| `PATCH apps/{app}/workers/{id}` | Only the fields sent |
| `POST apps/{app}/workers/{id}` | `action`*: start, stop, restart or delete |
| `GET apps/{app}/sync` | What can be copied between a staging copy and its live app |
| `POST apps/{app}/sync` | On the staging copy. `direction`*: push (to live) or pull. `files`, `keep` (paths not to touch), `database`, `tables` (only these) |

## Files and backups

| Route | What it does |
| --- | --- |
| `POST apps/{app}/files/{operation}` | `list`, `read`, `mkdir`, `delete`, `rename` (`to`*) or `chmod` (`mode`*), with `path`* inside the web app |
| `POST apps/{app}/files/{operation}` | `zip`: `path`*, `name`*, `items`* (names). `unzip`: `path`*, `name`*, `replace` |
| `PUT upload?app={app}&path={path}` | Writes a file. The body is its content, without JSON |
| `PUT upload?database={name}` | Imports a dump into a database. `empty=1` empties it first |
| `POST ticket` | For a download: `app` with `path` or `backup`, `database`, or `panel`. Then open `/api/download?ticket=…` within a minute |
| `GET apps/{app}/backups` | Backups on the server |
| `GET apps/{app}/stored` | Backups in the external storage |
| `POST apps/{app}/backups` | Makes one |
| `POST apps/{app}/backups/{file}` | Restores it. `to`: another web app that receives it |
| `DELETE apps/{app}/backups/{file}` | Deletes it from the server |
| `GET leftovers` | Backups of deleted web apps |
| `GET stored` | Web apps in the external storage that are not on this server |
| `POST leftovers/{app}` | `backup`*: creates the web app again from it. `domains`, `owner` |
| `DELETE leftovers/{app}` | `confirm`*: its name. Deletes those backups for good |

## NGINX

| Route | What it does |
| --- | --- |
| `GET apps/{app}/nginx` | Configs of a web app and the types there are |
| `POST apps/{app}/nginx` | `configs`*: list of `{name, type, text, enabled}` |
| `POST apps/{app}/nginx/check` | Tests them without saving |
| `PATCH apps/{app}/nginx/{id}` | `name`, `type`, `text`, `enabled` |
| `DELETE apps/{app}/nginx/{id}` | Deletes it |
| `GET nginx-templates` | Your templates |
| `POST nginx-templates` | `name`*, `type`*, `text`* |
| `DELETE nginx-templates/{id}` | Deletes it |

## WordPress, Laravel and phpMyAdmin

| Route | What it does |
| --- | --- |
| `GET apps/{app}/wordpress` | Version, plugins, themes, users and updates |
| `POST apps/{app}/wordpress/update` | `items`*: `core`, `plugin:…`, `theme:…`. It makes a backup first |
| `POST apps/{app}/wordpress/login` | `user`*: ID. A link that signs in once |
| `POST apps/{app}/wordpress/debug` | `on`* |
| `POST apps/{app}/laravel` | Sets up Laravel on a PHP web app with a repository. `scheduler`, `queue` |
| `GET apps/{app}/laravel` | Migrations, failed jobs, maintenance and the commands there are |
| `POST apps/{app}/laravel/run` | `command`*: one of that list |
| `GET apps/{app}/laravel/env` | Its `.env` |
| `POST apps/{app}/laravel/env` | `text`*: the whole file |
| `GET apps/{app}/phpmyadmin` | Version, and whether there is a newer one |
| `POST apps/{app}/phpmyadmin/update` | Updates it |

## Databases

| Route | What it does |
| --- | --- |
| `GET databases` | Databases, users and which web app uses each one |
| `POST databases` | `name`*, `collation`, `user`: true for a new one with the same name, or the name of one that exists |
| `DELETE databases/{name}` | `confirm`*: its name |
| `POST dbusers` | `name`*, `database`. Answers with the password |
| `DELETE dbusers/{name}` | Deletes it |
| `POST dbusers/{name}/password` | Gives it a new password |
| `POST dbusers/{name}/grant` | `database`*, `revoke` |

## PHP and security

| Route | What it does |
| --- | --- |
| `GET php` | Versions, installed or not |
| `POST php` | `version`*: installs it |
| `DELETE php/{version}` | Removes it |
| `POST php/cli` | `version`*: the one of the server |
| `GET security` | What is well (`ok`) and what is worth changing, the `urgent` first. Those of a web app say which (`app`) |
| `GET firewall` | State and rules |
| `POST firewall` | `active`* |
| `POST firewall/rules` | `action`*: allow or deny, `port`*, `proto`*: tcp or udp, `source` |
| `DELETE firewall/rules` | `rule`*: as `GET firewall` writes it |
| `GET fail2ban` | Blocked addresses |
| `POST fail2ban` | `jail`*, `ip`*, `ban`* |
| `GET ssh` | SSH settings and who is connected |
| `POST ssh` | `password`*, `root_login`*: yes, prohibit-password or no |
| `POST ssh/alerts` | `alert`*, `trusted` (addresses) |
| `GET updates` | Pending updates |
| `POST updates` | `mode`*: off, security or all. `reboot_time`: HH:MM or empty |
| `POST updates/run` | `all`: not only the security ones |

## Access

| Route | What it does |
| --- | --- |
| `GET servers` | Linked servers |
| `POST servers` | `name`*, `code`*: what `runlocal link` prints |
| `POST servers/ssh` | `name`*, `address`*, `user`*, `port`*, `method`*: password or key, with `password`, or `key` and `passphrase`; `sudo_password`, `database` |
| `POST servers/invite` | `name`*, `address`*, `hub`* (address of this panel), `database`. Answers with the command to paste there |
| `PATCH servers/{id}` | `name`* |
| `DELETE servers/{id}` | Unlinks it |
| `GET users` | People who can sign in to the panel |
| `POST users` | `name`*, `password`*, `role`*: admin, manager, developer or viewer, `apps` (names) |
| `PATCH users/{id}` | `role`*, `apps`, `password` |
| `DELETE users/{id}` | Deletes it |
| `POST password` | `current`*, `new`*. Only when signed in, not with a token |
| `GET tokens` | API tokens, without their value |
| `POST tokens` | `name`*. It is the only time the token is shown |
| `DELETE tokens/{id}` | Revokes it |
| `GET keys` | Saved SSH keys |
| `POST keys` | `name`*, `key`* |
| `DELETE keys/{id}` | Deletes it from the list, not from the servers |
| `GET ssh-access` | Which keys sign in as each user of the server |
| `POST ssh-access` | `user`*: root or a system user, `key`*, `name`, `temporary` (12 hours) |
| `DELETE ssh-access` | `user`*, `key`* |
| `GET system-users` | System users that run web apps |
| `POST system-users` | `name`* |
| `DELETE system-users/{name}` | `confirm`*: its name |
| `POST console` | Opens a terminal. `user`*: root or a system user, `cols`*, `rows`*. Then `GET console/{id}` is a stream with what it writes, and closing it closes the terminal |
| `POST console/{id}` | `data` (what is typed), or `cols` and `rows` |

## Settings

| Route | What it does |
| --- | --- |
| `GET settings` | All of them, without passwords |
| `POST settings` | `email` (for Let's Encrypt), `alert_url`, `alert_cpu`, `alert_memory`, `alert_disk` (percentages, 0 for never). Send all of them |
| `POST settings/name` | `name`*: of the server |
| `POST settings/ips` | `allowed_ips`: addresses and networks that can use the panel. Empty for all |
| `POST settings/test-alert` | Sends one |
| `POST settings/mail` | `host`, `port`, `user`, `password`, `from`, `to` |
| `POST settings/git` | `provider`*: github or gitlab, `token`, `url` |
| `POST settings/cloudflare` | `token` |
| `POST settings/s3` | `endpoint`*, `region`, `bucket`*, `key`*, `secret`*, `keep`: automatic copies of each web app to leave there, 0 for all |
| `GET settings/panel` | Copies of the panel in the storage |
| `POST settings/panel` | `password`: saves it and makes a copy |
| `POST settings/panel/restore` | `password`*, and `file` (from that list) or `text` (the content of a downloaded copy). Replaces users, tokens, servers, keys and settings |
