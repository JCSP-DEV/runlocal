#!/usr/bin/env python3
"""Checks that need Internet access: WordPress and installing another PHP version. Same usage as e2e.py."""
import pathlib
source = (pathlib.Path(__file__).parent / "e2e.py").read_text()
helpers, runner = source.split("def t_auth")[0], source[source.index("\ntoken = api("):]
exec(compile(helpers, "helpers", "exec"))


def t_wordpress():
    if engine() == "postgresql":
        raise Skip("WordPress does not work with PostgreSQL")
    job_ok(api("POST", "apps", {"type": "wordpress", "name": "my-blog", "domains": "blog.localhost", "php": PHP, "wp_title": "It's \"mine\"",
                                "wp_user": "ana", "wp_email": "ana@example.com", "wp_password": "it's-a-l0ng-one"}))
    page = site("blog.localhost")
    assert page.endswith("200") and "It&#039;s" in page, page[-1500:]
    login = site("blog.localhost", "/wp-login.php", "-i -H 'Cookie: wordpress_test_cookie=WP%20Cookie%20check' --data-urlencode log=ana --data-urlencode \"pwd=it's-a-l0ng-one\"")
    assert "wordpress_logged_in" in login, login[:800]
    assert "already installed" in site("blog.localhost", "/wp-admin/install.php").lower()
    api("POST", "apps/my-blog/ssl", {"mode": "selfsigned"})
    assert "https://blog.localhost/wp-" in site("blog.localhost", scheme="https")
    # links inside the content, also in serialized data, follow each copy
    query = sql
    query("my_blog", """update wp_posts set post_content='<a href="https://blog.localhost/x">' where ID=1; insert into wp_options (option_name, option_value) values ('t', 'a:1:{i:0;s:25:"https://blog.localhost/ñ";}')""")
    job_ok(api("POST", "apps/my-blog/clone", {"name": "blog2", "domains": "blog2.localhost"}))
    content = "select post_content from wp_posts where ID=1; select option_value from wp_options where option_name='t'"
    assert query("blog2", content) == '<a href="http://blog2.localhost/x">\na:1:{i:0;s:25:"http://blog2.localhost/ñ";}', query("blog2", content)
    query("blog2", "update wp_options set option_value='New title' where option_name='blogname'")
    job_ok(api("POST", "apps/blog2/sync", {"direction": "push", "files": True, "database": True}))
    page = site("blog.localhost", scheme="https")
    assert "New title" in page and "blog2" not in page and page.endswith("200"), page[-1500:]
    assert "https://blog.localhost/x" in query("my_blog", content)
    assert "New title" in site("blog2.localhost") and "DB_NAME', 'blog2'" in sh("cat /home/runlocal/webapps/blog2/wp-config.php")
    for name in ("my-blog", "blog2"):
        job_ok(api("DELETE", "apps/" + name, {"confirm": name, "backup": False}))
        db = name.replace("-", "_")
        api("DELETE", "databases/" + db, {"confirm": db})
        api("DELETE", "dbusers/" + db)


def t_wordpress_tools():
    if engine() == "postgresql":
        raise Skip("WordPress does not work with PostgreSQL")
    job_ok(api("POST", "apps", {"type": "wordpress", "name": "press", "domains": "press.localhost", "php": PHP, "wp_title": "Press",
                                "wp_user": "ana", "wp_email": "ana@example.com", "wp_password": "it's-a-l0ng-one"}))
    # WordPress brings its own list of authorities: behind a proxy that inspects traffic it needs one more
    sh("""cd /home/runlocal/webapps/press; [ ! -f /usr/local/share/ca-certificates/agent.crt ] || cat /usr/local/share/ca-certificates/agent.crt >> wp-includes/certificates/ca-bundle.crt
        old() { rm -rf wp-content/plugins/classic-editor; curl -fsSL -o /tmp/p.zip https://downloads.wordpress.org/plugin/classic-editor.1.6.3.zip && unzip -qo /tmp/p.zip -d wp-content/plugins; chown -R runlocal: wp-content; }; old""")
    assert api("GET", "apps/press")["wordpress"]
    w = api("GET", "apps/press/wordpress")
    plugin = next(i for i in w["items"] if "classic-editor" in i["id"])
    assert w["admins"] == [[1, "ana"]] and plugin["version"] == "1.6.3" and plugin["new"], w
    # an update that breaks the site is undone
    sh("""mkdir -p /home/runlocal/webapps/press/wp-content/mu-plugins; cat > /home/runlocal/webapps/press/wp-content/mu-plugins/t.php <<'P'
<?php add_action('upgrader_process_complete', function () { file_put_contents(__DIR__ . '/u.php', '<?php nope();'); });
P
chown -R runlocal: /home/runlocal/webapps/press/wp-content/mu-plugins""")
    j = job(api("POST", "apps/press/wordpress/update", {"items": [plugin["id"]]}))
    assert j["status"] == "error" and "undone" in j["log"], j["log"]
    assert "1.6.3" in sh("cat /home/runlocal/webapps/press/wp-content/plugins/classic-editor/classic-editor.php") and site("press.localhost").endswith("200")
    sh("rm -r /home/runlocal/webapps/press/wp-content/mu-plugins")
    j = job_ok(api("POST", "apps/press/wordpress/update", {"items": [plugin["id"]]}))
    assert "Updated: Classic Editor" in j["log"], j["log"]
    w = api("GET", "apps/press/wordpress")
    assert next(i for i in w["items"] if i["id"] == plugin["id"])["version"] == plugin["new"]
    # one-use sign-in
    link = api("POST", "apps/press/wordpress/login", {"user": 1})["url"].split("press.localhost")[1]
    out = site("press.localhost", link, "-i")
    assert "wordpress_logged_in" in out and "/wp-admin/" in out and "wordpress_logged_in" not in site("press.localhost", link, "-i")
    link = api("POST", "apps/press/wordpress/login", {"user": 1})["url"].split("press.localhost")[1]
    sh(f"sed -i -E 's/time\\(\\) > [0-9]+/time() > 5/' /home/runlocal/webapps/press{link}")
    assert "expired" in site("press.localhost", link, "-i")
    assert "not an administrator" in rejected("POST", "apps/press/wordpress/login", {"user": 99})
    api("POST", "apps/press/wordpress/debug", {"on": True})
    sh("cd /home/runlocal/webapps/press; echo '<?php require \"wp-load.php\"; trigger_error(\"find me\");' > t.php; chown runlocal: t.php")
    assert "find me" not in site("press.localhost", "/t.php")
    assert any("find me" in l for l in api("GET", "apps/press/logs/php?q=find")["lines"]) and api("GET", "apps/press/wordpress")["debug"]
    api("POST", "apps/press/wordpress/debug", {"on": False})
    assert "WP_DEBUG" not in sh("cat /home/runlocal/webapps/press/wp-config.php") and site("press.localhost").endswith("200")
    job_ok(api("DELETE", "apps/press", {"confirm": "press", "backup": False}))
    api("DELETE", "databases/press", {"confirm": "press"})
    api("DELETE", "dbusers/press")


def t_phpmyadmin():
    import html, re
    host, home, visitor = "pma.localhost", "/home/runlocal/webapps/pma", "-u ana:visitor-pass-1"
    api("POST", "databases", {"name": "stock", "user": False})
    password = api("POST", "dbusers", {"name": "clerk", "database": "stock"})["password"]
    api("POST", "databases", {"name": "private", "user": False})
    sh("mariadb stock -e 'create table fruit (id int, name varchar(20)); insert into fruit values (1, \"mango\"), (2, \"lemon\")'")
    create = {"type": "phpmyadmin", "name": "pma", "domains": host, "php": PHP, "auth_user": "ana", "auth_password": "visitor-pass-1"}
    traces = lambda: sh("ls -d /home/runlocal/webapps/pma* /home/runlocal/.runlocal/pma /etc/nginx/sites-enabled/runlocal-pma* /etc/nginx/runlocal/pma* /etc/php/*/fpm/pool.d/runlocal-pma* /var/log/runlocal/pma 2>/dev/null; true")

    # an installation that fails leaves nothing behind
    sh("cp /etc/hosts /root/hosts; echo '127.0.0.1 files.phpmyadmin.net' >> /etc/hosts")
    j = job(api("POST", "apps", create))
    sh("cat /root/hosts > /etc/hosts")
    assert j["status"] == "error" and "Rolling back" in j["log"], j["log"]
    assert traces() == "" and all(a["name"] != "pma" for a in api("GET", "apps")), traces()

    job_ok(api("POST", "apps", create))
    assert not sh(f"ls -d {home}.new {home}.old {home}/setup {home}/examples 2>/dev/null; true")
    assert sh(f"stat -c '%a %U' {home}/config.inc.php {home}/.tmp") == "600 runlocal\n700 runlocal"
    assert "runlocal-check" not in sh("cat /etc/nginx/runlocal/pma.htpasswd") and sh("wc -l < /etc/nginx/runlocal/pma.htpasswd") == "1"

    # the visitor password comes before anything, and guessing it is slowed down
    assert site(host).endswith("401") and site(host, "/", "-u ana:wrong").endswith("401")
    headers = site(host, "/", visitor + " -i")
    assert "X-Robots-Tag: noindex" in headers and "runlocal_pass=" in headers and "runlocal_pass=" not in site(host, "/", "-u ana:wrong -i")

    jar = "/root/pma-jar"
    sh(f"rm -f {jar}*")
    def visit(path="/", post=None, jar=jar):
        data = "".join(f" --data-urlencode '{k}={v}'" for k, v in (post or {}).items())
        return html.unescape(site(host, path, f"-L {visitor} -b {jar} -c {jar}{data}"))
    def token(page):
        return re.search(r'name="token" value="([^"]+)"', page)[1]
    def sign_in(user, password, jar=jar):
        return visit("/index.php?route=/", {"pma_username": user, "pma_password": password, "server": 1, "token": token(visit(jar=jar))}, jar)

    # only the public files exist
    for path in ("/config.inc.php", "/setup/", "/setup/index.php", "/vendor/autoload.php", "/libraries/config.default.php", "/templates/login/form.twig", "/sql/create_tables.sql", "/.tmp/attempts", "/composer.json", "/RELEASE-DATE-5.2.3", "/locale/es/LC_MESSAGES/phpmyadmin.mo", "/libraries%2fconfig.default.php", "/js/../libraries/config.default.php", "/index.php/../config.inc.php"):
        page = site(host, path, f"--path-as-is {visitor} -b {jar}")
        assert page.endswith(("404", "403")), path + page[-300:]
    for path in ("/js/dist/common.js", "/themes/pmahomme/css/theme.css", "/favicon.ico", "/js/messages.php?l=en&v=1"):
        assert site(host, path, f"{visitor} -b {jar} -o /dev/null").endswith("200"), path

    assert "pma_username" in sign_in("clerk", "nope") and "pma_username" in sign_in("root", "")
    assert "Access denied!" in sign_in("root", "x") # phpMyAdmin itself says it, without asking the database
    page = sign_in("clerk", password)
    assert "pma_username" not in page and page.endswith("200"), page[-1500:]
    # normal use is many requests in a row, almost all of them POST to index.php
    for _ in range(40):
        page = visit("/index.php?route=/database/structure&db=stock")
        assert page.endswith("200") and "fruit" in page, page[-1500:]
    page = visit("/index.php?route=/sql", {"db": "stock", "table": "fruit", "sql_query": "SELECT name FROM fruit WHERE id = 1 UNION SELECT user()", "token": token(page), "ajax_request": "true"})
    assert '"success":true' in page and "mango" in page and "clerk@localhost" in page, page[-1500:]
    page = visit("/index.php?route=/sql", {"db": "private", "sql_query": "SHOW TABLES", "token": token(visit()), "ajax_request": "true"})
    assert '"success":false' in page, page[-1500:]
    assert "fopen" not in sh("cat /var/log/runlocal/pma/php.log") and "atal" not in sh("cat /var/log/runlocal/pma/php.log"), sh("tail -5 /var/log/runlocal/pma/php.log")
    for change in ({"waf": "block"}, {"cache_minutes": 5}, {"repo": "https://github.com/a/b.git"}):
        assert "phpMyAdmin" in rejected("PATCH", "apps/pma", change)

    # an older version is updated, keeping the configuration
    old = "https://files.phpmyadmin.net/phpMyAdmin/5.2.1/phpMyAdmin-5.2.1-all-languages.tar.gz"
    older = f"""cd /home/runlocal/webapps && cp -p pma/config.inc.php /root/kept.php && rm -rf pma && mkdir pma && curl -fsSL {old} | tar -xz -C pma --strip-components=1
        cp -p /root/kept.php pma/config.inc.php; mkdir -m 700 pma/.tmp; chown -R runlocal: pma; sleep 3"""
    sh(older)
    info = api("GET", "apps/pma/phpmyadmin")
    assert info["version"] == "5.2.1" and info["new"] and not info["problem"], info
    j = job_ok(api("POST", "apps/pma/phpmyadmin/update", {}))
    assert "Updated from 5.2.1" in j["log"], j["log"]
    assert api("GET", "apps/pma/phpmyadmin") == {"version": info["new"], "new": None, "problem": None}
    sh(f"cmp /root/kept.php {home}/config.inc.php; ! ls -d {home}.old {home}/setup 2>/dev/null")
    assert "fruit" in visit("/index.php?route=/database/structure&db=stock") # still signed in

    # an update that does not answer is undone
    sh(older + "; echo 'if (is_dir(__DIR__ . \"/vendor\") && ! is_dir(__DIR__ . \"/setup\")) { exit; }' >> pma/config.inc.php")
    j = job(api("POST", "apps/pma/phpmyadmin/update", {}))
    assert j["status"] == "error" and "5.2.1 is back" in j["log"], j["log"]
    assert api("GET", "apps/pma/phpmyadmin")["version"] == "5.2.1"
    time.sleep(3)
    assert "pma_username" in visit(jar=jar + "2")

    # guessing: the visitor password from an address without the cookie, and database users once inside
    codes = [site(host, "/", f"-o /dev/null -u ana:guess{n}")[-3:] for n in range(45)]
    assert codes[-1] == "429" and "401" in codes, codes
    assert visit(jar=jar).endswith("200")
    codes = [visit("/index.php?route=/", {"pma_username": "clerk", "pma_password": f"guess{n}"})[-3:] for n in range(25)]
    assert codes[-1] == "429" and visit().endswith("200"), codes

    job_ok(api("DELETE", "apps/pma", {"confirm": "pma", "backup": False}))
    assert traces() == "", traces()
    for db in ("stock", "private"):
        api("DELETE", "databases/" + db, {"confirm": db})
    api("DELETE", "dbusers/clerk")


def t_laravel():
    for name, more in (("shop", {"queue": True}), ("shop-git", {"repo": "https://github.com/laravel/laravel.git", "branch": "12.x"})):
        job_ok(api("POST", "apps", {"type": "laravel", "name": name, "domains": name + ".localhost", "php": PHP, **more}))
        page = site(name + ".localhost")
        assert page.endswith("200") and "Laravel" in page, page[-1500:]
        a = api("GET", "apps/" + name)
        assert a["db_name"] == name.replace("-", "_") and a["crons"][0]["command"] == "php artisan schedule:run"
        assert f"DB_CONNECTION={'pgsql' if engine() == 'postgresql' else 'mysql'}" in sh(f"cat /home/runlocal/webapps/{name}/.env")
        assert "Ran" in sh(f"cd /home/runlocal/webapps/{name} && runuser -u runlocal -- php artisan migrate:status")
        assert site(name + ".localhost", "/.env").endswith(("403", "404"))
        assert sh(f"stat -c '%a %U' /home/runlocal/webapps/{name}/.env") == f"600 runlocal"
    time.sleep(2)
    assert api("GET", "apps/shop")["workers"][0]["running"] == 1
    # the queue really works: a job pushed to the database is taken by the worker
    sh("cd /home/runlocal/webapps/shop && runuser -u runlocal -- php artisan tinker --execute \"Artisan::queue('make:command', ['name' => 'Queued']);\"")
    for _ in range(20):
        if sh("ls /home/runlocal/webapps/shop/app/Console/Commands/Queued.php 2>/dev/null; true"): break
        time.sleep(0.5)
    else:
        raise AssertionError("the worker did not run the job")
    # the tools
    info = lambda: api("GET", "apps/shop/laravel")
    state = info()["state"]
    assert api("GET", "apps/shop")["laravel"] and state["version"] and state["env"] == "production" and state["pending"] == [] and state["failed"] == 0 and state["storage"] and state["cached"], info()
    sh("cd /home/runlocal/webapps/shop && runuser -u runlocal -- php artisan make:migration create_things_table")
    assert len(info()["state"]["pending"]) == 1
    run = lambda command: job(api("POST", "apps/shop/laravel/run", {"command": command}))
    for command in ("migrate-status", "migrate", "optimize-clear", "optimize", "cache-clear", "queue-restart", "queue-failed", "queue-retry", "schedule-list", "storage-link"):
        j = run(command)
        assert j["status"] == "ok", (command, j["log"])
    assert info()["state"]["pending"] == []
    run("down")
    assert info()["state"]["down"] and site("shop.localhost").endswith("503")
    run("up")
    assert site("shop.localhost").endswith("200")
    rejected("POST", "apps/shop/laravel/run", {"command": "tinker"}), rejected("POST", "apps/shop/laravel/run", {"command": "migrate:fresh"})
    env = api("GET", "apps/shop/laravel/env")
    api("POST", "apps/shop/laravel/env", {"text": env.replace("APP_ENV=production", "APP_ENV=staging")})
    assert info()["state"]["env"] == "staging" and info()["state"]["cached"]
    changed = api("GET", "apps/shop/laravel/env")
    assert "does not start" in rejected("POST", "apps/shop/laravel/env", {"text": changed + "\nBAD VALUE = a b\n"})
    assert api("GET", "apps/shop/laravel/env") == changed and info()["state"]["cached"] and site("shop.localhost").endswith("200")
    assert sh("stat -c '%a %U' /home/runlocal/webapps/shop/.env; ls -a /home/runlocal/webapps/shop | grep -c runlocal- || true") == "600 runlocal\n0"
    job_ok(api("POST", "apps/shop-git/deploy", {}))
    api("PATCH", "apps/shop-git", {"atomic": True})
    job_ok(api("POST", "apps/shop-git/deploy", {}))
    assert "Laravel" in site("shop-git.localhost")
    # with releases, .env is a link to the shared one and stays so
    env = api("GET", "apps/shop-git/laravel/env")
    api("POST", "apps/shop-git/laravel/env", {"text": env + "EXTRA=1\n"})
    assert sh("test -L /home/runlocal/webapps/shop-git/.env && tail -1 /home/runlocal/.runlocal/shop-git/shared/.env") == "EXTRA=1"


def t_redis_and_node():
    """Needs `runlocal install redis` and `runlocal install node` first: this runs them."""
    sh("runlocal install redis; runlocal install node")
    job_ok(api("POST", "apps", {"type": "laravel", "name": "fast", "domains": "fast.localhost", "php": PHP}))
    assert sh("ls /home/runlocal/webapps/fast/public/build/manifest.json")
    api("PATCH", "apps/fast", {"redis": True})
    sh("""cd /home/runlocal/webapps/fast; sed -i -E '/^#? *(REDIS_|CACHE_STORE|SESSION_DRIVER)/d' .env
        printf 'REDIS_CLIENT=phpredis\\nREDIS_HOST=/run/runlocal-redis-fast/redis.sock\\nREDIS_PORT=0\\nCACHE_STORE=redis\\nSESSION_DRIVER=redis\\n' >> .env
        cd /home/runlocal/webapps/fast; setpriv --reuid runlocal --regid runlocal --clear-groups env HOME=/home/runlocal php artisan optimize""")
    assert site("fast.localhost").endswith("200")
    cli = "setpriv --reuid %s --regid %s --clear-groups redis-cli -s /run/runlocal-redis-fast/redis.sock dbsize"
    assert int(sh(cli % ("runlocal", "runlocal")).split()[-1]) > 0
    api("POST", "system-users", {"name": "snoop"})
    api("POST", "apps", {"type": "php", "name": "nosy", "domains": "nosy.localhost", "php": PHP, "owner": "snoop"})
    assert "denied" in sh(cli % ("snoop", "snoop") + " 2>&1", ok=False)
    assert any(s["name"] == "runlocal-redis@fast" and s["active"] == "active" for s in api("GET", "services"))
    api("PATCH", "apps/fast", {"redis": False})
    assert "inactive" in sh("systemctl is-active runlocal-redis@fast", ok=False)
    for name in ("fast", "nosy"):
        job_ok(api("DELETE", "apps/" + name, {"confirm": name, "backup": False}))
    api("DELETE", "databases/fast", {"confirm": "fast"})
    api("DELETE", "dbusers/fast")


def t_node_and_python_packages():
    sh("command -v npm || runlocal install node; runlocal install python")
    assert not api("POST", "apps", {"type": "node", "name": "nodey", "domains": "nodey.localhost"}).get("warning")
    assert "up and running" in site("nodey.localhost") and api("GET", "me")["python"]
    sh("""id git >/dev/null 2>&1 || useradd -m -s /bin/bash git; cd /home/git; rm -rf p.git p; mkdir -p .ssh; git init -q --bare -b main p.git; git clone -q p.git p 2>/dev/null; cd p; git config user.email a@b.c; git config user.name T; git checkout -q -b main
      echo 'gunicorn' > requirements.txt
      printf "def app(environ, start):\n    start('200 OK', [])\n    return [b'GUNICORN']\n" > app.py
      echo '{"dependencies": {"is-odd": "3.0.1"}, "scripts": {"build": "echo built > built", "start": "node index.js"}}' > package.json
      echo "require('http').createServer((q, r) => r.end('ODD ' + require('is-odd')(3) + require('fs').readFileSync('built'))).listen(process.env.PORT)" > index.js
      git add .; git commit -qm 1; git push -q origin main; chown -R git: /home/git; chmod 700 .""")
    sh(f"echo '{api('GET', 'apps/nodey')['deploy_key']}' > /home/git/.ssh/authorized_keys; chown -R git: /home/git; chmod 700 /home/git/.ssh; chmod 600 /home/git/.ssh/*")
    api("PATCH", "apps/nodey", {"repo": "ssh://git@localhost/home/git/p.git", "atomic": True})
    job_ok(api("POST", "apps/nodey/deploy", {}))
    assert site("nodey.localhost").startswith("ODD truebuilt")
    job(api("POST", "apps", {"type": "python", "name": "gun", "domains": "gun.localhost", "repo": "ssh://git@localhost/home/git/p.git", "command": "exec gunicorn app:app -b 127.0.0.1:$PORT"}))
    sh(f"echo '{api('GET', 'apps/gun')['deploy_key']}' >> /home/git/.ssh/authorized_keys")
    job_ok(api("POST", "apps/gun/deploy", {}))
    assert site("gun.localhost").startswith("GUNICORN")
    for name in ("nodey", "gun"):
        job_ok(api("DELETE", "apps/" + name, {"confirm": name, "backup": False}))


def t_laravel_private_repo():
    """Without access to the repository the app stays, with its key, and the installation can be repeated."""
    j = job(api("POST", "apps", {"type": "laravel", "name": "priv", "domains": "priv.localhost", "php": PHP, "repo": "git@127.0.0.1:nobody/none.git"}))
    assert j["status"] == "error" and "Set up Laravel" in j["log"], j["log"]
    a = api("GET", "apps/priv")
    assert a["deploy_key"].startswith("ssh-") and a["db_name"] == "" and a["crons"] == []
    assert "priv" not in str(api("GET", "databases"))
    api("PATCH", "apps/priv", {"repo": "https://github.com/laravel/laravel.git", "branch": "12.x"})
    job_ok(api("POST", "apps/priv/laravel", {}))
    assert "Laravel" in site("priv.localhost")
    rejected("POST", "apps/priv/laravel", {})


def t_php_versions():
    """From the panel: the oldest, the current and the newest one. Then switching an app and removing one."""
    find = lambda v: next(x for x in api("GET", "php") if x["version"] == v)
    middle = "8.4" if PHP != "8.4" else "8.2"
    for v in (middle, "7.4", "8.6"):
        log = job_ok(api("POST", "php", {"version": v}))["log"]
        assert f"PHP {v} is ready" in log and find(v)["installed"], log
    assert find(PHP)["default"], "installing another version must not change the server's version"
    api("POST", "apps", {"type": "php", "name": "versions", "domains": "v.localhost", "php": PHP})
    write("versions", "index.php", "<?php echo PHP_VERSION, function_exists('exec') ? ' exec ' : ' safe ', json_encode(array_map('extension_loaded', ['pdo_mysql', 'pdo_pgsql', 'pdo_sqlite', 'gd', 'intl', 'zip', 'soap', 'bcmath', 'gmp', 'bz2', 'mbstring', 'dom', 'curl']));")
    assert site("v.localhost").startswith(PHP)
    for v in ("7.4", "8.6", middle):
        api("PATCH", "apps/versions", {"php": v})
        shown = site("v.localhost")
        assert shown.startswith(v) and " safe " in shown and "false" not in shown, shown
    assert sh("ls /etc/php/*/fpm/pool.d/runlocal-versions.conf") == f"/etc/php/{middle}/fpm/pool.d/runlocal-versions.conf"
    assert "is used by versions" in rejected("DELETE", "php/" + middle)
    job_ok(api("DELETE", "php/7.4"))
    assert not find("7.4")["installed"] and sh("dpkg-query -W -f '${db:Status-Status} ${Package}\n' 'php7.4*' | grep -c ^installed", ok=False) == "0"
    api("POST", "php/cli", {"version": "8.6"})
    assert sh("php -r 'echo PHP_VERSION;'").startswith("8.6") and "server's version" in rejected("DELETE", "php/8.6")
    # A recreated container comes with the version of the system again.
    sh(f"update-alternatives --set php /usr/bin/php{PHP}; systemctl restart runlocal; sleep 3")
    assert sh("php -r 'echo PHP_VERSION;'").startswith("8.6")
    # The server's version is only the starting point of new apps: the others keep their own.
    assert api("GET", "me")["php_default"] == "8.6" and site("v.localhost").startswith(middle)
    api("POST", "apps", {"type": "php", "name": "newer", "domains": "newer.localhost"})
    assert api("GET", "apps/newer")["php"] == "8.6" and api("GET", "apps/versions")["php"] == middle
    job_ok(api("DELETE", "apps/newer", {"confirm": "newer", "backup": False}))
    if not find(PHP)["apps"]:
        job_ok(api("DELETE", "php/" + PHP))
        assert site("v.localhost").startswith(middle) and sh("composer --version")
        # Updating the panel leaves it out, and it can come back.
        sh("runlocal setup; sleep 3")
        job_ok(api("POST", "php", {"version": PHP}))
    api("POST", "php/cli", {"version": PHP})
    job_ok(api("DELETE", "apps/versions", {"confirm": "versions", "backup": False}))


exec(compile(runner, "runner", "exec"))
