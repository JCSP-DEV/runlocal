#!/usr/bin/env python3
"""End-to-end check against a real, disposable RunLocal server (it creates and deletes web apps).

Usage: tests/e2e.py <container> <panel-password>
Needs Docker: some checks look at the server from the inside.
"""
import gzip, json, shlex, ssl, subprocess, sys, time, urllib.error, urllib.request

BOX, PASSWORD = sys.argv[1:3]
ctx = ssl._create_unverified_context()
IP = subprocess.run(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{println .IPAddress}}{{end}}", BOX], capture_output=True, text=True).stdout.split()[0]
URL = f"https://{IP}:8443"
PHP = subprocess.run(["docker", "exec", BOX, "readlink", "-f", "/usr/bin/php"], capture_output=True, text=True).stdout.strip().removeprefix("/usr/bin/php")  # each system has its own
opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), urllib.request.HTTPSHandler(context=ctx))
token = ""


def raw(method, path, body=None, auth=True):
    r = urllib.request.Request(URL + path, method=method, data=body)
    if auth:
        r.add_header("Authorization", "Bearer " + token)
    try:
        with opener.open(r, timeout=100) as f:
            return f.status, f.read()
    except urllib.error.HTTPError as e:
        return e.code, e.read()


def api(method, path, body=None):
    code, data = raw(method, "/api/" + path, None if body is None else json.dumps(body).encode())
    data = json.loads(data)
    if "error" in data:
        raise RuntimeError(f"{method} {path}: {data['error']}")
    if method != "GET":
        time.sleep(0.4)  # nginx reloads in the background
    return data["ok"]


def api_now(method, path, body=None):
    code, data = raw(method, "/api/" + path, None if body is None else json.dumps(body).encode())
    assert code == 200, (method, path, data)
    return json.loads(data)["ok"]


def job(result):
    while True:
        j = api("GET", f"jobs/{result['job']}")
        if j["status"] in ("ok", "error"):
            return j
        time.sleep(0.5)


def job_ok(result):
    j = job(result)
    assert j["status"] == "ok", j["log"]
    return j


def rejected(method, path, body=None):
    try:
        api(method, path, body)
    except RuntimeError as e:
        return str(e)
    raise AssertionError(f"{method} {path} {body} should have been rejected")


def sh(cmd, ok=True):
    p = subprocess.run(["docker", "exec", BOX, "bash", "-c", cmd], capture_output=True, text=True)
    assert not ok or p.returncode == 0, cmd + "\n" + p.stdout + p.stderr
    return p.stdout.strip()


def site(host, path="/", extra="", scheme="http"):
    port = 443 if scheme == "https" else 80
    return sh(f"curl -sk {extra} --resolve {host}:{port}:127.0.0.1 -w '\\n%{{http_code}}' '{scheme}://{host}{path}'", ok=False)


def write(app, path, text):
    code, data = raw("PUT", f"/api/upload?app={app}&path={path}", text.encode())
    assert code == 200, data


def nginx(app, *configs):
    api("POST", f"apps/{app}/nginx", {"configs": [{"type": t, "name": n, "text": x} for t, n, x in configs]})


class Skip(Exception):
    """What does not apply to this server."""


def engine():
    return api("GET", "me")["database"]


def sql(db, statement, user=None, password="", ok=True):
    """As the administrator, or as a user of the database."""
    if engine() == "postgresql":
        who = f"PGPASSWORD={password} psql -h localhost -U {user}" if user else "cd /; runuser -u postgres -- psql"
        return sh(f"{who} -X -v ON_ERROR_STOP=1 -d {db} -Atqc {shlex.quote(statement)} 2>&1", ok)
    client = engine()
    return sh(f"{f'MYSQL_PWD={password} {client} -u{user}' if user else client} {db} --default-character-set=utf8mb4 -Ne {shlex.quote(statement)} 2>&1", ok)


def tables(db):
    return sql(db, "select tablename from pg_tables where schemaname='public' order by 1" if engine() == "postgresql" else "show tables").split()


def t_auth():
    assert raw("GET", "/api/status", auth=False)[0] == 401
    assert raw("GET", "/", auth=False)[0] == 200
    s = api("GET", "status")
    assert s["mem_total"] > 0 and s["disk_total"] > 0
    assert api("GET", "me")["ssh_port"] == "22"  # for the commands that the panel shows


def t_php_app():
    api("POST", "apps", {"type": "php", "name": "one", "domains": "one.localhost www.one.localhost", "php": PHP})
    assert "runlocal-placeholder" in site("one.localhost") and not api("GET", "apps/one")["has_code"]
    write("one", "index.php", "<?php echo get_current_user(), posix_getuid(), ' ', $_SERVER['REQUEST_URI'];")
    assert api("GET", "apps/one")["has_code"]
    assert "runlocal20" in site("one.localhost", "/pretty/url") and "/pretty/url" in site("one.localhost", "/pretty/url")
    write("one", ".env", "SECRET=1")
    assert site("one.localhost", "/.env").endswith("403")
    assert site("unknown.localhost").endswith("404")
    write("one", "x.php", "<?php echo function_exists('exec') ? 'yes' : 'no';")
    assert site("one.localhost", "/x.php").startswith("no")
    rejected("POST", "apps", {"type": "php", "name": "dup", "domains": "one.localhost", "php": PHP})
    rejected("POST", "apps", {"type": "php", "name": "r", "domains": "r.localhost", "php": PHP, "owner": "root"})
    err = rejected("POST", "apps/one/nginx", {"configs": [{"name": "x", "type": "location.main", "text": "nonsense on;"}]})
    assert "nonsense" in err and "runlocal20" in site("one.localhost")
    assert "not allowed: open_basedir" in rejected("PATCH", "apps/one", {"php_ini": "open_basedir = /"})
    api("PATCH", "apps/one", {"php_pm": "dynamic", "max_children": 8, "max_requests": 50, "php_ini": "date.timezone = Europe/Madrid\nmax_input_vars = 4321\ndisplay_errors = on"})
    write("one", "ini.php", "<?php echo ini_get('date.timezone'), ini_get('max_input_vars'), ini_get('display_errors'), basename(ini_get('open_basedir'));")
    assert site("one.localhost", "/ini.php").startswith("Europe/Madrid43211php"), site("one.localhost", "/ini.php")
    shown = api("GET", "apps/one/config")
    assert "pm.start_servers = 2" in shown["php"] and "server_name one.localhost" in shown["nginx"]
    api("PATCH", "apps/one", {"php_pm": "static", "max_children": 2, "php_ini": ""})
    api("PATCH", "apps/one", {"php_pm": "ondemand", "max_children": 10})
    api("PATCH", "apps/one", {"memory_mb": 300})
    nginx("one", ("location.main", "hi", "location = /hi { return 200 hello; }"))
    assert site("one.localhost", "/hi").startswith("hello")


def t_isolation():
    api("POST", "system-users", {"name": "duo"})
    for bad in ("root", "sudo", "docker", "runlocal", "runlocal-web", "Duo", "duo"):
        rejected("POST", "system-users", {"name": bad})
    rejected("POST", "apps", {"type": "static", "name": "two", "domains": "two.localhost", "owner": "git"})
    api("POST", "apps", {"type": "static", "name": "two", "domains": "two.localhost", "owner": "duo"})
    write("two", "index.html", "TWO")
    assert site("two.localhost").startswith("TWO")
    sh("! runuser -u duo -- cat /home/runlocal/webapps/one/.env 2>/dev/null")
    sh("! runuser -u duo -- ls /var/log/runlocal/one /var/lib/runlocal /etc/runlocal/scripts/x 2>/dev/null")
    sh("runuser -u duo -- ln -s /home/runlocal/webapps/one/x.php /home/duo/webapps/two/steal.txt; runuser -u duo -- ln -s /etc/shadow /home/duo/webapps/two/shadow")
    assert site("two.localhost", "/steal.txt").endswith("404") and site("two.localhost", "/shadow").endswith("404")
    rejected("POST", "apps/two/files/read", {"path": "shadow"})
    rejected("POST", "apps/two/files/read", {"path": "../../../runlocal/webapps/one/.env"})
    rejected("POST", "apps/two/files/delete", {"path": "."})


def t_files():
    api("POST", "apps/two/files/mkdir", {"path": "sub"})
    write("two", "sub/a%20%C3%B1.txt", "hola")
    assert [f["name"] for f in api("POST", "apps/two/files/list", {"path": "sub"})] == ["a ñ.txt"]
    api("POST", "apps/two/files/rename", {"path": "sub/a ñ.txt", "to": "b.txt"})
    ticket = api("POST", "ticket", {"app": "two", "path": "b.txt"})["ticket"]
    assert raw("GET", f"/api/download?ticket={ticket}", auth=False) == (200, b"hola")
    assert raw("GET", f"/api/download?ticket={ticket}", auth=False)[0] == 404
    api("POST", "apps/two/files/chmod", {"path": "b.txt", "mode": "640"})
    assert next(f["mode"] for f in api("POST", "apps/two/files/list", {"path": "."}) if f["name"] == "b.txt") == "640"
    for path, mode in [("b.txt", "4755"), ("b.txt", "9"), (".", "777"), ("../../etc/passwd", "777")]:
        rejected("POST", "apps/two/files/chmod", {"path": path, "mode": mode})
    write("two", "sub/in/deep.txt", "deep") if sh("mkdir -p /home/duo/webapps/two/sub/in && chown duo:duo /home/duo/webapps/two/sub/in") == "" else None
    sh("ln -s /etc/passwd /home/duo/webapps/two/sub/link")
    job_ok(api("POST", "apps/two/files/zip", {"path": ".", "name": "-x [1]", "items": ["sub", "b.txt"]}))
    assert job(api("POST", "apps/two/files/zip", {"path": ".", "name": "-x [1].zip", "items": ["sub"]}))["status"] == "error"  # it exists
    rejected("POST", "apps/two/files/zip", {"path": ".", "name": "y", "items": ["../../one"]})
    rejected("POST", "apps/two/files/unzip", {"path": ".", "name": "b.txt"})
    api("POST", "apps/two/files/delete", {"path": "sub"})
    write("two", "b.txt", "changed")
    job_ok(api("POST", "apps/two/files/unzip", {"path": ".", "name": "-x [1].zip"}))
    assert sh("cd /home/duo/webapps/two; cat sub/in/deep.txt b.txt; stat -c %U:%a b.txt; ls sub") == "deepchangedduo:640\nin"
    job_ok(api("POST", "apps/two/files/unzip", {"path": ".", "name": "-x [1].zip", "replace": True}))
    assert sh("cat /home/duo/webapps/two/b.txt") == "hola"
    sh("cd /home/duo/webapps/two; tar czf t.tar.gz b.txt; rm b.txt; chown duo:duo t.tar.gz")
    job_ok(api("POST", "apps/two/files/unzip", {"path": ".", "name": "t.tar.gz"}))
    assert sh("cat /home/duo/webapps/two/b.txt; rm /home/duo/webapps/two/*.zip /home/duo/webapps/two/t.tar.gz") == "hola"
    api("POST", "apps/two/files/delete", {"path": "sub"})


def t_https():
    api("POST", "apps/one/ssl", {"mode": "selfsigned", "force": True})
    assert site("one.localhost").endswith("301")
    assert "runlocal20" in site("one.localhost", scheme="https")
    j = job(api("POST", "apps/two/ssl", {"mode": "letsencrypt"}))  # .localhost can't get a certificate
    assert j["status"] == "error" and site("two.localhost").startswith("TWO")
    api("POST", "apps/one/ssl", {"mode": "none"})


def eventually(check):
    """nginx takes a moment to load the rules of the web firewall."""
    for _ in range(30):
        if check():
            return True
        time.sleep(0.2)
    return False


def t_options():
    write("one", "t.php", "<?php echo hrtime(true);")
    api("PATCH", "apps/one", {"cache_minutes": 5})
    assert site("one.localhost", "/t.php") == site("one.localhost", "/t.php")
    a = site("one.localhost", "/t.php")
    assert site("one.localhost", "/t.php", "-H 'Cookie: PHPSESSID=1'") != a
    api("POST", "apps/one/purge", {})
    assert site("one.localhost", "/t.php") != a
    api("PATCH", "apps/one", {"cache_minutes": 0, "auth_user": "ana", "auth_password": "s3cret"})
    assert site("one.localhost").endswith("401") and site("one.localhost", "/", "-u ana:s3cret").endswith("200")
    api("PATCH", "apps/one", {"auth_user": ""})
    assert site("one.localhost").endswith("200")


def t_waf():
    if not api("GET", "me")["waf"]:
        assert "does not have the web firewall" in rejected("PATCH", "apps/one", {"waf": "block"})
        return
    write("one", "t.php", "<?php echo hrtime(true);")
    api("PATCH", "apps/one", {"waf": "block"})
    attack = "/t.php?id=1%27%20UNION%20SELECT%20password%20FROM%20users--%20"
    assert eventually(lambda: site("one.localhost", attack).endswith("403")) and site("one.localhost", "/t.php").endswith("200")
    # What it caught, ignoring a rule, strictness, and long texts and uploads that are not attacks
    union = "/t.php?q=1%20union%20select%20a%20from%20b"
    for _ in range(20):  # the log is written after the answer
        caught = {r["rule"]: r for r in api("GET", "apps/one/waf")}
        if caught:
            break
        time.sleep(0.2)
    assert caught["942100"]["attack"] and "UNION" in caught["942100"]["request"] and "949110" not in caught, caught
    assert api("GET", "apps/two/waf") == []
    assert site("one.localhost", union).endswith("403")
    rules = [r for r in caught]
    for _ in range(4):
        site("one.localhost", union)
        time.sleep(0.3)
        rules = sorted({r["rule"] for r in api("GET", "apps/one/waf")})
        api("PATCH", "apps/one", {"waf_exclude": " ".join(rules)})
        time.sleep(0.7)
    assert eventually(lambda: site("one.localhost", union).endswith("200")) and site("one.localhost", "/t.php?f=/etc/passwd").endswith("403")
    api("PATCH", "apps/one", {"waf_exclude": "", "waf_level": 4})
    assert eventually(lambda: site("one.localhost", "/t.php?q=it%27s%20%28a%29%20%22test%22%3B%20ok").endswith("403"))
    api("PATCH", "apps/one", {"waf_level": 1, "waf_app": "wordpress"})
    assert eventually(lambda: site("one.localhost", "/t.php?q=it%27s%20ok").endswith("200")) and site("one.localhost", union).endswith("403")
    for bad in ({"waf_exclude": "1' x"}, {"waf_exclude": "949110"}, {"waf_level": 5}, {"waf_app": "x=1"}):
        rejected("PATCH", "apps/one", bad)
    write("one", "up.php", "<?php echo strlen($_POST['c'] ?? ''), ' ', $_FILES['f']['size'] ?? '';")
    sh("head -c 20000000 /dev/urandom | base64 > /tmp/big; head -c 400000 /dev/zero | tr '\\0' 'a ' > /tmp/long")
    assert "400000" in site("one.localhost", "/up.php", "--data-urlencode c@/tmp/long")
    assert "270" in site("one.localhost", "/up.php", "-F f=@/tmp/big")
    sh("rm /tmp/big /tmp/long")
    api("PATCH", "apps/one", {"waf": "off"})


def t_databases():
    pg = engine() == "postgresql"
    assert any(x["name"].startswith(engine()) and x["active"] == "active" for x in api("GET", "services"))
    d = api("GET", "databases")
    assert d["engine"] == engine() and d["version"][0].isdigit() and (len(d["collations"]) > 20 or d["version"].startswith("14."))
    other = "utf8mb4_spanish_ci" if not pg else "icu:es" if len(d["collations"]) > 1 else d["collations"][0]
    password = api("POST", "databases", {"name": "my_db", "user": True})["password"]
    api("POST", "databases", {"name": "myxdb", "collation": other})
    rejected("POST", "databases", {"name": "bad", "collation": "x' y"})
    assert sorted([(x["name"], x["collation"]) for x in api("GET", "databases")["databases"]]) == [("my_db", d["collations"][0]), ("myxdb", other)]
    # one user cannot get into the database of another one, or into those of the system
    sql("my_db", "create table mine(id int primary key, v text)", "my_db", password)
    for db in ["myxdb"] + (["postgres", "template1"] if pg else ["mysql"]):
        out = sql(db, "select 1", "my_db", password, ok=False)
        assert "denied" in out, out
    assert {"name": "my_db", "databases": ["my_db"]} in api("GET", "databases")["users"]
    # with access, a second user can do everything with what the first one created, and the other way round
    second = api("POST", "dbusers", {"name": "second", "database": "my_db"})["password"]
    sql("my_db", "insert into mine values (1, 'a'); alter table mine add extra int; create table hers(id int)", "second", second)
    sql("my_db", "drop table hers; update mine set extra=2", "my_db", password)
    if not pg:  # with the binary log on, MySQL only lets administrators
        sql("my_db", "create trigger tr before insert on mine for each row set new.extra=7", "my_db", password)
    api("POST", "dbusers/second/grant", {"database": "my_db", "revoke": True})
    assert "denied" in sql("my_db", "select 1", "second", second, ok=False)
    api("DELETE", "dbusers/second")
    api("POST", "dbusers/my_db/grant", {"database": "my_db", "revoke": True})
    assert "denied" in sql("my_db", "select 1", "my_db", password, ok=False)
    api("POST", "dbusers/my_db/grant", {"database": "my_db"})
    assert sql("my_db", "select extra from mine", "my_db", password) == "2"
    password = api("POST", "dbusers/my_db/password", {})["password"]
    assert sql("my_db", "select 1", "my_db", password) == "1"
    rejected("POST", "databases", {"name": "a`; DROP DATABASE my_db; --"})
    rejected("POST", "databases", {"name": 'a"; DROP DATABASE my_db; --'})
    system = "postgres" if pg else "mysql"
    rejected("DELETE", "databases/" + system, {"confirm": system})
    api("PATCH", "apps/one", {"db_name": "my_db"})
    assert [d["apps"] for d in api("GET", "databases")["databases"] if d["name"] == "my_db"] == [["one"]]
    api("PATCH", "apps/one", {"db_name": ""})
    if pg:
        error = rejected("POST", "apps", {"type": "wordpress", "name": "wp", "domains": "wp.localhost", "php": PHP})
        assert "MySQL or MariaDB" in error, error


def imported(db, content, empty=False):
    code, data = raw("PUT", f"/api/upload?database={db}&empty={int(empty)}", content if isinstance(content, bytes) else content.encode())
    data = json.loads(data)
    return job(data["ok"]) if code == 200 else {"status": "rejected", "log": data["error"]}


def t_import_export():
    pg, state = engine() == "postgresql", lambda: sql("myxdb", "select v from n order by v").split()
    assert imported("myxdb", "create table n(v varchar(20) primary key);\ninsert into n values ('b');\ninsert into n values ('a');\n")["status"] == "ok"
    ticket = api("POST", "ticket", {"database": "myxdb"})["ticket"]
    code, dump = raw("GET", f"/api/download?ticket={ticket}", auth=False)
    assert code == 200 and b"Dump completed" in gzip.decompress(dump) or b"dump complete" in gzip.decompress(dump)
    assert raw("GET", "/api/download?ticket=" + api("POST", "ticket", {"database": "none"})["ticket"], auth=False)[0] == 400
    sql("myxdb", "delete from n; create table more(id int)")
    j = imported("myxdb", dump, empty=True)
    assert j["status"] == "ok" and state() == ["a", "b"] and tables("myxdb") == ["n"], j["log"]
    d = api("GET", "databases")
    assert next(x["collation"] for x in d["databases"] if x["name"] == "myxdb") in ("icu:es", "C.UTF-8", "utf8mb4_spanish_ci") and ":o" not in str(d["users"])
    foreign = "-- MySQL dump 10.13\nselect 1;" if pg else "--\n-- PostgreSQL database dump\n--\nselect 1;"
    assert "cannot be loaded" in imported("myxdb", foreign)["log"]
    assert "does not exist" in imported("nope", "select 1;")["log"]
    # whatever a dump tries outside of its database fails, and the database goes back to how it was
    evil = [r"\! touch /tmp/pwned", "create database evil;"] + ([r"\connect my_db" + "\ndrop table mine;", "create role evil superuser;", "copy n to program 'touch /tmp/pwned';", "copy n from '/etc/passwd';",
        "reset role; alter role \"myxdb:o\" superuser;", "set session authorization postgres; create role evil;", 'grant "my_db:o" to "myxdb:o";', "create extension file_fdw;"] if pg else
        ["system touch /tmp/pwned", "drop table my_db.mine;", "create user evil;", "grant all on *.* to 'myxdb:o'@'localhost';", "select * from mysql.user;", "select 1 into outfile '/tmp/pwned';",
         "load data infile '/etc/passwd' into table n;", "set global max_connections=1;", "create definer=root@localhost procedure p() drop table my_db.mine;\ncall p();"])
    for line in evil:
        j = imported("myxdb", "delete from n;\n" + line + "\n")
        if pg and line.startswith(r"\!"):
            sql("myxdb", "insert into n values ('a'), ('b')")  # it ran, but in the sandbox
        elif line.startswith(r"\!") or line.startswith("system"):
            assert j["status"] == "error", (line, j["log"])
        assert (j["status"] == "error" or line.startswith(r"\!")) and state() == ["a", "b"], (line, j["log"])
    assert sh("ls /tmp/pwned 2>/dev/null; true") == "" and tables("my_db") == ["mine"]
    assert "evil" not in sql(*(("postgres", "select rolname from pg_roles union select datname from pg_database") if pg else ("mysql", "select user from user; show databases")))
    # nobody can sign in as the owner afterwards
    out = sql(*(("postgres", "select rolcanlogin from pg_roles where rolname='myxdb:o'") if pg else ("mysql", "show create user 'myxdb:o'@localhost")))
    assert out == "f" if pg else "ACCOUNT LOCK" in out, out
    if pg:  # what other programs write: owners that do not exist here, and data that looks like it
        j = imported("myxdb", "SET transaction_timeout = 0;\nCREATE TABLE public.o (v text);\nALTER TABLE public.o OWNER TO somebody;\nCOPY public.o (v) FROM stdin;\nGRANT x;\nALTER TABLE public.o OWNER TO somebody;\n\\.\nGRANT ALL ON TABLE public.o TO somebody;\n")
        assert j["status"] == "ok" and sql("myxdb", "select count(*) from o") == "2", j["log"]
    else:  # the other one of the family, and data that looks like what is changed
        j = imported("myxdb", """/*M!999999\\- enable the sandbox mode */
SET @@SESSION.SQL_LOG_BIN= 0;
SET @@GLOBAL.GTID_PURGED=/*!80000 '+'*/ 'a:1-2,
b:1-3';
CREATE TABLE `o` (`id` int, `v` varchar(90) COLLATE utf8mb4_0900_ai_ci) COLLATE=utf8mb4_0900_ai_ci;
INSERT INTO `o` VALUES (1,'CREATE DEFINER=`x`@`y` utf8mb4_0900_ai_ci NO_AUTO_CREATE_USER,');
CREATE TABLE `p` (`v` varchar(90) COLLATE utf8mb4_unicode_ci) COLLATE=utf8mb4_general_ci;
/*!50003 SET @saved_sql_mode       = @@sql_mode */ ;
/*!50003 SET sql_mode              = 'STRICT_TRANS_TABLES,NO_AUTO_CREATE_USER,NO_ENGINE_SUBSTITUTION' */ ;
DELIMITER ;;
/*!50003 CREATE*/ /*!50017 DEFINER=`root`@`localhost`*/ /*!50003 TRIGGER `t` BEFORE INSERT ON `o` FOR EACH ROW set new.id=9 */;;
DELIMITER ;
""")
        assert j["status"] == "ok", j["log"]
        sql("myxdb", "insert into o values (1, 'x')")
        assert sql("myxdb", "select v from o where id=1") == "CREATE DEFINER=`x`@`y` utf8mb4_0900_ai_ci NO_AUTO_CREATE_USER," and sql("myxdb", "select v from o where id=9") == "x"
        assert sql("mysql", "select distinct definer from information_schema.triggers where trigger_schema='myxdb'") == "myxdb:o@localhost"
    api("DELETE", "databases/myxdb", {"confirm": "myxdb"})
    assert "myxdb" not in sql(*(("postgres", "select rolname from pg_roles") if pg else ("mysql", "select user from user")))
    assert sh("ls /var/lib/runlocal | grep -c ^secret- || true") == "0"


def t_templates():
    for text in ("deny all;", "location = /gone { return 410; }"):  # the second replaces the first
        api("POST", "nginx-templates", {"name": "Gone", "text": text})
    saved = api("GET", "nginx-templates")
    assert [(t["name"], t["text"]) for t in saved] == [("Gone", "location = /gone { return 410; }")]
    rejected("POST", "nginx-templates", {"name": "Empty", "text": " "})
    api("DELETE", f"nginx-templates/{saved[0]['id']}")
    assert api("GET", "nginx-templates") == []


def t_leftovers():
    api("POST", "apps", {"type": "static", "name": "brief", "domains": "brief.localhost"})
    assert "brief" not in [x["name"] for x in api("GET", "leftovers")]
    sh("mkdir -p /var/lib/runlocal/backups/brief")
    rejected("DELETE", "leftovers/brief", {"confirm": "brief"})  # it exists
    assert job(api("DELETE", "apps/brief", {"confirm": "brief"}))["status"] == "ok"
    left = [x for x in api("GET", "leftovers") if x["name"] == "brief"][0]
    assert left["backups"] == 1 and left["size"] > 0 and "final" in left["last"]
    for name, confirm in (("brief", "brie"), ("..", ".."), ("one", "one")):
        rejected("DELETE", f"leftovers/{name}", {"confirm": confirm})
    api("DELETE", "leftovers/brief", {"confirm": "brief"})
    assert "brief" not in [x["name"] for x in api("GET", "leftovers")] and sh("ls /var/lib/runlocal/backups | grep -c '^brief$' || true") == "0"


def t_tasks():
    api("POST", "apps/one/crons", {"schedule": "* * * * *", "command": "echo \"100% $(id -un)\" >> ~/cron-ran"})
    rejected("POST", "apps/one/crons", {"schedule": "61 * * * *", "command": "id"})
    api("POST", "apps/one/workers", {"command": "while true; do id -un; sleep 1; done", "procs": 2})
    time.sleep(1.5)
    one = lambda: api("GET", "apps/one")["workers"][0]
    w = one()
    assert w["running"] == 2 and w["auto_start"] == w["auto_restart"] == 1 and w["stop_signal"] == "TERM"
    assert next(a for a in api("GET", "processes")["apps"] if a["app"] == "one")["count"] >= 2   # not mixed with others of the user
    assert "runlocal" in api("GET", f"apps/one/logs/worker-{w['id']}")
    # a stopped one stays that way when the app is changed, and starts with the next deployment or by hand
    act = lambda action: api("POST", f"apps/one/workers/{w['id']}", {"action": action})
    act("stop")
    api("PATCH", "apps/one", {"max_seconds": 61})
    assert one()["running"] == 0
    act("start")
    assert one()["running"] == 2
    # editing it: fewer copies, in a folder, with its own way to stop
    api("POST", "apps/one/files/mkdir", {"path": "jobs"}), write("one", "jobs/here", "")
    edit = lambda **more: api("PATCH", f"apps/one/workers/{w['id']}", more)
    edit(command="trap 'echo bye >> stopped; exit' INT; ls; while true; do sleep 0.2; done", procs=1, directory="/jobs/", stop_signal="INT", stop_seconds=20)
    assert eventually(lambda: "here" in api("GET", f"apps/one/logs/worker-{w['id']}")) and one()["running"] == 1 and one()["directory"] == "jobs"
    assert sh("systemctl list-units --no-legend --state=active 'runlocal-w[0-9]*' | wc -l") == "1"
    act("restart")
    assert sh("cat /home/runlocal/webapps/one/jobs/stopped") == "bye"
    # one that is not to start by itself, nor again
    edit(command="echo once", auto_start=False, auto_restart=False)
    time.sleep(4)
    assert one()["running"] == 0 and sh(f"ls /etc/systemd/system/multi-user.target.wants | grep -c 'runlocal-w{w['id']}@' || true") == "0"
    for bad in ({"directory": "../two"}, {"directory": "a'b"}, {"stop_signal": "KILL\nUser=root"}, {"stop_seconds": 0}, {"procs": 21}, {"procs": "1"}, {"command": "a\nb"}, {"auto_start": 7}):
        rejected("PATCH", f"apps/one/workers/{w['id']}", bad)
    rejected("PATCH", f"apps/two/workers/{w['id']}", {"procs": 1})
    act("delete")
    assert sh("ls /etc/systemd/system | grep -c 'runlocal-w[0-9]' || true") == "0"
    # the log of a deleted worker does not show up in the next one
    api("POST", "apps/two/workers", {"command": "sleep 1000"})
    new = api("GET", "apps/two")["workers"][0]["id"]
    assert new > w["id"] and "once" not in api("GET", f"apps/two/logs/worker-{new}")
    api("POST", f"apps/two/workers/{new}", {"action": "delete"})
    # cron jobs: edit, run now and how the last run went
    crons = lambda: {c["command"]: c for c in api("GET", "apps/one")["crons"]}
    api("POST", "apps/one/crons", {"schedule": "0 1 * * *", "command": "false"})
    c = crons()["false"]
    assert "last" not in c
    url = f"apps/one/crons/{c['id']}"
    api("PATCH", url, {"schedule": "0  2 * * *", "command": "echo out; pwd; exit 3"})
    assert "0 2 * * * runlocal" in sh("cat /etc/cron.d/runlocal-one")
    j = job(api("POST", url, {}))
    assert j["status"] == "error" and "out\n/home/runlocal/webapps/one" in j["log"], j["log"]
    last = crons()["echo out; pwd; exit 3"]["last"]
    assert last["code"] == 3 and abs(last["at"] - time.time()) < 120, last
    rejected("PATCH", url, {"schedule": "x", "command": "id"}), rejected("PATCH", url, {"schedule": "@daily", "command": "echo 'x"})
    rejected("POST", url.replace("one", "two"), {}), rejected("PATCH", url.replace("one", "two"), {"schedule": "@daily", "command": "id"})
    api("DELETE", url)
    assert "false" not in crons() and sh(f"ls /var/log/runlocal/one/cron-{c['id']}.last 2>/dev/null; true") == ""


def t_git():
    sh("""id git >/dev/null 2>&1 || useradd -m -s /bin/bash git; cd /home/git; rm -rf site.git w; mkdir -p .ssh
      git init -q --bare -b main site.git; git clone -q site.git w 2>/dev/null; cd w; git config user.email a@b.c; git config user.name T; git checkout -q -b main
      echo '<?php echo "v1";' > index.php; echo '# read-only' > README; git add .; git commit -qm v1; git push -q origin main; chown -R git: /home/git""")
    api("POST", "apps", {"type": "php", "name": "gitty", "domains": "gitty.localhost", "php": PHP})
    a = api("GET", "apps/gitty")
    sh(f"echo '{a['deploy_key']}' > /home/git/.ssh/authorized_keys; chown -R git: /home/git; chmod 700 /home/git/.ssh; chmod 600 /home/git/.ssh/*")
    api("PATCH", "apps/gitty", {"repo": "ssh://git@localhost/home/git/site.git", "deploy_script": "php -r 'echo PHP_VERSION;'\nid -un > built\necho $RUNLOCAL_APP $RUNLOCAL_BRANCH $RUNLOCAL_COMMIT > vars"})
    rejected("PATCH", "apps/gitty", {"deploy_script": "if true; then echo"})  # does not even parse
    job_ok(api("POST", "apps/gitty/deploy", {}))
    assert site("gitty.localhost").startswith("v1") and sh("cat /home/runlocal/webapps/gitty/built") == "runlocal"
    assert sh("cat /home/runlocal/webapps/gitty/vars") == "gitty main " + sh("git -c safe.directory='*' -C /home/git/site.git rev-parse main")
    push = "cd /home/git/w; echo '<?php echo \"%s\";' > index.php; git commit -qam x; git push -q origin main; chown -R git: /home/git"
    pre = "git config --global --add safe.directory '*';"
    sh(pre + push % "v2")
    assert site("gitty.localhost", f"/.runlocal/hook/{a['hook_token']}", "-X POST").endswith("200")
    assert site("gitty.localhost", "/.runlocal/hook/wrong", "-X POST").endswith("404")
    while any(j["status"] in ("queued", "running") for j in api("GET", "jobs?app=gitty")):
        time.sleep(0.3)
    assert site("gitty.localhost").startswith("v2")
    # local changes are not overwritten unless asked to
    write("gitty", "index.php", "local")
    sh(push % "v3")
    assert job(api("POST", "apps/gitty/deploy", {}))["status"] == "error" and site("gitty.localhost").startswith("local")
    job_ok(api("POST", "apps/gitty/deploy", {"force": True}))
    time.sleep(2)  # PHP looks for changes in a file every 2 seconds
    assert site("gitty.localhost").startswith("v3")
    # zero-downtime releases
    write("gitty", "data.txt", "keep me")
    api("PATCH", "apps/gitty", {"atomic": True, "shared": "data.txt"})
    sh(push % "v4")
    job_ok(api("POST", "apps/gitty/deploy", {}))
    first = api("GET", "apps/gitty/releases")["current"]
    assert site("gitty.localhost").startswith("v4") and site("gitty.localhost", "/data.txt").startswith("keep me")
    api("PATCH", "apps/gitty", {"deploy_script": "false"})
    sh(push % "v5")
    assert job(api("POST", "apps/gitty/deploy", {}))["status"] == "error" and site("gitty.localhost").startswith("v4")
    api("PATCH", "apps/gitty", {"deploy_script": ""})
    job_ok(api("POST", "apps/gitty/deploy", {}))
    assert site("gitty.localhost").startswith("v5")
    # Two in the same second do not share a folder.
    for j in [api("POST", "apps/gitty/deploy", {}) for _ in range(2)]:
        job_ok(j)
    # a release that breaks a site that worked is taken back, whatever its script said
    sh("cd /home/git/w; echo '<?php nope();' > index.php; git commit -qam x; git push -q origin main; chown -R git: /home/git")
    before = api("GET", "apps/gitty/releases")
    j = job(api("POST", "apps/gitty/deploy", {}))
    assert j["status"] == "error" and "previous one is live again" in j["log"], j["log"]
    assert site("gitty.localhost").startswith("v5") and api("GET", "apps/gitty/releases") == before
    sh("cd /home/git/w; git revert --no-edit HEAD; git push -q origin main; chown -R git: /home/git")
    api("POST", "apps/gitty/rollback", {"release": first})
    assert site("gitty.localhost").startswith("v4")
    job_ok(api("POST", "apps/gitty/backups", {}))
    write("gitty", "data.txt", "changed")
    job_ok(api("POST", "apps/gitty/backups/" + api("GET", "apps/gitty/backups")[0]["name"], {}))
    assert site("gitty.localhost", "/data.txt").startswith("keep me") and site("gitty.localhost").startswith("v4")
    # a copy in the same user has its own shared files: Linux would let it write to the original's
    job_ok(api("POST", "apps/gitty/clone", {"name": "gitty-b", "domains": "gitty-b.localhost"}))
    assert sh("readlink -f /home/runlocal/webapps/gitty-b/data.txt") == "/home/runlocal/.runlocal/gitty-b/shared/data.txt"
    write("gitty-b", "data.txt", "only the copy")
    assert site("gitty-b.localhost", "/data.txt").startswith("only") and site("gitty.localhost", "/data.txt").startswith("keep me")
    assert sh("find /home/runlocal/webapps/gitty-b /home/runlocal/.runlocal/gitty-b -lname '*/gitty/*'") == ""
    job_ok(api("DELETE", "apps/gitty-b", {"confirm": "gitty-b", "backup": False}))
    assert site("gitty.localhost", "/data.txt").startswith("keep me")


GITHUB = r"""
import http.server, json, ssl
keys, hooks, n = [], [], [0]
class H(http.server.BaseHTTPRequestHandler):
    def do(self):
        size = int(self.headers.get("Content-Length") or 0); body = json.loads(self.rfile.read(size)) if size else None
        path = self.path.split("?")[0].removeprefix("/api/v3"); code = 200; out = None
        store = keys if "/keys" in path else hooks
        if self.headers["Authorization"] != "Bearer good": code = 401
        elif path == "/user": out = {"login": "me"}
        elif path == "/user/repos": out = [{"full_name": "me/site", "default_branch": "main", "permissions": {"admin": True}}, {"full_name": "me/no", "permissions": {"admin": False}}]
        elif path in ("/repos/me/site", "/repos/me/other"): out = {"ssh_url": "ssh://git@localhost/home/git/site.git", "default_branch": "main"}
        elif not path.startswith("/repos/me/site/"): code = 404
        elif self.command == "GET": out = store
        elif self.command == "POST": n[0] += 1; store.append({"id": n[0], **body}); code = 201
        elif self.command == "DELETE": store[:] = [x for x in store if str(x["id"]) != path.split("/")[-1]]; code = 204
        out = json.dumps(out).encode() if out is not None else b""
        self.send_response(code); self.send_header("Content-Length", str(len(out))); self.end_headers(); self.wfile.write(out)
        json.dump({"keys": keys, "hooks": hooks}, open("/tmp/github", "w"))
    do_GET = do_POST = do_DELETE = do
s = http.server.HTTPServer(("127.0.0.1", 9443), H)
c = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER); c.load_cert_chain("/tmp/gh.crt", "/tmp/gh.key"); s.socket = c.wrap_socket(s.socket, server_side=True); s.serve_forever()
"""


def t_programs():
    """A Python app from nothing, and then from Git. Node.js is in e2e_network.py, because it has to be installed."""
    assert "not installed" in rejected("POST", "apps", {"type": "node", "name": "nodeless", "domains": "nodeless.localhost"})
    sh("ss -ltn | grep -q ':3000 ' || systemd-run -q --unit=busy python3 -m http.server 3000 --bind 127.0.0.1; sleep 1")
    assert not api("POST", "apps", {"type": "python", "name": "snake", "domains": "snake.localhost"}).get("warning")
    a = api("GET", "apps/snake")
    assert a["type"] == "proxy" and a["port"] > 3000 and a["workers"][0]["running"] == 1, a
    assert "up and running" in site("snake.localhost") and sh("ps -o user= -C python3 | sort -u | grep -c runlocal") == "1"
    api("PATCH", "apps/snake", {"port": a["port"] + 1})  # the program follows it
    assert eventually(lambda: "up and running" in site("snake.localhost"))
    sh("systemctl stop busy", ok=False)
    # its code, in a folder of a repository that also has an app.py where the example is
    sh("""cd /home/git; rm -rf snake.git s; git init -q --bare -b main snake.git; git clone -q snake.git s 2>/dev/null; cd s; git config user.email a@b.c; git config user.name T; git checkout -q -b main
      cat > app.py <<'P'
import http.server, os, pathlib
class App(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200); self.end_headers(); self.wfile.write(pathlib.Path('text').read_bytes())
http.server.HTTPServer((os.environ['HOST'], int(os.environ['PORT'])), App).serve_forever()
P
      echo ONE > text; git add .; git commit -qm 1; git push -q origin main; chown -R git: /home/git""")
    push = "cd /home/git/s; %s; git add -A; git commit -qm x; git push -q origin main; chown -R git: /home/git"
    api("PATCH", "apps/snake", {"repo": "ssh://git@localhost/home/git/snake.git"})
    j = job(api("POST", "apps/snake/deploy", {}))
    assert j["status"] == "error" and "deploy key" in j["log"], j["log"]
    sh(f"echo '{a['deploy_key']}' >> /home/git/.ssh/authorized_keys")
    job_ok(api("POST", "apps/snake/deploy", {}))
    assert site("snake.localhost").startswith("ONE")
    # releases: one whose program does not start gives way to the previous one
    api("PATCH", "apps/snake", {"atomic": True})
    sh(push % "echo TWO > text")
    job_ok(api("POST", "apps/snake/deploy", {}))
    assert site("snake.localhost").startswith("TWO")
    sh(push % "echo 'import nothing_like_this' > app.py")
    j = job(api("POST", "apps/snake/deploy", {}))
    assert j["status"] == "error" and "nothing_like_this" in j["log"] and "live again" in j["log"], j["log"]
    assert site("snake.localhost").startswith("TWO")
    # straight from Git when creating it, in a folder and with its own command
    sh(push % "git revert --no-edit HEAD >/dev/null; mkdir api; git mv app.py text api/")
    j = job(api("POST", "apps", {"type": "python", "name": "viper", "domains": "viper.localhost", "repo": "ssh://git@localhost/home/git/snake.git", "command": "python3 -u app.py", "directory": "api"}))
    v = api("GET", "apps/viper")
    assert j["status"] == "error" and v["workers"][0]["running"] == 0 and v["port"] != api("GET", "apps/snake")["port"], j["log"]
    sh(f"echo '{v['deploy_key']}' >> /home/git/.ssh/authorized_keys")
    job_ok(api("POST", "apps/viper/deploy", {}))
    assert site("viper.localhost").startswith("TWO")
    assert "Laravel" in rejected("GET", "apps/viper/laravel")
    assert "Invalid" in rejected("POST", "apps", {"type": "python", "name": "bad", "domains": "bad.localhost", "command": "echo 'x"})
    assert all(x["name"] != "bad" for x in api("GET", "apps")) and sh("ls -d /home/runlocal/webapps/bad 2>/dev/null; true") == ""
    for name in ("snake", "viper"):
        job_ok(api("DELETE", "apps/" + name, {"confirm": name, "backup": False}))
    assert sh("ls /etc/systemd/system | grep -c 'runlocal-w[0-9]' || true") == "0"


def t_connect_repository():
    sh("""openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj /CN=github.test -addext subjectAltName=DNS:github.test -keyout /tmp/gh.key -out /tmp/gh.crt 2>/dev/null
        cp /tmp/gh.crt /usr/local/share/ca-certificates/gh.crt; update-ca-certificates >/dev/null 2>&1; echo 127.0.0.1 github.test >> /etc/hosts""")
    subprocess.run(["docker", "exec", "-d", BOX, "python3", "-c", GITHUB], check=True)
    sh("for i in $(seq 40); do (echo > /dev/tcp/127.0.0.1/9443) 2>/dev/null && break; sleep 0.25; done")
    account = {"provider": "github", "url": "https://github.test:9443", "token": "good"}
    assert "rejected the token" in rejected("POST", "settings/git", {**account, "token": "bad"}) and api("GET", "git/repositories") == []
    api("POST", "settings/git", account)
    assert "good" not in json.dumps(api("GET", "settings")) and api("GET", "git/repositories") == [{"id": "github:me/site", "branch": "main"}]
    api("POST", "apps", {"type": "php", "name": "linked", "domains": "linked.localhost", "php": PHP})
    rejected("POST", "apps/linked/connect", {"repo": "github:../x"})
    rejected("POST", "apps/linked/connect", {"repo": "github:me/other"})  # exists, but the key cannot be added
    assert api("GET", "apps/linked")["repo"] == ""
    state = lambda: json.loads(sh("cat /tmp/github"))
    for _ in range(2):  # connecting again does not leave duplicates
        assert not api("POST", "apps/linked/connect", {"repo": "github:me/site"})["warning"]
        assert len(state()["keys"]) == len(state()["hooks"]) == 1 and state()["keys"][0]["read_only"]
    a = api("GET", "apps/linked")
    assert a["repo_link"] == "github:me/site" and a["branch"] == "main" and a["deploy_key"] == state()["keys"][0]["key"]
    sh(f"echo '{a['deploy_key']}' >> /home/git/.ssh/authorized_keys")
    hook = state()["hooks"][0]["config"]["url"].split("linked.localhost")[1]
    send = lambda body: site("linked.localhost", hook, f"-X POST -H 'Content-Type: application/json' -d '{body}'")
    assert send('{"zen":"x"}').endswith("200") and send('{"ref":"refs/heads/dev"}').endswith("200") and api("GET", "jobs?app=linked") == []
    assert send('{"ref":"refs/heads/main"}').endswith("200")
    assert job({"job": api("GET", "jobs?app=linked")[0]["id"]})["status"] == "ok" and "app ready" not in site("linked.localhost").lower()
    job_ok(api("DELETE", "apps/linked", {"confirm": "linked", "backup": False}))
    assert state() == {"keys": [], "hooks": []}
    api("POST", "settings/git", {"provider": "github", "token": ""})
    assert api("GET", "git/repositories") == []
    sh("pkill -f [g]ithub.test; pkill -f [/]tmp/gh.crt; true")


def t_processes():
    subprocess.run(["docker", "exec", "-d", BOX, "setpriv", "--reuid", "runlocal", "--regid", "runlocal", "--clear-groups", "timeout", "8", "php", "-r", "while (true);"], check=True)
    time.sleep(1)
    top = api("GET", "processes")
    busy = next(p for p in top["processes"] if "while (true)" in p["command"] and p["cpu"] > 0)
    assert busy["user"] == "runlocal" and busy["seconds"] < 60 and next(u for u in top["users"] if u["user"] == "runlocal")["cpu"] >= busy["cpu"]


def t_usage():
    """What the panel says against what really happened: a core kept busy, known visits and known files."""
    before = api("GET", "apps/one/usage?hours=1")
    count = lambda u, key: sum(p[key] for p in u["history"])
    write("one", "boom.php", "<?php http_response_code(500); echo str_repeat('x', 1000);")
    subprocess.run(["docker", "exec", "-d", BOX, "setpriv", "--reuid", "runlocal", "--regid", "runlocal", "--clear-groups", "timeout", "75", "bash", "-c", "php -r '$x = str_repeat(\"m\", 50 << 20); while (true);'; true", "runlocal-one"], check=True)
    time.sleep(22)
    for _ in range(7):
        site("one.localhost", "/boom.php")
    now = api("GET", "apps/one/usage?hours=1")["now"]
    one_core = 100 / api("GET", "status")["cores"]
    assert 0.5 * one_core < now["cpu"] < 1.2 * one_core, now  # less than a core only if the machine is overloaded
    assert 50 << 20 < now["memory"] < 200 << 20 and now["processes"] >= 1, now
    assert next(u for u in api("GET", "usage") if u["app"] == "one")["processes"] >= 1
    assert next(u for u in api("GET", "usage") if u["app"] == "two")["cpu"] < 0.3 * one_core
    for _ in range(16):
        time.sleep(5)
        after = api("GET", "apps/one/usage?hours=1")
        if count(after, "errors") >= count(before, "errors") + 7:
            break
    assert count(after, "errors") - count(before, "errors") == 7 and count(after, "bytes") - count(before, "bytes") >= 7000
    assert after["history"][-1]["memory"] > 50 << 20 and after["history"][-1]["cpu"] > 0
    real = int(sh("du -sxcB1 /home/runlocal/webapps/one /home/runlocal/.runlocal/one | tail -1 | cut -f1"))
    assert after["disk"] and abs(after["disk"]["files"] - real) < 60 << 20, (after["disk"], real)


def t_backups_and_clone():
    api("PATCH", "apps/one", {"db_name": "my_db"})
    pg = engine() == "postgresql"
    sql("my_db", "create table t(v text); insert into t values('before')")
    if pg:  # extensions: one that anybody can create, one that only the administrator can, and one that also keeps data of the database
        sh("""cd /usr/share/postgresql/*/extension; echo "default_version='1'" > rltest.control; echo "create table rl_conf(v text); grant select on rl_conf to public; select pg_extension_config_dump('rl_conf', '');
create function rl_admin() returns int language sql as 'select 1'; revoke all on function rl_admin() from public;" > rltest--1.sql""")
        sql("my_db", "create extension citext; create extension pgstattuple; create extension rltest; insert into rl_conf values ('mine'); create view w as select v from t; create function f() returns trigger language plpgsql as $$ begin new.v = 'by trigger'; return new; end $$; create trigger tr before insert on t for each row execute function f()")
    else:
        sql("my_db", "create event e on schedule every 1 day do delete from t where 0; create view w as select v from t; create trigger tr2 before insert on t for each row set new.v='by trigger'; create procedure p() insert into t values ('x')")
    sh("mkdir -p /home/runlocal/webapps/one/bootstrap/cache; touch /home/runlocal/webapps/one/bootstrap/cache/config.php; chown -R runlocal: /home/runlocal/webapps/one")
    job_ok(api("POST", "apps/one/backups", {}))
    good = api("GET", "apps/one/backups")[0]["name"]
    sql("my_db", "update t set v='after'")
    sh("echo broken > /home/runlocal/webapps/one/index.php")
    job_ok(api("POST", f"apps/one/backups/{good}", {}))
    assert sql("my_db", "select v from t") == "before" and "runlocal20" in site("one.localhost")
    if pg:
        assert sql("my_db", "select extname from pg_extension where extowner=10 order by 1").split() == ["pgstattuple", "plpgsql", "rltest"]
        # they still belong to the administrator: what they keep for it is not for the users of the database
        assert sql("my_db", "select has_function_privilege('my_db:o', 'rl_admin()', 'execute'), (select rolsuper from pg_roles where rolname='my_db:o'), (select v from rl_conf)") == "f|f|mine"
        sql("my_db", "insert into t values ('x')")
    else:
        assert len(sql("my_db", "show events").splitlines()) == 1
        sql("my_db", "call p()")  # it needs its owner to exist
    assert sql("my_db", "select v from w where v like 'by%'") == "by trigger"
    sql("my_db", "delete from t where v='by trigger'")
    assert sh("stat -c %U /home/runlocal/webapps/one/index.php") == "runlocal"
    write("one", ".env", "DB_DATABASE=my_db\nDB_USERNAME=my_db\nDB_PASSWORD=x\n")
    job_ok(api("POST", "apps/one/clone", {"name": "one-hidden", "domains": "hidden.localhost", "hide_user": "team", "hide_password": "s3cret"}))
    assert site("hidden.localhost").endswith("401") and "noindex" in sh("curl -sI -u team:s3cret -H 'Host: hidden.localhost' localhost/")
    rejected("POST", "apps/one/clone", {"name": "one-bad", "domains": "bad.localhost", "hide_user": "team", "hide_password": ""})
    job_ok(api("DELETE", "apps/one-hidden", {"confirm": "one-hidden", "backup": False}))
    job_ok(api("POST", "apps/one/clone", {"name": "one-staging", "domains": "staging.localhost"}))
    assert "runlocal20" in site("staging.localhost")
    sh("test ! -e /home/runlocal/webapps/one-staging/bootstrap/cache/config.php")
    env = dict(l.split("=") for l in sh("cat /home/runlocal/webapps/one-staging/.env").splitlines())
    assert sql(env["DB_DATABASE"], "select v from t", env["DB_USERNAME"], env["DB_PASSWORD"]) == "before"
    api("PATCH", "apps/one", {"backup_daily": True, "backup_keep": 1})
    sh("runlocal backup-all && sleep 1.1 && touch -d '3 days ago' /var/lib/runlocal/backups/one/*-auto.tar.gz && runlocal backup-all && sleep 1.1 && runlocal backup-all")
    assert sum("auto" in b["name"] for b in api("GET", "apps/one/backups")) == 1
    rejected("DELETE", "apps/one/backups/..%2F..%2Frunlocal.db")
    # what a backup leaves out is not deleted when it is restored
    sql("my_db", "create table log(v text); insert into log values('old')")
    sh("mkdir -p /home/runlocal/webapps/one/cache; echo old > /home/runlocal/webapps/one/cache/x; chown -R runlocal: /home/runlocal/webapps/one")
    api("PATCH", "apps/one", {"backup_exclude": "cache missing", "backup_skip_tables": "log nothing"})
    rejected("PATCH", "apps/one", {"backup_exclude": "../two"})
    job_ok(api("POST", "apps/one/backups", {}))
    good = next(b["name"] for b in api("GET", "apps/one/backups") if "manual" in b["name"])
    assert "app/./cache" not in sh(f"tar -tzf /var/lib/runlocal/backups/one/{good}")
    sql("my_db", "update t set v='after'; update log set v='new'; create table extra(v text)")
    sh("echo new > /home/runlocal/webapps/one/cache/x")
    job_ok(api("POST", f"apps/one/backups/{good}", {}))
    assert sql("my_db", "select v from t union all select v from log").split() == ["before", "new"] and tables("my_db") == ["log", "mine"] + (["rl_conf", "t"] if pg else ["t", "w"])
    assert sh("cat /home/runlocal/webapps/one/cache/x") == "new"
    # the same backup in a new app and on another one, which keeps its own credentials
    job_ok(api("POST", "apps/one/clone", {"name": "one-old", "domains": "old.localhost", "backup": good}))
    assert sql("one_old", "select count(*) from log") == "0" and "runlocal20" in site("old.localhost")
    sql("my_db", "update t set v='x'")
    before = sh("cat /home/runlocal/webapps/one-staging/.env")
    job_ok(api("POST", f"apps/one/backups/{good}", {"to": "one-staging"}))
    assert sh("cat /home/runlocal/webapps/one-staging/.env") == before and sql("one_staging", "select v from t") == "before"
    api("DELETE", "apps/one-old", {"confirm": "one-old", "backup": False})


# The rclone of Ubuntu 24.04 cannot serve S3 yet. Just enough of it: list, read, write and delete files in /srv/s3.
S3 = """
import hashlib, os, ssl, urllib.parse
from email.utils import formatdate
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
class S3(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def answer(self, code, body=b"", **more):
        self.send_response(code); [self.send_header(k.replace("_", "-"), v) for k, v in {"Content_Length": str(len(body)), **more}.items()]; self.end_headers()
        if self.command != "HEAD": self.wfile.write(body)
    def do_GET(self):
        url = urllib.parse.urlparse(self.path); query = dict(urllib.parse.parse_qsl(url.query)); path = "/srv/s3" + urllib.parse.unquote(url.path)
        if os.path.isfile(path):
            data = open(path, "rb").read()
            return self.answer(200, data, ETag='"%s"' % hashlib.md5(data).hexdigest(), Last_Modified=formatdate(os.path.getmtime(path), usegmt=True))
        if self.command == "HEAD": return self.answer(404)
        bucket, prefix, cut, files, folders = path.rstrip("/"), query.get("prefix", ""), query.get("delimiter"), "", set()
        for name in sorted(os.path.relpath(os.path.join(d, f), bucket) for d, _, fs in os.walk(bucket) for f in fs):
            if not name.startswith(prefix): continue
            if cut and cut in name[len(prefix):]: folders.add(prefix + name[len(prefix):].split(cut)[0] + cut); continue
            files += "<Contents><Key>%s</Key><Size>%d</Size><LastModified>2026-01-01T00:00:00.000Z</LastModified><ETag>x</ETag></Contents>" % (name, os.path.getsize(os.path.join(bucket, name)))
        self.answer(200, ("<ListBucketResult><IsTruncated>false</IsTruncated>" + files + "".join("<CommonPrefixes><Prefix>%s</Prefix></CommonPrefixes>" % f for f in folders) + "</ListBucketResult>").encode(), Content_Type="application/xml")
    do_HEAD = do_GET
    def do_DELETE(self):
        os.remove("/srv/s3" + urllib.parse.unquote(self.path.split("?")[0])); self.answer(204)
    def do_PUT(self):
        path = "/srv/s3" + urllib.parse.unquote(self.path.split("?")[0]); os.makedirs(os.path.dirname(path), exist_ok=True)
        data = self.rfile.read(int(self.headers["Content-Length"]))
        if os.path.exists("/srv/full"): return self.answer(403)
        open(path, "wb").write(data)
        self.answer(200, ETag='"%s"' % hashlib.md5(data).hexdigest())
server = ThreadingHTTPServer(("127.0.0.1", 9100), S3)
context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER); context.load_cert_chain("/usr/local/share/ca-certificates/s3.crt", "/srv/s3.key")
server.socket = context.wrap_socket(server.socket, server_side=True); server.serve_forever()
"""


def start_s3():
    sh("mkdir -p /srv/s3/rl; openssl req -x509 -newkey rsa:2048 -nodes -days 5 -subj /CN=s3 -addext subjectAltName=IP:127.0.0.1 -keyout /srv/s3.key -out /usr/local/share/ca-certificates/s3.crt 2>/dev/null; update-ca-certificates 2>/dev/null")
    subprocess.run(["docker", "exec", "-i", BOX, "bash", "-c", "cat > /srv/s3.py"], input=S3, text=True, check=True)
    sh("systemd-run --quiet --unit s3test python3 /srv/s3.py; sleep 2; systemctl restart runlocal; sleep 2")
    return {"endpoint": "https://127.0.0.1:9100", "region": "x", "bucket": "rl/box", "key": "AKID", "secret": "SECRET"}


def t_storage():
    """Backups that are only in the external storage, and a server that has lost a web app."""
    s3 = start_s3()
    api("POST", "settings/s3", s3)
    assert api("GET", "stored") == []
    api("POST", "apps", {"type": "php", "name": "away", "domains": "away.localhost", "php": PHP})
    password = api("POST", "databases", {"name": "away_db", "user": True})["password"]
    sql("away_db", "create table t(v text); insert into t values('kept')")
    write("away", ".env", f"DB_DATABASE=away_db\nDB_USERNAME=away_db\nDB_PASSWORD={password}\n")
    write("away", "index.php", "<?php echo 'AWAY ', __DIR__;")
    api("PATCH", "apps/away", {"db_name": "away_db", "memory_mb": 300, "auth_user": "ana", "auth_password": "pw"})
    api("POST", "apps/away/crons", {"schedule": "5 5 * * *", "command": "php cron.php"})
    api("POST", "apps/away/workers", {"command": "sleep 1000", "procs": 1})
    nginx("away", ("location.main", "ping", "location = /ping { return 200 pong; }"))
    # the automatic one is a job too, and it goes to the storage
    api("PATCH", "apps/away", {"backup_daily": True})
    sh("runlocal backup-all")
    jobs = [j for j in api("GET", "jobs?app=away") if j["kind"] == "backup"]
    assert [j["status"] for j in jobs] == ["ok"] and "Uploading" in api("GET", f"jobs/{jobs[0]['id']}")["log"], jobs
    stored = api("GET", "apps/away/stored")
    name = stored[0]["name"]
    assert len(stored) == 1 and stored[0]["database"] and stored[0]["settings"] and "-auto" in name, stored
    # only as many automatic ones as chosen, and never those made by hand; without choosing, all of them
    box = "/srv/s3/rl/box/away"
    sh(f"cd {box}; for d in 1 2 3; do for e in tar.gz json; do echo x > 2020010$d-000000-auto.$e; done; done; echo x > 20200101-000000-manual.tar.gz")
    again = "sleep 1.1; find /var/lib/runlocal/backups/away -name '*-auto*' -exec touch -d '3 days ago' {} +; runlocal backup-all"
    sh(again)
    assert len(api("GET", "apps/away/stored")) == 6
    api("POST", "settings/s3", {"bucket": "rl/box", "keep": 3})  # without writing the keys again
    rejected("POST", "settings/s3", {"bucket": "rl/other", "keep": 3})
    sh(again)
    left = [b["name"] for b in api("GET", "apps/away/stored")]
    assert len(left) == 4 and name in left and left[-1] == "20200101-000000-manual.tar.gz" and sh(f"ls {box} | grep -c 2020") == "1", left
    api("POST", "settings/s3", {**s3, "keep": 0})
    sh(f"cd {box}; ls | grep -v {name.split('.')[0]} | xargs rm; cd /var/lib/runlocal/backups/away; ls | grep -v {name.split('.')[0]} | xargs rm")
    # deleted here, restored from there
    api("DELETE", f"apps/away/backups/{name}")
    assert api("GET", "apps/away/backups") == []
    sql("away_db", "update t set v='changed'")
    write("away", "index.php", "<?php echo 'BROKEN';")
    job_ok(api("POST", f"apps/away/backups/{name}", {}))
    assert sql("away_db", "select v from t") == "kept" and "AWAY" in site("away.localhost", "/", "-u ana:pw")
    assert ["before-restore" in b["name"] for b in api("GET", "apps/away/backups")] == [True]  # the downloaded one is not left behind
    job_ok(api("POST", "apps/away/clone", {"name": "away-copy", "domains": "away-copy.localhost", "backup": name}))
    assert sql("away_copy", "select v from t") == "kept"
    job_ok(api("DELETE", "apps/away-copy", {"confirm": "away-copy", "backup": False}))
    api("DELETE", "databases/away_copy", {"confirm": "away_copy"})
    code, data = raw("GET", "/api/download?ticket=" + api("POST", "ticket", {"app": "away", "backup": name})["ticket"])
    assert code == 200 and data[:2] == b"\x1f\x8b", (code, data[:200])
    rejected("POST", "leftovers/away", {"backup": name})  # it is here
    # everything is lost, except the storage
    job_ok(api("DELETE", "apps/away", {"confirm": "away", "backup": False}))
    api("DELETE", "databases/away_db", {"confirm": "away_db"})
    api("DELETE", "dbusers/away_db", {})
    sh("rm -rf /var/lib/runlocal/backups/away")
    lost = [a for a in api("GET", "stored") if a["name"] == "away"]
    assert lost and lost[0]["backups"] == 1 and lost[0]["last"] == name, lost
    rejected("POST", "leftovers/away", {"backup": "../x.tar.gz"})
    rejected("POST", "leftovers/away", {"backup": "20200101-000000-auto.tar.gz"})
    # a copy that cannot be read is undone completely
    sh(f"cd /srv/s3/rl/box/away; cp {name} /srv/good; head -c 100 /srv/good > {name}")
    assert "Rolling back" in job(api("POST", "leftovers/away", {"backup": name}))["log"]
    assert "away" not in [a["name"] for a in api("GET", "apps")] + [d["name"] for d in api("GET", "databases")["databases"]] and sh("ls -d /home/runlocal/webapps/away 2>/dev/null; true") == ""
    sh(f"cp /srv/good /srv/s3/rl/box/away/{name}")
    job_ok(api("POST", "leftovers/away", {"backup": name}))
    a = api("GET", "apps/away")
    assert (a["domains"], a["memory_mb"], a["db_name"], a["backup_daily"], a["auth_user"]) == ("away.localhost", 300, "away_db", 1, "ana")
    assert [c["command"] for c in a["crons"]] == ["php cron.php"] and a["workers"][0]["running"] == 1
    env = dict(l.split("=") for l in sh("cat /home/runlocal/webapps/away/.env").splitlines())
    assert env["DB_PASSWORD"] != password and sql(env["DB_DATABASE"], "select v from t", env["DB_USERNAME"], env["DB_PASSWORD"]) == "kept"
    assert "AWAY /home/runlocal/webapps/away" in site("away.localhost", "/", "-u ana:pw") and "pong" in site("away.localhost", "/ping", "-u ana:pw") and site("away.localhost").endswith("401")
    # deleted with its database still here: it keeps its password, and what it had is saved first
    job_ok(api("DELETE", "apps/away", {"confirm": "away", "backup": True}))
    final = [b for b in api("GET", "apps/away/backups") if "final" in b["name"]][0]["name"]
    sql("away_db", "update t set v='later'")
    job_ok(api("POST", "leftovers/away", {"backup": final, "domains": "other.localhost"}))
    assert sh("cat /home/runlocal/webapps/away/.env").count(env["DB_PASSWORD"]) == 1 and sql("away_db", "select v from t") == "kept"
    assert "AWAY" in site("other.localhost", "/", "-u ana:pw") and any("before-restore" in b["name"] for b in api("GET", "apps/away/backups"))
    # a failure is seen in the panel, and so is a backup that has not been made for days
    sh("touch /srv/full; touch -d '3 days ago' /var/lib/runlocal/backups/away/*-auto.tar.gz 2>/dev/null; runlocal backup-all 2>/dev/null; true")
    assert [a["last_backup"] for a in api("GET", "apps") if a["name"] == "away"] == ["error"]
    sh("systemctl stop s3test")
    assert "does not answer" in rejected("GET", "apps/away/stored")
    job_ok(api("DELETE", "apps/away", {"confirm": "away", "backup": False}))
    api("POST", "settings/s3", {"bucket": ""})
    api("DELETE", "databases/away_db", {"confirm": "away_db"}), api("DELETE", "dbusers/away_db", {})
    sh("rm -rf /srv/s3* /srv/good /srv/full /usr/local/share/ca-certificates/s3.crt /var/lib/runlocal/backups/away; update-ca-certificates --fresh >/dev/null 2>&1; systemctl reset-failed s3test; true")


def t_panel_copy():
    """People, tokens, keys and settings come back on another server, and only with the password."""
    global token
    api("POST", "users", {"name": "helper", "role": "developer", "password": "a-long-password", "apps": ["one"]})
    api("POST", "keys", {"name": "laptop", "key": "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl copy"})
    api("POST", "settings/name", {"name": "Before"})
    machine = api("POST", "tokens", {"name": "scripts"})["token"]
    link = sh("runlocal link").split("#")[1]
    rejected("POST", "settings/panel", {"password": "short"})
    api("POST", "settings/panel", {"password": "the password of the copy"})
    code, data = raw("GET", "/api/download?ticket=" + api("POST", "ticket", {"panel": True})["ticket"])
    assert code == 200 and data.startswith(b"runlocal-panel-1:") and b"helper" not in data, data[:100]
    apps = len(api("GET", "apps"))
    api("DELETE", "users/" + str(next(u["id"] for u in api("GET", "users") if u["name"] == "helper")))
    api("DELETE", "keys/" + str(next(k["id"] for k in api("GET", "keys") if k["name"] == "laptop")))
    api("POST", "settings/name", {"name": "After"})
    copy = {"text": data.decode(), "password": "the password of the copy"}
    assert "Wrong password" in rejected("POST", "settings/panel/restore", {**copy, "password": "another password"})
    assert "not a copy" in rejected("POST", "settings/panel/restore", {**copy, "text": "x"})
    rejected("POST", "settings/panel/restore", {"file": "../../x", "password": "x"})
    assert "helper" not in [u["name"] for u in api("GET", "users")]
    assert raw("POST", "/api/settings/panel/restore", json.dumps(copy).encode())[0] == 200
    assert raw("GET", "/api/me")[0] == 401  # signed in before: not any more
    for token in (machine, link, api_login("admin", PASSWORD)):
        assert api("GET", "me")["server"] == "Before"
    helper = next(u for u in api("GET", "users") if u["name"] == "helper")
    assert "laptop" in [k["name"] for k in api("GET", "keys")] and len(api("GET", "apps")) == apps
    admin, token = token, api_login("helper", "a-long-password")
    assert [a["name"] for a in api("GET", "apps")] == ["one"]
    token = admin
    api("DELETE", f"users/{helper['id']}")
    api("DELETE", "keys/" + str(next(k["id"] for k in api("GET", "keys") if k["name"] == "laptop")))
    # every day to the storage too, with as many copies as chosen
    api("POST", "settings/s3", {**start_s3(), "bucket": "rl/panel", "keep": 2})
    sh("mkdir -p /srv/s3/rl/panel/_panel; echo x | tee /srv/s3/rl/panel/_panel/20200101-000000.backup > /srv/s3/rl/panel/_panel/20200102-000000.backup")
    api("POST", "settings/panel", {})
    copies = [c["name"] for c in api("GET", "settings/panel")]
    assert len(copies) == 2 and copies[1] == "20200102-000000.backup" and api("GET", "stored") == [], copies
    sql = "import sqlite3; c = sqlite3.connect('/var/lib/runlocal/runlocal.db'); c.execute(\"update settings set value=value-200000 where key='panel_backup_at'\"); c.commit()"
    time.sleep(1.1)
    sh(f"python3 -c {shlex.quote(sql)}; runlocal backup-all; runlocal backup-all")
    later = [c["name"] for c in api("GET", "settings/panel")]
    assert len(later) == 2 and later[1] == copies[0], later
    assert raw("POST", "/api/settings/panel/restore", json.dumps({"file": later[0], "password": copy["password"]}).encode())[0] == 200
    token = api_login("admin", PASSWORD)
    api("POST", "settings/s3", {"bucket": ""})
    sh("systemctl stop s3test")


def api_login(name, password):
    global token
    token = ""
    return api("POST", "login", {"name": name, "password": password})["token"]


def console(user, at=""):
    size = {"cols": 100, "rows": 30, "password": PASSWORD}
    home = "/root" if user == "root" else "/home/" + user
    id = api("POST", at + "console", {"user": user, **size})["id"]
    out = opener.open(urllib.request.Request(f"{URL}/api/{at}console/{id}", headers={"Authorization": "Bearer " + token}), timeout=20)
    api("POST", f"{at}console/{id}", {"data": "echo I-$(id -un)-$(pwd)-$(stty size)-$((6*7)); touch /usr/console-$USER\n"})
    seen = b""
    while b"-42" not in seen:
        seen += out.read1()
    assert f"I-{user}-{home}-30 100-42" in seen.decode(), seen
    api("POST", f"{at}console/{id}", {"cols": 90, "rows": 20})
    api("POST", f"{at}console/{id}", {"data": "stty size; sleep 1000\n"})
    while b"20 90" not in seen:
        seen += out.read1()
    if not at:
        rejected("GET", f"console/{id}")  # only one reads it
    assert user in sh("ps -o user= -C sleep").split()
    out.close()
    assert eventually(lambda: sh("systemctl list-units --no-legend 'runlocal-console-*'") == ""), "it stays open"
    assert eventually(lambda: "closed" in rejected("POST", f"{at}console/{id}", {"data": "x"}))


def t_console():
    """A terminal as root or as a system user, which ends when whoever opened it leaves."""
    size = {"cols": 100, "rows": 30}
    assert "Incorrect" in rejected("POST", "console", {"user": "runlocal", "password": "wrong", **size})
    for bad in ({"user": "www-data"}, {"user": "x; id"}, {"user": "root", "cols": 0}, {"user": "root", "rows": "1; id"}):
        rejected("POST", "console", {**size, "password": PASSWORD, **bad})
    console("runlocal")
    console("root")
    assert sh("ls /usr/console-* /run/runlocal/console-* 2>/dev/null", ok=False) == "/usr/console-root" and sh("rm /usr/console-root") == ""
    # nor does it outlive the agent
    id = api("POST", "console", {"user": "runlocal", "password": PASSWORD, **size})["id"]
    sh("sleep 1; systemctl restart runlocal; sleep 2")
    assert eventually(lambda: sh("systemctl list-units --no-legend 'runlocal-console-*'; ls /run/runlocal") == "agent.sock") and "closed" in rejected("POST", "console/" + id, {"data": "x"})
    said = [e["action"] for e in api("GET", "events")][:5]
    assert "POST console" in said and not any("console/" in a for a in said), said


def t_mcp():
    """The API for AI assistants, with a token or on the console of the server."""
    made = api("POST", "tokens", {"name": "assistant"})["token"]
    def ask(method, params=None, key=made, id=1):
        r = urllib.request.Request(URL + "/mcp", data=json.dumps({"jsonrpc": "2.0", "id": id, "method": method, "params": params or {}}).encode(), headers={"Authorization": "Bearer " + key})
        with opener.open(r, timeout=60) as f:
            return json.loads(f.read() or b"null")
    def call(name, **arguments):
        r = ask("tools/call", {"name": name, "arguments": arguments})["result"]
        return r["isError"], r["content"][0]["text"]
    assert ask("initialize", {"protocolVersion": "2025-06-18"})["result"]["serverInfo"]["name"] == "runlocal"
    assert ask("notifications/initialized", id=None) is None
    assert [t["name"] for t in ask("tools/list")["result"]["tools"]] == ["api_reference", "read", "change"]
    assert "POST apps/{app}/deploy" in call("api_reference")[1]
    failed, text = call("read", path="apps")
    assert not failed and "one" in [a["name"] for a in json.loads(text)]
    assert call("read", path="apps/none")[0] and call("read", path="nowhere")[0] and call("change", method="NO SENSE", path="apps")[0]
    assert call("read", path="console/" + "a" * 48)[0]
    failed, text = call("change", method="PUT", path="upload?app=one&path=mcp.txt", body="written by an assistant")
    assert not failed and site("one.localhost", "/mcp.txt").startswith("written by an assistant"), text
    failed, text = call("change", method="POST", path="apps/one/files/delete", body={"path": "mcp.txt"})
    assert not failed and "token: assistant" in [e["user"] for e in api("GET", "events")][:3], text
    try:
        ask("tools/list", key="x" * 48)
        assert False, "it answered without a valid token"
    except urllib.error.HTTPError as e:
        assert e.code == 401
    lines = [{"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}, {"jsonrpc": "2.0", "method": "notifications/initialized"}, {"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "read", "arguments": {"path": "me"}}}]
    r = subprocess.run(["docker", "exec", "-i", BOX, "runlocal", "mcp"], input="".join(json.dumps(m) + "\n" for m in lines), capture_output=True, text=True, timeout=60)
    answers = [json.loads(l) for l in r.stdout.splitlines()]
    assert [a["id"] for a in answers] == [1, 2] and json.loads(answers[1]["result"]["content"][0]["text"])["role"] == "admin", r
    left = api("GET", "tokens")
    assert "MCP on the console" not in [t["name"] for t in left]
    api("DELETE", "tokens/" + str(next(t["id"] for t in left if t["name"] == "assistant")))


def t_move():
    """To another system user, with everything it has, and back when something fails."""
    api("POST", "system-users", {"name": "mover"})
    api("POST", "apps", {"type": "php", "name": "roam", "domains": "roam.localhost", "php": PHP})
    api("POST", "apps", {"type": "static", "name": "roam-near", "domains": "near.localhost"})
    old, private = "/home/runlocal/webapps/roam", "/home/runlocal/.runlocal/roam"
    write("roam", "index.php", "<?php echo get_current_user(), ' ', __DIR__, ' ', (require 'conf.php');")
    write("roam", "conf.php", f"<?php return '{old}/x {old}-near';")
    sh(f"cd {old}; mkdir up; echo 1 > up/f; chmod 654 up/f; ln -s {old}/up/f abs; mkdir -p {private}/shared; echo S > {private}/shared/s; ln -s {private}/shared/s s; chown -hR runlocal: {old} {private}")
    api("POST", "apps/roam/crons", {"schedule": "5 5 * * *", "command": f"touch {old}/ran; ls {old}-near"})
    api("POST", "apps/roam/workers", {"command": f"cd {old}; id -un > who; sleep 1000", "procs": 1})
    nginx("roam", ("location.main", "docs", f"location /docs/ {{ alias {old}/up/; }}"))
    key = api("GET", "apps/roam")["deploy_key"]
    for owner in ("runlocal", "nobody", "root", "", "one"):
        rejected("POST", "apps/roam/owner", {"owner": owner})
    # something it cannot read: nothing changes
    state = f"cat /etc/nginx/sites-enabled/runlocal-roam.conf /etc/cron.d/runlocal-roam /etc/php/{PHP}/fpm/pool.d/runlocal-roam.conf /etc/systemd/system/runlocal-w*@.service; find {old} {private} -printf '%p %u %m %l\\n' | grep -v ' \\|/tmp' | sort; ls -d /home/mover/webapps/* /home/mover/.runlocal/* 2>/dev/null"
    before, page = sh(state, ok=False), site("roam.localhost")
    # the backup would stop it before: it has to fail in the middle of the move
    sh(f"mkdir -p {private}/releases/r; echo x > {private}/releases/r/no; chmod 600 {private}/releases/r/no")
    j = job(api("POST", "apps/roam/owner", {"owner": "mover"}))
    assert j["status"] == "error" and "as it was" in j["log"], j["log"]
    sh(f"rm -r {private}/releases")
    assert sh(state, ok=False) == before and site("roam.localhost") == page and page.endswith("200"), sh(state, ok=False)
    assert api("GET", "apps/roam")["workers"][0]["running"] == 1 and api("GET", "apps/roam")["maintenance"] == 0
    j = job_ok(api("POST", "apps/roam/owner", {"owner": "mover"}))
    new, a = "/home/mover/webapps/roam", api("GET", "apps/roam")
    assert (a["owner"], a["path"], a["maintenance"], a["deploy_key"]) == ("mover", new, 0, key), a
    assert site("roam.localhost") == f"mover {new} {new}/x {old}-near\n200", site("roam.localhost")
    assert a["crons"][0]["command"] == f"touch {new}/ran; ls {old}-near" and " mover t=" in sh("cat /etc/cron.d/runlocal-roam")
    assert site("roam.localhost", "/docs/f").startswith("1") and sh(f"cat {new}/who") == "mover"
    assert sh(f"cat {new}/abs {new}/s; stat -c '%U %a' {new}/up/f; readlink {new}/s").split() == ["1", "S", "mover", "654", "/home/mover/.runlocal/roam/shared/s"]
    assert sh(f"ls -d {old} {private} 2>/dev/null; true") == "" and site("near.localhost").endswith("200")
    # from an older version, where the user was only for the app
    sh("""systemctl stop runlocal; useradd -m -u 29999 -U vintage; mkdir -p /home/vintage/app /home/vintage/releases/r1 /home/vintage/shared; echo V > /home/vintage/releases/r1/index.html; rmdir /home/vintage/app; ln -s /home/vintage/releases/r1 /home/vintage/app
echo mine > /home/vintage/notes; chown -hR vintage: /home/vintage; python3 -c "import sqlite3; c=sqlite3.connect('/var/lib/runlocal/runlocal.db'); c.execute(\\"insert into apps(name,uid,type,domains,hook_token,owner,path) values('vintage',29999,'static','vintage.localhost','x','vintage','/home/vintage/app')\\"); c.commit()"; systemctl start runlocal; sleep 3""")
    assert api("GET", "apps/vintage")["own_user"] and site("vintage.localhost").startswith("V")
    job_ok(api("POST", "apps/vintage/owner", {"owner": "runlocal"}))
    a = api("GET", "apps/vintage")
    assert not a["own_user"] and eventually(lambda: site("vintage.localhost").startswith("V")) and sh(f"readlink {a['path']}") == "/home/runlocal/.runlocal/vintage/releases/r1"
    assert sh("cat /home/vintage/notes; ls /home/vintage") == "mine\nnotes\ntmp" and {"name": "vintage", "shared": True} in [{k: u[k] for k in ("name", "shared")} for u in api("GET", "system-users")]
    for name in ("roam", "roam-near", "vintage"):
        job_ok(api("DELETE", "apps/" + name, {"confirm": name, "backup": False}))
        sh(f"rm -rf /var/lib/runlocal/backups/{name}")
    for user in ("mover", "vintage"):
        api("DELETE", "system-users/" + user, {"confirm": user})


def t_staging():
    """Copies in both directions, and undoes a copy that fails halfway."""
    assert api("GET", "apps/one-staging/sync")["production"] == "one"
    assert "not a clone" in rejected("GET", "apps/one/sync")
    write("one-staging", "new.php", "<?php echo 'new';")
    sh("mkdir -p /home/runlocal/webapps/one/keep /home/runlocal/webapps/one-staging/keep; chown runlocal: /home/runlocal/webapps/one/keep; chown runlocal: /home/runlocal/webapps/one-staging/keep")
    write("one-staging", "keep/a", "staging")
    write("one", "keep/a", "live")
    write("one", "stale.php", "x")
    live = sh("cat /home/runlocal/webapps/one/.env")
    sql("one_staging", "update t set v='staged'; update log set v='staged'")
    sql("my_db", "delete from log; insert into log values('live')")
    rejected("POST", "apps/one-staging/sync", {"direction": "push", "files": True, "keep": "../x"})
    rejected("POST", "apps/one-staging/sync", {"direction": "push", "database": True, "tables": "nope"})
    if engine() == "postgresql":  # it does not replace a table that a view needs: it says so and leaves everything as it was
        j = job(api("POST", "apps/one-staging/sync", {"direction": "push", "database": True, "tables": "t"}))
        assert j["status"] == "error" and "w depends on table" in j["log"] and sql("my_db", "select v from t") == "x", j["log"]
        sql("my_db", "drop view w")
    job_ok(api("POST", "apps/one-staging/sync", {"direction": "push", "files": True, "database": True, "tables": "t", "keep": "keep"}))
    assert "new" in site("one.localhost", "/new.php") and sh("cat /home/runlocal/webapps/one/keep/a") == "live" and sh("cat /home/runlocal/webapps/one/.env") == live
    assert sh("test -e /home/runlocal/webapps/one/stale.php && echo yes || echo no") == "no"
    assert sql("my_db", "select v from t union all select v from log").split() == ["staged", "live"]
    assert sh("stat -c %U /home/runlocal/webapps/one/new.php") == "runlocal"
    # a folder the app cannot replace makes it fail: everything goes back
    sql("my_db", "update t set v='live'")
    sh("echo local > /home/runlocal/webapps/one/new.php; mkdir /home/runlocal/webapps/one/locked; touch /home/runlocal/webapps/one/locked/x; chmod 755 /home/runlocal/webapps/one/locked")
    assert job(api("POST", "apps/one-staging/sync", {"direction": "push", "files": True, "database": True}))["status"] == "error"
    assert sh("cat /home/runlocal/webapps/one/new.php") == "local" and sql("my_db", "select v from t") == "live"
    sh("rm -rf /home/runlocal/webapps/one/locked /home/runlocal/webapps/one.old")
    job_ok(api("POST", "apps/one-staging/sync", {"direction": "pull", "database": True}))
    assert sql("one_staging", "select v from t") == "live"


def t_web_options():
    head = lambda host, path="/", extra="", scheme="http": site(host, path, "-D - " + extra, scheme)
    api("POST", "apps", {"type": "static", "name": "opts", "domains": "opts.localhost www.opts.localhost"})
    api("PATCH", "apps/opts", {"www": "remove", "headers": "X-Frame-Options: DENY\nX-Mine: a b", "block_bots": True, "default_app": True})
    assert "Location: http://opts.localhost/a?b=1" in head("www.opts.localhost", "/a?b=1").replace("location", "Location")
    out = head("opts.localhost")
    assert "X-Frame-Options: DENY" in out and "X-Mine: a b" in out and "SAMEORIGIN" not in out and out.endswith("200")
    assert head("opts.localhost", "/", "-A 'Mozilla AhrefsBot/7'").endswith("403") and head("opts.localhost", "/", "-A Googlebot").endswith("200")
    assert "http://opts.localhost/x" in head("unknown.example", "/x") and "opts" not in head("one.localhost")
    rejected("PATCH", "apps/opts", {"headers": 'X: "; root /;'})
    rejected("PATCH", "apps/opts", {"domains": "opts.localhost"})  # nothing left to redirect
    assert "already the default" in rejected("PATCH", "apps/one", {"default_app": True})
    api("PATCH", "apps/opts", {"maintenance": True})
    out = head("opts.localhost")
    assert "Back soon" in out and "Retry-After" in out and out.endswith("503")
    api("PATCH", "apps/opts", {"maintenance": False, "domains": "opts.localhost www.opts.localhost *.opts.localhost"})
    assert head("any.opts.localhost").endswith("200")
    assert "DNS" in rejected("POST", "apps/opts/ssl", {"mode": "letsencrypt"})
    # own certificate: checked before it is used
    make = "openssl req -x509 -newkey rsa:2048 -nodes -days %s -subj /CN=x -addext subjectAltName=DNS:opts.localhost,DNS:*.opts.localhost -keyout /tmp/k -out /tmp/c 2>/dev/null; cat /tmp/%s"
    crt, key = sh(make % (90, "c")), sh("cat /tmp/k")
    sh(make % (5, "c")); other = sh("cat /tmp/k"); short = sh("cat /tmp/c")
    assert "does not belong" in rejected("POST", "apps/opts/ssl", {"mode": "custom", "certificate": crt, "private_key": other})
    assert "not valid" in rejected("POST", "apps/opts/ssl", {"mode": "custom", "certificate": "x", "private_key": key})
    assert site("opts.localhost").endswith("200")
    assert not (api("POST", "apps/opts/ssl", {"mode": "custom", "certificate": crt, "private_key": key}) or {}).get("warning")
    api("PATCH", "apps/opts", {"hsts": True})
    out = head("opts.localhost", "/", "-k", "https")
    assert "max-age=31536000" in out and out.endswith("200") and "https://opts.localhost/" in head("www.opts.localhost", "/", "-k", "https")
    assert sh("stat -c %a /var/lib/runlocal/ssl/opts.custom.key") == "600" and "PRIVATE" not in json.dumps(api("GET", "apps/opts"))
    api("POST", "apps/opts/ssl", {"mode": "custom", "certificate": short, "private_key": other})
    api("DELETE", "apps/opts", {"confirm": "opts", "backup": False})


def t_logs():
    for _ in range(3):
        site("one.localhost", "/needle-1", "-A 'Tester \"quoted\"'")
    site("one.localhost", "/other")
    sh("""cd /var/log/runlocal/one; echo '9.9.9.9 - - [01/Jan/2020:00:00:00 +0000] "GET /ancient HTTP/1.1" 500 7 "-" "old"' | gzip > access.log.2.gz; echo 'PHP Warning: thing' >> php.log""")
    log = api("GET", "apps/one/logs/access?q=NEEDLE-1")
    assert len(log["rows"]) == 3 and log["rows"][0]["path"] == "/needle-1" and "quoted" in log["rows"][0]["agent"] and log["complete"]
    assert [r["path"] for r in api("GET", "apps/one/logs/access?q=ancient&status=5")["rows"]] == ["/ancient"]
    assert api("GET", "apps/one/logs/access?q=ancient&status=4")["rows"] == []
    assert sum(sum(b) for b in log["chart"]["bars"]) == 3
    old = api("GET", "apps/one/logs/access?q=ancient")["chart"]
    assert old == {"from": 1577836800, "step": 60, "bars": [[0, 0, 1]]}, old
    assert api("GET", "apps/one/logs/access?q=ancient&from=1577836800&to=1577836860")["rows"] and not api("GET", "apps/one/logs/access?q=ancient&from=1577836860")["rows"]
    assert api("GET", "apps/one/logs/access?q=needle-1&method=POST")["rows"] == [] and len(api("GET", "apps/one/logs/access?q=needle-1&method=GET")["rows"]) == 3
    api("GET", "apps/one/logs/access?from=1&to=4000000000"), api("GET", "apps/one/logs/access?from=-5&to=x")
    assert api("GET", "apps/one/logs/php?q=warning")["lines"][-1] == "PHP Warning: thing"
    sh("rm /var/log/runlocal/one/access.log.2.gz")


SMTP = """
import socket
s = socket.create_server(("127.0.0.1", 2525))
while True:
    c, _ = s.accept(); f = c.makefile("rwb", 0); f.write(b"220 x\\r\\n"); out = open("/tmp/mail", "a")
    while line := f.readline():
        out.write(line.decode()); out.flush(); word = line[:4].upper()
        if word == b"DATA":
            f.write(b"354 go\\r\\n")
            while (line := f.readline()) != b".\\r\\n": out.write(line.decode())
            out.flush()
        f.write(b"221 x\\r\\n" if word == b"QUIT" else b"250 x\\r\\n")
"""


def t_alerts():
    settings = {"email": "", "alert_url": "", "alert_cpu": 0, "alert_memory": 95, "alert_disk": 80}
    rejected("POST", "settings", {**settings, "alert_disk": 5})
    api("POST", "settings", settings)
    assert api("GET", "settings")["limits"] == {"cpu": 0, "memory": 95, "disk": 80}
    assert "Set up" in rejected("POST", "settings/test-alert", {})
    mail = {"host": "localhost", "port": 2525, "user": "", "from": "a@example.com", "to": "b@example.com, c@example.com"}
    assert "nothing was saved" in rejected("POST", "settings/mail", mail) and api("GET", "settings")["mail"] == {}
    subprocess.run(["docker", "exec", "-d", BOX, "python3", "-c", SMTP], check=True)
    time.sleep(1)
    rejected("POST", "settings/mail", {**mail, "to": "b@example.com\\r\\nBcc:x@example.com"})
    api("POST", "settings/mail", mail)
    api("POST", "settings/test-alert", {})
    sent = sh("cat /tmp/mail")
    assert "RCPT TO:<c@example.com>" in sent and "Subject: RunLocal alert on" in sent and "Test alert: it works." in sent, sent
    assert "password" not in api("GET", "settings")["mail"]
    api("POST", "settings/mail", {"host": ""})
    assert api("GET", "settings")["mail"] == {} and "secret-" not in sh("ls /var/lib/runlocal")
    sh("pkill -f [2]525; true")


def t_watching():
    sh("rm -f /tmp/mail /tmp/w*; systemctl start ssh nginx; ssh-keygen -q -t ed25519 -N '' -f /tmp/w1")
    subprocess.run(["docker", "exec", "-d", BOX, "python3", "-c", SMTP], check=True)
    time.sleep(1)
    api("POST", "settings/mail", {"host": "localhost", "port": 2525, "user": "", "from": "a@example.com", "to": "b@example.com"})
    key = sh("cat /tmp/w1.pub")
    api("POST", "ssh-access", {"user": "duo", "key": key, "temporary": True})
    line = next(u["keys"] for u in api("GET", "ssh-access")["users"] if u["user"] == "duo")[-1]
    assert line.startswith("expiry-time=") and line.endswith(key)
    enter = lambda command: f"ssh -i /tmp/w1 -o BatchMode=yes -o StrictHostKeyChecking=no -o LogLevel=ERROR duo@127.0.0.1 {command}"
    rejected("POST", "ssh/alerts", {"alert": True, "trusted": "nonsense"})
    api("POST", "ssh/alerts", {"alert": True, "trusted": "10.9.9.0/24"})
    subprocess.run(["docker", "exec", "-d", BOX, "bash", "-c", enter("sleep 8")], check=True)
    time.sleep(3)
    ssh = api("GET", "ssh")
    assert ssh["alert"] and [(s["user"], s["from"]) for s in ssh["sessions"]] == [("duo", "127.0.0.1")], ssh
    sh("sed -i 's/expiry-time=\"[0-9]*/expiry-time=\"202001010000/' /home/duo/.ssh/authorized_keys")
    assert sh(enter("id"), ok=False) == "" and not next(u["keys"] for u in api("GET", "ssh-access")["users"] if u["user"] == "duo")
    api("POST", "services/cron", {"action": "stop"})
    sh("systemctl kill -s KILL nginx")
    for _ in range(80):
        mail = sh("cat /tmp/mail")
        if "nginx had crashed" in mail and "SSH sign-in: duo from 127.0.0.1" in mail:
            break
        time.sleep(1)
    else:
        raise AssertionError(mail[-600:])
    states = {s["name"]: s["active"] for s in api("GET", "services")}
    assert states["nginx"] == "active" and states["cron"] == "inactive"
    api("POST", "services/cron", {"action": "start"})
    api("POST", "healing", {"on": False})
    assert api("GET", "healing") == {"on": False}
    api("POST", "healing", {"on": True})
    api("POST", "ssh/alerts", {"alert": False, "trusted": ""})
    api("POST", "settings/mail", {"host": ""})
    sh("pkill -f [2]525; true")


def t_uptime():
    """A site that stops working and comes back, a slow request and the visits, as the panel tells them."""
    def state(app="up"):
        return next(a["down"] for a in api("GET", "apps") if a["name"] == app)

    def wait(check, seconds):
        for _ in range(seconds):
            if check():
                return
            time.sleep(1)
        raise AssertionError((api("GET", "apps/up")["checked"], sh("cat /tmp/mail", ok=False)[-600:]))

    sh("rm -f /tmp/mail")
    subprocess.run(["docker", "exec", "-d", BOX, "python3", "-c", SMTP], check=True)
    time.sleep(1)
    api("POST", "settings/mail", {"host": "localhost", "port": 2525, "user": "", "from": "a@example.com", "to": "b@example.com"})
    api("POST", "apps", {"type": "php", "name": "up", "domains": "up.localhost www.up.localhost", "php": PHP})
    api("POST", "apps", {"type": "proxy", "name": "new-proxy", "domains": "new-proxy.localhost", "port": 39999})
    api("PATCH", "apps/up", {"www": "add", "slow_seconds": 1})
    rejected("PATCH", "apps/up", {"slow_seconds": 9999})
    assert "request_slowlog_timeout = 1s" in api("GET", "apps/up/config")["php"]
    write("up", "wait.php", "<?php function lazy() { sleep(3); } lazy();")
    write("up", "style.css", "a{}")
    for path in ("/wait.php?x=1", "/wait.php", "/style.css", "/nothing.php"):
        site("www.up.localhost", path)
    slow = api("GET", "apps/up/slow?hours=1")
    assert slow["total"] == 2 and [(p["count"], p["function"], p["place"], p["script"]) for p in slow["places"]] == [(2, "sleep()", "wait.php:1", "wait.php")], slow
    assert api("GET", "apps/one/slow")["places"] == []
    wait(lambda: api("GET", "apps/up")["checked"], 100)
    checked = api("GET", "apps/up")["checked"]
    assert checked["problem"] == "" and checked["ms"] < 5000, checked
    v = api("GET", "apps/up/visits?hours=1")   # without the visits of the panel itself
    assert {p["name"]: (p["requests"], p["errors"]) for p in v["pages"]} == {"/wait.php": (2, 0), "/nothing.php": (1, 1)}, v
    assert v["visitors"] == [{"name": "127.0.0.1", "requests": 4, "errors": 1}] and v["different"] == 1 and v["complete"], v
    assert {s["name"]: s["requests"] for s in v["statuses"]} == {"200": 3, "404": 1}, v

    write("up", "index.php", "<?php http_response_code(500);")
    # As if it had failed twice already, not to wait for minutes.
    hurry = "import sqlite3; c = sqlite3.connect('/var/lib/runlocal/runlocal.db'); c.execute('UPDATE app_uptime SET problem=?, fails=2 WHERE app_id=(SELECT id FROM apps WHERE name=?)', ('x', 'up')); c.commit()"
    sh(f"python3 -c {shlex.quote(hurry)}")
    wait(lambda: "up does not work: error 500 (www.up.localhost)" in sh("cat /tmp/mail"), 100)
    assert state() == "error 500" and "502, the program" in state("new-proxy")
    assert api("GET", "summary")["down"] >= 2
    assert "new-proxy does not work" not in sh("cat /tmp/mail"), "it never worked: it is still being set up"
    write("up", "index.php", "<?php echo 1;")
    wait(lambda: "up works again, after" in sh("cat /tmp/mail"), 100)
    assert state() == "" and sh("cat /tmp/mail").count("up does not work") == 1
    api("PATCH", "apps/new-proxy", {"uptime": False})
    assert state("new-proxy") == "" and api("GET", "apps/new-proxy")["checked"] is None
    for app in ("up", "new-proxy"):
        job_ok(api("DELETE", "apps/" + app, {"confirm": app}))
    api("POST", "settings/mail", {"host": ""})
    sh("pkill -f [2]525; true")


def t_checks():
    api("POST", "apps", {"type": "php", "name": "check", "domains": "check.localhost", "php": PHP})
    state = f"cat /etc/nginx/sites-enabled/* /etc/php/{PHP}/fpm/pool.d/* | md5sum; ls /etc/nginx /etc/runlocal; systemctl show nginx php{PHP}-fpm -p ActiveEnterTimestamp,ExecReload | md5sum"
    before, events = sh(state), len(api("GET", "events"))

    def check(**body):
        r = api("POST", "apps/check/check", body)
        return [(p["line"], p["text"]) for p in r["problems"]], [(w["line"], w["text"]) for w in r["warnings"]]

    # What does not pass the validation creates nothing, although root is the one who looks for that PHP.
    rejected("POST", "apps/check/check", {"php": "../../../../tmp/planted", "command": "true"})
    assert sh("ls -d /tmp/planted 2>/dev/null; true") == ""

    fine = ([], [])
    assert check(deploy_script="echo hi\nif true; then\n  touch /tmp/never\nfi") == fine
    assert check(deploy_script="echo hi\nfi")[0][0][0] == 2
    assert check(command="nonesuch --now") == ([], [(1, "nonesuch is not installed on this server.")])
    assert check(command="touch /tmp/never") == fine and sh("ls /tmp/never", ok=False) == ""
    def config(text, kind="location.main", **more):
        r = api("POST", "apps/check/nginx/check", {"configs": [{"name": "x", "type": kind, "text": text, **more}]})
        return [(p["line"], p["text"]) for p in r["problems"]], [(w["line"], w["text"]) for w in r["warnings"]]

    assert config("location = /ok { return 204; }") == fine and config("proxy_buffering off;", "location.root") == fine
    (line, text), = config("\n# one\nnonsense on;\n")[0]
    assert line == 3 and 'unknown directive "nonsense"' in text, text
    assert config("location /x {")[0][0][0] == 1 and config("charset utf-8;\n}")[0][0][0] == 2
    assert config("location /x { add_header A b; }")[1][0][0] == 1
    assert config("gzip off;", "location.http")[0] and config("server_name two.localhost;")[0] and config("location / { }")[0] and config("return 204;", "nope")[0]
    assert config("return 204;", name="../x")[0] and config("fastcgi_buffering offf;", "location.proxy")[0][0][0] == 1
    assert check(headers="X-A: b") == fine and "Header" in check(headers="nope")[0][0][1]
    assert check(php_ini="date.timezone = Europe/Madrid") == fine
    assert "time zone" in check(php_ini="date.timezone = Mars/Base")[0][0][1]
    assert check(file="a.php", text="<?php\n\necho 'x'\necho 1;")[0][0][0] == 4 and check(file="a.php", text="<?php system('touch /tmp/never');") == fine
    assert check(file="a.json", text='{"a": 1,\n}')[0][0][0] == 2 and check(file="a.sh", text="(")[0] and check(file="a.txt", text="(") == fine
    assert sh(state) == before and len(api("GET", "events")) == events and sh("ls /tmp/never", ok=False) == ""
    rejected("POST", "apps/check/crons", {"schedule": "* * * * *", "command": "echo 'x"})
    rejected("POST", "apps/check/workers", {"command": "echo $(", "procs": 1})
    assert all(c["error"] is None for c in api("GET", "checks")), api("GET", "checks")
    sh("echo 'broken on;' > /etc/nginx/conf.d/x.conf")
    broken = {c["name"]: c["error"] for c in api("GET", "checks")}
    sh("rm /etc/nginx/conf.d/x.conf")
    assert "broken" in broken["nginx"] and broken[f"php{PHP}-fpm"] is None
    job_ok(api("DELETE", "apps/check", {"confirm": "check", "backup": False}))


def t_nginx_templates():
    """Every template on every type of app it is offered for, applied for real and without warnings."""
    for app, more in (("php", {"php": PHP}), ("static", {}), ("proxy", {"port": 3999})):
        api("POST", "apps", {"type": app, "name": f"tpl-{app}", "domains": f"tpl-{app}.localhost", **more})
        site_conf = f"cat /etc/nginx/sites-enabled/runlocal-tpl-{app}.conf"
        app, before = f"tpl-{app}", sh(site_conf)
        templates = api("GET", f"apps/{app}/nginx")["templates"]
        assert len(templates) > 25
        for t in templates:
            r = api_now("POST", f"apps/{app}/nginx/check", {"configs": t["configs"]})
            assert r == {"problems": [], "warnings": []}, (app, t["title"], r)
            api_now("POST", f"apps/{app}/nginx", {"configs": t["configs"]})
            while left := api_now("GET", f"apps/{app}/nginx")["configs"]:
                for c in left:  # some need others, and those go first
                    raw("DELETE", f"/api/apps/{app}/nginx/{c['id']}")
        assert sh(site_conf) == before
        job_ok(api("DELETE", f"apps/{app}", {"confirm": app, "backup": False}))


def t_nginx_configs():
    for kind, more in (("php", {"php": PHP}), ("static", {}), ("proxy", {"port": 3999})):
        api("POST", "apps", {"type": kind, "name": f"ng-{kind}", "domains": f"ng-{kind}.localhost www.ng-{kind}.localhost", **more})
    php, static, proxy = "ng-php", "ng-static", "ng-proxy"
    site_conf = lambda app: sh(f"cat /etc/nginx/sites-enabled/runlocal-{app}.conf")
    ids = lambda app: {c["type"] + "." + c["name"]: c["id"] for c in api("GET", f"apps/{app}/nginx")["configs"]}

    def headers(app, path="/", extra=""):
        out = sh(f"curl -s -D - -o /dev/null {extra} --resolve {app}.localhost:80:127.0.0.1 'http://{app}.localhost{path}'").lower()
        return out

    def clear(app):
        for _ in range(3):  # some need others, and those go first
            for i in ids(app).values():
                raw("DELETE", f"/api/apps/{app}/nginx/{i}")
        assert ids(app) == {}
        time.sleep(0.4)

    def use(app, title, change=lambda text: text):
        clear(app)
        t = next(t for t in api("GET", f"apps/{app}/nginx")["templates"] if t["title"] == title)
        nginx(app, *[(c["type"], c["name"], change(c["text"])) for c in t["configs"]])

    # Types: the place of each one, headers that survive and what replaces the panel's own.
    write(static, "index.html", "HOME"), write(static, "a.css", "css")
    nginx(static, ("location.root", "r", "try_files $uri /index.html;\nadd_header X-Root 1;"), ("location.static", "s", "expires 1d;"), ("headers", "h", "add_header X-Frame-Options DENY always;"))
    home, css = headers(static, "/any/route"), headers(static, "/a.css")
    assert "200 ok" in home and "x-root: 1" in home and "x-frame-options: deny" in home and "sameorigin" not in home and "nosniff" in home, home
    assert "max-age=86400" in css and "x-root" not in css and "nosniff" in css and "x-frame-options: deny" in css, css
    api("PATCH", f"apps/{static}/nginx/{ids(static)['location.root.r']}", {"enabled": False})
    assert "404" in headers(static, "/any/route") and "X-Root" not in site_conf(static)
    # Nothing changes when nginx says no, and the error says where.
    before, configs = site_conf(static), api("GET", f"apps/{static}/nginx")["configs"]
    err = rejected("POST", f"apps/{static}/nginx", {"configs": [{"name": "good", "type": "location.main", "text": "location = /g { return 204; }"}, {"name": "bad", "type": "location.static", "text": "\nexpires never;"}]})
    assert "location.static.bad, line 2" in err, err
    assert "already" in rejected("POST", f"apps/{static}/nginx", {"configs": [{"name": "h", "type": "headers", "text": "add_header A b;"}]})
    assert "location.static.s" in rejected("PATCH", f"apps/{static}/nginx/{ids(static)['location.static.s']}", {"text": "}\nserver { listen 80; "})
    assert site_conf(static) == before and api("GET", f"apps/{static}/nginx")["configs"] == configs
    api("PATCH", f"apps/{static}", {"maintenance": True})
    assert "location.main.x, line 1" in rejected("POST", f"apps/{static}/nginx", {"configs": [{"name": "x", "type": "location.main", "text": "nonsense on;"}]})
    api("PATCH", f"apps/{static}", {"maintenance": False})
    # Names that all the sites share.
    zone = lambda v: {"configs": [{"name": "z", "type": "location.http", "text": "map $uri %s { default 1; }" % v}]}
    api("POST", f"apps/{static}/nginx", zone("$shared_name"))
    assert "already exists in the web app ng-static" in rejected("POST", f"apps/{php}/nginx", zone("$shared_name"))
    clear(static)

    # What the templates promise.
    code = lambda app, path, extra="": site(f"{app}.localhost", path, extra).rsplit("\n", 1)[-1]
    write(php, "index.php", "<?php echo 'INDEX ', $_SERVER['REQUEST_URI'];")
    for path in ("wp-login.php", "xmlrpc.php", "wp-content/uploads/x.php", "wp-includes/x.php", "wp-config.php", "wp-admin/index.php", "wp-admin/admin-ajax.php", "wp-includes/a.css", "other.php", "admin.php", "static.php", "get.php", "media/customer/a.jpg", "img/p/1/2/12-home.jpg", "a.jpg", "a.woff2", "dump.sql"):
        folder = path.rpartition("/")[0]
        sh(f"runuser -u runlocal -- bash -c 'cd ~/webapps/{php}; mkdir -p ./{folder}; echo \"<?php echo \\\"RAN {path} \\\", json_encode(\\$_GET);\" > ./{path}'")
    ran = lambda path, extra="": site(f"{php}.localhost", path, extra)
    assert "RAN xmlrpc.php" in ran("/xmlrpc.php")
    use(php, "Block xmlrpc.php")
    assert code(php, "/xmlrpc.php") == "403" and "RAN wp-login" in ran("/wp-login.php")
    use(php, "Block direct PHP execution")
    assert code(php, "/wp-includes/x.php") == code(php, "/wp-content/uploads/x.php") == "403" and code(php, "/wp-includes/a.css") == "200"
    use(php, "Hide the user names")
    signed = "-H 'Cookie: wordpress_logged_in_a=b'"
    assert [code(php, p) for p in ("/?author=1", "/?a=1&author=2", "/wp-json/wp/v2/users", "/?rest_route=/wp/v2/users", "/wp-json/wp/v2/posts", "/?authors=1", "/wp-admin/index.php?author=1")] == ["403"] * 4 + ["200"] * 3
    assert code(php, "/wp-json/wp/v2/users", signed) == "200"
    use(php, "Block sensitive files")
    assert code(php, "/dump.sql") == "403" and code(php, "/a.jpg") == "200"
    use(php, "Sign-in only from your addresses")
    assert [code(php, p) for p in ("/wp-login.php", "/wp-admin/", "/wp-admin/admin-ajax.php", "/")] == ["403", "403", "200", "200"]
    use(php, "Sign-in only from your addresses", lambda x: x.replace("203.0.113.10", "127.0.0.1"))
    assert code(php, "/wp-login.php") == "200"
    use(php, "Multisite in subfolders")
    assert "RAN wp-login.php" in ran("/two/wp-login.php") and "<?php" in ran("/two/wp-includes/a.css") and "INDEX /two/page" in ran("/two/page") and code(php, "/two/wp-admin") == "301"
    use(php, "Protect the paid downloads")
    assert code(php, "/wp-content/uploads/woocommerce_uploads/x.php") == "404"
    api("PATCH", f"apps/{php}", {"cache_minutes": 5})
    use(php, "Never cache the cart")
    assert "cache: miss" in headers(php, "/shop") and "cache: hit" in headers(php, "/shop") and "bypass" in headers(php, "/shop?add-to-cart=3") and "bypass" in headers(php, "/es/cart/") and "bypass" in headers(php, "/shop", "-H 'Cookie: woocommerce_items_in_cart=1'")
    clear(php)
    nginx(php, ("location.proxy", "own", "add_header X-Php 1;\nfastcgi_read_timeout 90s;"))
    assert all(x in headers(php, "/shop") for x in ("x-php: 1", "nosniff", "x-runlocal-cache"))
    api("PATCH", f"apps/{php}", {"cache_minutes": 0})
    use(php, "Browsers keep static files")
    assert "max-age=2592000" in headers(php, "/a.jpg") and "nosniff" in headers(php, "/a.jpg") and "INDEX" in ran("/missing.jpg")
    use(php, "Compress more types of files")
    write(php, "big.css", "a{b:c}" * 1000)
    assert "content-encoding: gzip" in headers(php, "/big.css", "--compressed")
    use(php, "Fonts that other sites can load")
    assert "access-control-allow-origin: *" in headers(php, "/a.woff2") and "access-control" not in headers(php, "/a.jpg") and "nosniff" in headers(php, "/a.woff2")
    use(php, "API that another site can call (CORS)")
    ours, theirs = "-H 'Origin: https://app.example.com'", "-H 'Origin: https://evil.example'"
    assert "access-control-allow-origin: https://app.example.com" in headers(php, "/api/x", ours) and "access-control" not in headers(php, "/api/x", theirs) + headers(php, "/x", ours)
    preflight = headers(php, "/api/x", ours + " -X OPTIONS")
    assert " 204 " in preflight and "access-control-allow-methods: get, post" in preflight and " 200 " in headers(php, "/api/x", theirs + " -X OPTIONS")
    use(php, "More security headers")
    assert all(x in headers(php) for x in ("permissions-policy", "nosniff", "sameorigin"))
    location = lambda app, path, extra="": next((l.split(": ", 1)[1].strip() for l in headers(app, path, extra).splitlines() if l.startswith("location: ")), None)
    use(php, "Add the final slash")
    assert location(php, "/about?a=1") == "http://ng-php.localhost/about/?a=1" and "x-evil" not in headers(php, "/a%0d%0aX-Evil:b").replace("%0d%0ax-evil", "") and [location(php, p) for p in ("/about/", "/a.jpg", "/wp-json/x", "/")] == [None] * 4
    use(php, "Remove the final slash")
    assert location(php, "/about/") == "http://ng-php.localhost/about" and location(php, "/wp-admin/") is None and location(php, "/") is None
    use(php, "A whole folder")
    assert location(php, "/old-folder/a%20b?x=1") == "http://ng-php.localhost/new-folder/a%20b?x=1"
    use(php, "A list of pages")
    assert location(php, "/old-shop") == "https://shop.example.com/" and location(php, "/x") is None
    use(static, "From without www to www")
    assert location(static, "/a?b=1") == "http://www.ng-static.localhost/a?b=1"
    use(php, "Laravel")
    assert code(php, "/other.php") == "403" and "INDEX /x" in ran("/x")
    use(php, "Symfony")
    assert location(php, "/index.php/x") == "http://ng-php.localhost/x" and code(php, "/other.php") == "403"
    use(php, "Joomla")
    assert "INDEX" not in ran("/api/v1") and "INDEX" in ran("/v1")
    use(php, "Magento 2")
    assert 'RAN static.php {"resource":"frontend\\/a.css"}' in ran("/static/version123/frontend/a.css") and "RAN get.php" in ran("/media/b.jpg") and code(php, "/media/customer/a.jpg") == code(php, "/other.php") == "403"
    use(php, "PrestaShop")
    assert "RAN img/p/1/2/12-home.jpg" in ran("/12-home/a-shirt.jpg").replace('<?php echo "', "")
    use(php, "Do not let other sites use your images")
    assert code(php, "/a.jpg", "-e https://evil.example/") == "403" and code(php, "/a.jpg", "-e http://ng-php.localhost/x") == code(php, "/a.jpg") == "200"
    use(static, "Front end with its own routes (SPA)")
    assert site("ng-static.localhost", "/users/3").startswith("HOME")
    use(static, "Block addresses", lambda x: x + "deny 127.0.0.1;\n")
    assert code(static, "/") == "403"
    use(php, "Limit the requests of each address")
    many = lambda path, extra="": sh(f"for i in $(seq 60); do curl -s -o /dev/null -w '%{{http_code}}\\n' {extra} --resolve ng-php.localhost:80:127.0.0.1 http://ng-php.localhost{path} & done | sort | uniq -c")
    assert "429" in many("/") and "429" not in many("/a.jpg")
    time.sleep(1)
    assert "limit_req zone=runlocal_login" in site_conf(php)
    use(php, "Maintenance for everyone but you")
    assert ran("/").startswith("<!doctype html>") and code(php, "/") == "503" and code(php, "/.runlocal/hook/x") == "404"
    use(php, "Maintenance for everyone but you", lambda x: x.replace("203.0.113.10", "127.0.0.1"))
    assert "INDEX" in ran("/")

    # The proxy keeps its own headers, except the ones that are replaced.
    sh("cat > /tmp/echo.py <<'E'\nimport http.server\nclass H(http.server.BaseHTTPRequestHandler):\n    def do_GET(s):\n        s.send_response(200); s.end_headers(); s.wfile.write((s.path + ' ' + str(dict(s.headers))).encode())\nhttp.server.HTTPServer(('127.0.0.1', 3999), H).serve_forever()\nE\nsetsid python3 /tmp/echo.py > /dev/null 2>&1 & sleep 1")
    nginx(proxy, ("location.proxy", "own", "proxy_set_header X-Real-IP mine;\nproxy_read_timeout 90s;"), ("location.static", "s", "expires 1d;"))
    got = site("ng-proxy.localhost", "/x")
    assert "'X-Real-IP': 'mine'" in got and "'Host': 'ng-proxy.localhost'" in got, got
    assert "'X-Real-IP': 'mine'" in site("ng-proxy.localhost", "/a.css") and "max-age=86400" in headers(proxy, "/a.css")
    use(proxy, "Next.js: static files from the disk")
    sh("runuser -u runlocal -- bash -c 'cd ~/webapps/ng-proxy; mkdir -p .next/static; echo CHUNK > .next/static/a.js'")
    assert site("ng-proxy.localhost", "/_next/static/a.js").startswith("CHUNK") and "max-age=315360000" in headers(proxy, "/_next/static/a.js")
    use(static, "Send a folder to a local port", lambda x: x.replace(":3000", ":3999"))
    assert site("ng-static.localhost", "/service/a").startswith("/a ")
    sh("pkill -f /tmp/ech[o].py")

    # A clone takes them along, with its own names.
    use(php, "Limit the requests of each address")
    job_ok(api("POST", f"apps/{php}/clone", {"name": "ng-copy", "domains": "ng-copy.localhost"}))
    assert len(ids("ng-copy")) == 2 and "ng_copy_visitors" in site_conf("ng-copy") and "ng_php" not in site_conf("ng-copy")
    clear("ng-copy"), clear(php)
    nginx(php, ("location.http", "own", "upstream fixed { server 127.0.0.1:3000; }"))
    j = job_ok(api("POST", f"apps/{php}/clone", {"name": "ng-clash", "domains": "ng-clash.localhost"}))
    assert "turned off" in j["log"] and "upstream" not in site_conf("ng-clash")

    # Templates of the server.
    api("POST", "nginx-templates", {"name": "Mine", "type": "headers", "text": "add_header A b;"})
    api("POST", "nginx-templates", {"name": "Mine", "type": "location.main", "text": "return 204;"})
    mine, = api("GET", f"apps/{php}/nginx")["saved"]
    assert (mine["type"], mine["text"]) == ("location.main", "return 204;")
    rejected("POST", "nginx-templates", {"name": "Mine", "type": "nope", "text": "return 204;"})
    api("DELETE", f"nginx-templates/{mine['id']}")

    # The single text of older versions becomes a config, once.
    sh("""python3 -c "import sqlite3; c = sqlite3.connect('/var/lib/runlocal/runlocal.db'); c.execute(\\"UPDATE apps SET nginx_extra='location = /old { return 200 older; }' WHERE name='ng-static'\\"); c.commit()" """)
    clear(static)
    sh("runlocal sync && runlocal sync")
    assert ids(static).keys() == {"location.main-before.custom"} and site("ng-static.localhost", "/old").startswith("older")
    for app in (php, static, proxy, "ng-copy", "ng-clash"):
        job_ok(api("DELETE", f"apps/{app}", {"confirm": app, "backup": False}))


def t_php_settings():
    api("POST", "apps", {"type": "php", "name": "hard", "domains": "hard.localhost", "php": PHP})
    write("hard", "probe.php", """<?php
    foreach (['disable_functions', 'open_basedir', 'allow_url_fopen', 'allow_url_include', 'expose_php', 'cgi.fix_pathinfo'] as $k) @ini_set($k, $k === 'expose_php' ? '1' : ($_GET['set'] ?? ''));
    foreach (explode(',', 'disable_functions,display_errors,session.cookie_httponly,session.use_strict_mode,allow_url_include,allow_url_fopen,expose_php,cgi.fix_pathinfo,date.timezone,max_input_vars,max_input_time,session.gc_maxlifetime,short_open_tag,post_max_size,upload_max_filesize,open_basedir') as $k) $out[$k] = ini_get($k);
    session_start();
    foreach (explode(',', $_GET['f']) as $f) $out['f'][$f] = function_exists($f);
    $out['passwd'] = @file_get_contents('/etc/passwd') !== false;
    echo json_encode($out);""")
    # What code can leave in its own folder does not undo anything either.
    write("hard", ".user.ini", "disable_functions=\nopen_basedir=\nallow_url_include=1\ncgi.fix_pathinfo=1\nexpose_php=1\n")
    usual = api("GET", "apps/hard")["disable_functions_default"]
    needed = "fpassthru,set_time_limit,ignore_user_abort,tmpfile,mail,putenv,fsockopen,stream_socket_client,opcache_reset,curl_exec,getmypid,posix_getuid"

    def probe(more="", extra=""):
        out = site("hard.localhost", f"/probe.php?f={usual},{needed}{more}", extra)
        return json.loads(out[out.index("{"):out.rindex("}") + 1]), out

    r, out = probe(extra="-i -H 'Cookie: PHPSESSID=chosenbytheattacker'")
    assert api("GET", "apps/hard")["disable_functions"] == usual == r["disable_functions"]
    assert not any(r["f"][f] for f in usual.split(",")) and all(r["f"][f] for f in needed.split(",")), r["f"]
    assert [r[k] or "0" for k in ("display_errors", "session.cookie_httponly", "session.use_strict_mode", "allow_url_include", "expose_php", "cgi.fix_pathinfo", "short_open_tag")] == ["0", "1", "1", "0", "0", "0", "0"], r
    assert (r["date.timezone"], r["max_input_vars"], r["max_input_time"], r["session.gc_maxlifetime"], r["allow_url_fopen"], r["post_max_size"]) == ("UTC", "1000", "60", "1440", "1", "64M"), r
    assert "x-powered-by" not in out.lower() and "httponly" in out.lower() and "PHPSESSID=" in out and "PHPSESSID=chosen" not in out and not r["passwd"] and r["open_basedir"].startswith("/home/")
    # Turning it off holds even if the code tries to turn it on.
    api("PATCH", "apps/hard", {"disable_functions": "Exec, system\nexec", "php_ini": "allow_url_fopen = off\nmax_input_vars = 5\nmax_input_vars = 2000", "upload_mb": 20, "post_mb": 30})
    r, _ = probe("&set=1")
    assert r["disable_functions"] == "exec,system" and r["f"]["shell_exec"] and not r["allow_url_fopen"] and r["max_input_vars"] == "2000" and (r["post_max_size"], r["upload_max_filesize"]) == ("30M", "20M"), r
    assert "client_max_body_size 30m" in api("GET", "apps/hard/config")["nginx"]
    assert "separated by commas" in rejected("PATCH", "apps/hard", {"disable_functions": "exec\nphp_admin_value[open_basedir] = /"})
    assert "at least as big" in rejected("PATCH", "apps/hard", {"post_mb": 10})
    assert "Process manager" in rejected("PATCH", "apps/hard", {"php_pm": "dynamic", "max_children": 5, "pm_max_spare": 9})
    assert api("POST", "apps/hard/check", {"disable_functions": "a-b"})["problems"]
    api("PATCH", "apps/hard", {"php_pm": "dynamic", "max_children": 6, "pm_start": 3, "pm_min_spare": 2, "pm_max_spare": 4})
    assert "pm.start_servers = 3\npm.min_spare_servers = 2\npm.max_spare_servers = 4" in api("GET", "apps/hard/config")["php"] and probe()[0]
    # The command line keeps everything: deployments, cron and workers.
    assert sh("setpriv --reuid runlocal --regid runlocal --clear-groups php -r 'echo exec(\"id -un\");'") == "runlocal"
    # Updating a server from before the list existed: "block dangerous functions" on, and off in another app.
    api("POST", "apps", {"type": "php", "name": "soft", "domains": "soft.localhost", "php": PHP})
    sh("""systemctl stop runlocal; php -r '$d = new SQLite3("/var/lib/runlocal/runlocal.db"); $d->exec("ALTER TABLE apps DROP COLUMN disable_functions"); $d->exec("UPDATE apps SET harden_php = name <> \\"soft\\"");'
        runlocal sync; systemctl start runlocal""")
    for _ in range(50):
        time.sleep(0.2)
        try:
            after = [api("GET", "apps/" + n)["disable_functions"] for n in ("hard", "soft")]
            break
        except (RuntimeError, ValueError, OSError):
            pass
    assert after == [usual, ""] and "disable_functions" not in api("GET", "apps/soft/config")["php"] and probe()[0]["disable_functions"] == usual
    for name in ("hard", "soft"):
        job_ok(api("DELETE", f"apps/{name}", {"confirm": name, "backup": False}))


def t_php_versions():
    versions = {v["version"]: v for v in api("GET", "php")}
    other = "8.0"
    assert versions[PHP]["installed"] and versions[PHP]["default"] and versions[PHP]["apps"] and not versions[other]["installed"] and versions["7.4"]["end"] == "2022-11-28"
    assert "is used by" in rejected("DELETE", "php/" + PHP) and "not installed" in rejected("DELETE", "php/" + other)
    for bad in ("9.9", "8.4; id", "8.4-dev", "", "../8.3"):
        assert "Available versions" in rejected("POST", "php", {"version": bad})
    rejected("POST", "php/cli", {"version": other})
    api("POST", "php/cli", {"version": PHP})


def t_redis_needs_the_console():
    assert "runlocal install redis" in rejected("PATCH", "apps/one", {"redis": True})


def t_hostile_app():
    """What a hacked app could try against the others, the panel or its own backups."""
    # its folder replaced by a link to someone else's: the backup must not contain it
    api("POST", "system-users", {"name": "mallory"})
    api("POST", "apps", {"type": "php", "name": "evil", "domains": "evil.localhost", "php": PHP, "owner": "mallory"})
    sh("cd /home/mallory/webapps; mv evil x; runuser -u mallory -- ln -s /var/lib/runlocal evil")
    assert job(api("POST", "apps/evil/backups", {}))["status"] == "error"
    assert api("GET", "apps/evil/backups") == []
    sh("cd /home/mallory/webapps; rm evil; mv x evil")
    # OPcache is shared between apps: it must not hand over another app's code
    write("one", "secret.php", "<?php define('PW', 'hunter2');")
    write("evil", "index.php", "<?php @include '/home/runlocal/webapps/one/secret.php'; echo defined('PW') ? 'LEAK' : 'safe';")
    sh("curl -s --resolve one.localhost:80:127.0.0.1 http://one.localhost/secret.php; sleep 2.1; curl -s --resolve one.localhost:80:127.0.0.1 http://one.localhost/secret.php")
    assert site("evil.localhost").startswith("safe"), site("evil.localhost")
    # endless or blocking files where the panel reads keys
    sh("cd /home/mallory; mkdir -p .ssh; ln -sf /dev/zero .ssh/authorized_keys; ln -s /dev/zero webapps/evil/zero; cd .runlocal/evil/.ssh; mv id_ed25519.pub k; ln -s /dev/zero id_ed25519.pub")
    start = time.time()
    api("GET", "apps/evil")
    rejected("POST", "apps/evil/files/read", {"path": "zero"})
    assert time.time() - start < 10
    sh("cd /home/mallory; rm .ssh/authorized_keys; cd .runlocal/evil/.ssh; mv k id_ed25519.pub")
    # a request line with a full URL can carry any Host
    write("one", "host.php", "<?php echo $_SERVER['HTTP_HOST'];")
    out = sh("printf 'GET http://one.localhost/host.php HTTP/1.1\\r\\nHost: attacker.example\\r\\nConnection: close\\r\\n\\r\\n' | timeout 5 bash -c 'exec 3<>/dev/tcp/127.0.0.1/80; cat >&3; cat <&3'")
    assert "one.localhost" in out and "attacker" not in out, out
    assert sh("curl -s -H 'Host: one.localhost:8080' http://127.0.0.1/host.php") == "one.localhost:8080"
    assert sh("stat -c '%a %U' /var/log/runlocal/waf.log") == "600 root"
    # deleting it must not follow its links: the folder on the way now leads to the apps of someone else
    sh("cd /home/mallory; rm -rf webapps; runuser -u mallory -- ln -s /home/runlocal/webapps webapps; mkdir /home/runlocal/webapps/evil; echo mine > /home/runlocal/webapps/evil/x")
    assert "is a link to another place" in job(api("DELETE", "apps/evil", {"confirm": "evil", "backup": False}))["log"]
    assert sh("cat /home/runlocal/webapps/evil/x; rm -r /home/runlocal/webapps/evil") == "mine"
    sh("rm /home/mallory/webapps")
    job_ok(api("DELETE", "apps/evil", {"confirm": "evil", "backup": False}))
    rejected("DELETE", "system-users/mallory", {"confirm": "x"})
    api("DELETE", "system-users/mallory", {"confirm": "mallory"})
    assert sh("getent passwd mallory; ls -d /home/mallory 2>/dev/null; true") == ""


def t_same_user():
    """Apps that share a system user: whatever is done to one leaves the others alone."""
    for name in ("share", "share-b"):
        api("POST", "apps", {"type": "php", "name": name, "domains": name + ".localhost", "php": PHP})
    sh("mkdir /home/runlocal/webapps/site")
    assert "already something" in rejected("POST", "apps", {"type": "static", "name": "site", "domains": "s.localhost"})
    sh("rmdir /home/runlocal/webapps/site")
    # PHP keeps each one in its folder, even when the name of one starts like the other
    write("share-b", "secret.txt", "b")
    write("share", "index.php", "<?php echo @file_get_contents('/home/runlocal/webapps/share-b/secret.txt') ?: 'closed'; file_put_contents(sys_get_temp_dir().'/x', 1); session_start(); echo session_id() ? 'ok' : '';")
    assert site("share.localhost").startswith("closedok"), site("share.localhost")
    rejected("POST", "apps/share/files/read", {"path": "../share-b/secret.txt"})
    sh("runuser -u runlocal -- crontab - <<< '0 0 1 1 * true'")
    api("POST", "ssh-access", {"user": "runlocal", "key": sh("cat /home/runlocal/.runlocal/share/.ssh/id_ed25519.pub"), "name": "robot"})
    api("POST", "apps/share-b/crons", {"schedule": "0 1 * * *", "command": "id"})
    for name in ("share", "share-b"):
        api("POST", f"apps/{name}/workers", {"command": "sleep 1000", "procs": 1})
    # started by hand in each folder: only the one of the deleted app ends
    for name in ("share", "share-b"):
        subprocess.run(["docker", "exec", "-d", "-u", "runlocal", "-w", f"/home/runlocal/webapps/{name}", BOX, "sleep", "7" + str(len(name))], check=True)
    assert api("GET", "apps/share")["same_user"].count("share-b") == 1
    rejected("DELETE", "system-users/runlocal", {"confirm": "runlocal"})
    assert "still has web apps" in rejected("DELETE", "system-users/duo", {"confirm": "duo"})
    # a developer of one reaches the other, and the panel says so
    api("POST", "users", {"name": "dev", "role": "developer", "password": "a-long-password", "apps": ["share"]})
    line = next(r for r in api("GET", "security") if r["to"] == "#/system-users")
    assert not line["ok"] and "share-b" in line["text"], line
    api("DELETE", "users/" + str(next(u["id"] for u in api("GET", "users") if u["name"] == "dev")))
    assert next(r for r in api("GET", "security") if r["to"] == "#/system-users")["ok"]
    job_ok(api("DELETE", "apps/share", {"confirm": "share", "backup": False}))
    assert sh("ls -d /home/runlocal/webapps/share /home/runlocal/.runlocal/share /var/log/runlocal/share 2>/dev/null; true") == ""
    assert sh("ps -eo args | grep -c '^sleep 75$' || true") == "0" and sh("ps -eo args | grep -c '^sleep 77$'") == "1"
    assert api("GET", "apps/share-b")["workers"][0]["running"] == 1 and "cron-" in sh("cat /etc/cron.d/runlocal-share-b")
    assert "0 0 1 1" in sh("crontab -u runlocal -l; crontab -u runlocal -r") and "robot" in sh("cat /home/runlocal/.ssh/authorized_keys")
    assert "runlocal-placeholder" in site("share-b.localhost") and "runlocal20" in site("one.localhost") and sh("cat /home/runlocal/webapps/share-b/secret.txt") == "b"
    job_ok(api("DELETE", "apps/share-b", {"confirm": "share-b", "backup": False}))


def t_older_versions():
    """An app as older versions left it: with a user of its own, in /home/<name>/app."""
    sh("""systemctl stop runlocal; python3 - <<'P'
import sqlite3
c = sqlite3.connect("/var/lib/runlocal/runlocal.db")
c.execute("INSERT INTO apps (name,uid,type,domains,php,hook_token) VALUES ('old',29000,'php','older.localhost','PHP','tok')")
c.commit()
P
systemctl start runlocal""".replace("'PHP'", f"'{PHP}'"))
    for _ in range(40):
        if raw("GET", "/api/me")[0] == 200: break
        time.sleep(0.5)
    write_old = lambda path, text: write("old", "app/" + path, text)
    write_old("index.php", "<?php file_put_contents('../kept', 'x'); echo getenv('HOME'), posix_getuid();")
    assert "29000" in site("older.localhost"), site("older.localhost")
    assert sh("stat -c '%U %n' /home/old/app/index.php /home/old/kept; test ! -e /home/old/.runlocal").split() == ["old", "/home/old/app/index.php", "old", "/home/old/kept"]
    a = api("GET", "apps/old")
    assert a["own_user"] and a["path"] == "/home/old/app" and a["deploy_key"] == sh("cat /home/old/.ssh/id_ed25519.pub")
    assert "app" in [f["name"] for f in api("POST", "apps/old/files/list", {"path": "."})]
    rejected("POST", "apps", {"type": "static", "name": "guest", "domains": "g.localhost", "owner": "old"})
    rejected("DELETE", "system-users/old", {"confirm": "old"})
    api("POST", "apps/old/crons", {"schedule": "0 1 * * *", "command": "id"})
    assert " old " in sh("cat /etc/cron.d/runlocal-old")
    sh("cat /home/old/.ssh/id_ed25519.pub >> /home/git/.ssh/authorized_keys")
    job_ok(api("POST", "apps/old/backups", {}))
    write_old("index.php", "broken")
    job_ok(api("POST", "apps/old/backups/" + api("GET", "apps/old/backups")[0]["name"], {}))
    assert "29000" in site("older.localhost")
    # a clone of it goes where the new ones do
    job_ok(api("POST", "apps/old/clone", {"name": "old-copy", "domains": "copy.localhost"}))
    assert api("GET", "apps/old-copy")["owner"] == "runlocal" and "29000" not in site("copy.localhost")
    job_ok(api("DELETE", "apps/old-copy", {"confirm": "old-copy", "backup": False}))
    api("PATCH", "apps/old", {"repo": "ssh://git@localhost/home/git/site.git", "atomic": True, "shared": "data.txt"})
    job_ok(api("POST", "apps/old/deploy", {}))
    assert sh("readlink -f /home/old/app").startswith("/home/old/releases/") and site("older.localhost").startswith("v")
    job_ok(api("DELETE", "apps/old", {"confirm": "old", "backup": False}))
    assert sh("getent passwd old; ls -d /home/old 2>/dev/null; true") == ""


def t_accidents():
    # an app called "panel" must not get in the way of the nightly backups
    api("POST", "apps", {"type": "static", "name": "panel", "domains": "panel.localhost"})
    assert "backup-all" in sh("cat /etc/cron.d/*")
    # first zero-downtime deployment keeps what was there, even with the placeholder inside
    write("panel", "precious.txt", "do not lose me")
    sh("mkdir -p /home/git/.ssh; cat /home/runlocal/.runlocal/panel/.ssh/id_ed25519.pub >> /home/git/.ssh/authorized_keys")
    api("PATCH", "apps/panel", {"repo": "ssh://git@localhost/home/git/site.git", "atomic": True})
    job_ok(api("POST", "apps/panel/deploy", {}))
    assert sh("cat /home/runlocal/.runlocal/panel/releases/0-original/precious.txt") == "do not lose me"
    # restoring works even if the folder is gone
    job_ok(api("POST", "apps/panel/backups", {}))
    sh("rm -rf /home/runlocal/webapps/panel")
    job_ok(api("POST", "apps/panel/backups/" + api("GET", "apps/panel/backups")[0]["name"], {}))
    assert sh("ls /home/runlocal/webapps/panel/README")
    job_ok(api("DELETE", "apps/panel", {"confirm": "panel", "backup": False}))
    # a proxy clone needs its own port
    api("POST", "apps", {"type": "proxy", "name": "node", "domains": "node.localhost", "port": 3000})
    rejected("POST", "apps/node/clone", {"name": "node2", "domains": "node2.localhost", "port": 3000})
    job_ok(api("DELETE", "apps/node", {"confirm": "node", "backup": False}))


def t_security():
    # A new server starts closed
    assert api("GET", "firewall")["active"] and sh("ufw status | grep -c ALLOW") != "0"
    assert sh("fail2ban-client get sshd bantime") == "3600" and sh("fail2ban-client get runlocal bantime.increment") == "True"
    review = {r["to"]: r["ok"] for r in api("GET", "security")}
    assert review["#/security/firewall"] is True and review["#/settings/access"] is False
    api("POST", "firewall", {"active": False})
    sh("runlocal setup")  # an update respects the choice
    for _ in range(30):  # it restarts the panel
        try:
            state = api("GET", "firewall")
            break
        except OSError:
            time.sleep(0.5)
    assert state["active"] is False
    subprocess.run(["docker", "exec", "-d", BOX, "timeout", "20", "python3", "-m", "http.server", "3999"], check=True)
    time.sleep(1)
    review = api("GET", "security")
    texts = " ".join(r["text"] for r in review)
    assert [r["urgent"] for r in review] == sorted((r["urgent"] for r in review), reverse=True) and review[0]["urgent"], review
    assert {r["app"] for r in review if r.get("what") == "No automatic backups."} >= {"two"}, review
    assert "firewall is off" in texts and "Port 3999" in texts and not any(p in texts for p in ("3306", "33060", "5432")), texts
    # Guessing passwords on an app; the rest of the site is not limited
    codes = sh("for i in $(seq 40); do curl -s -o /dev/null -w '%{http_code} ' -X POST -H 'Host: one.localhost' localhost/wp-login.php; done; for i in $(seq 40); do curl -s -o /dev/null -w 'g%{http_code} ' -H 'Host: one.localhost' localhost/wp-login.php; done").split()
    assert 15 <= codes.count("429") <= 20 and "g429" not in codes, codes
    # Behind Cloudflare the address is the visitor's; nobody else can choose theirs
    write("one", "ip.php", "<?php echo $_SERVER['REMOTE_ADDR'];")
    sh("ip addr add 173.245.48.5/32 dev lo")
    ask = lambda peer, visitor, path="ip.php", more="": sh(f"curl -s {more} --interface {peer} -H 'Host: one.localhost' -H 'X-Forwarded-For: 9.9.9.9, {visitor}' http://{peer}/{path}")
    assert ask("173.245.48.5", "198.51.100.7") == "198.51.100.7" and ask("127.0.0.1", "198.51.100.7") == "127.0.0.1"
    assert "198.51.100.7 " in sh("grep ip.php /var/log/runlocal/one/access.log")
    codes = [ask("173.245.48.5", f"198.51.100.{n}", "wp-login.php", "-X POST -o /dev/null -w '%{http_code}'") for n in range(10, 40)]
    assert "429" not in codes, codes
    for peer, seen in (("173.245.48.5", "198.51.100.8"), ("127.0.0.1", "127.0.0.1")):
        sh(f"""curl -sk --interface {peer} -H 'X-Forwarded-For: 9.9.9.9, 198.51.100.8' -d '{{"name":"admin","password":"wrong"}}' https://{peer}:8443/api/login""")
        assert sh("journalctl -u runlocal --no-pager | grep 'failed login' | tail -1").endswith("from " + seen)
    sh("ip addr del 173.245.48.5/32 dev lo; rm /home/runlocal/webapps/one/ip.php")
    old = sh("curl -sk --tls-max 1.1 --ciphers DEFAULT@SECLEVEL=0 --resolve one.localhost:443:127.0.0.1 https://one.localhost/ -o /dev/null; echo $?")
    assert old == "35", old
    assert api("GET", "updates")["mode"] == "security"
    api("POST", "updates", {"mode": "all", "reboot_time": "04:30"})
    conf = sh("apt-config dump | grep -E 'Unattended-Upgrade|Periodic'")
    assert 'Periodic::Enable "1"' in conf and '-updates"' in conf and 'Automatic-Reboot-Time "04:30"' in conf and 'Periodic::Unattended-Upgrade "1"' in conf
    api("POST", "updates", {"mode": "security", "reboot_time": ""})
    rejected("POST", "ssh", {"password": False, "root_login": "no"})
    assert api("GET", "ssh")["password"] is True
    sh("mkdir -p /root/.ssh; cat /home/runlocal/.runlocal/one/.ssh/id_ed25519.pub > /root/.ssh/authorized_keys")
    api("POST", "ssh", {"password": False, "root_login": "prohibit-password"})
    ssh = api("GET", "ssh")
    assert (ssh["port"], ssh["password"], ssh["root_login"]) == ("22", False, "prohibit-password")
    jails = [j["jail"] for j in api("GET", "fail2ban")]
    assert "sshd" in jails and "runlocal" in jails
    api("POST", "fail2ban", {"jail": "sshd", "ip": "203.0.113.9", "ban": True})
    assert any("203.0.113.9" in j["banned"] for j in api("GET", "fail2ban"))
    api("POST", "fail2ban", {"jail": "sshd", "ip": "203.0.113.9", "ban": False})
    api("POST", "firewall/rules", {"action": "allow", "port": 5432, "proto": "tcp", "source": "203.0.113.0/24"})
    api("POST", "firewall", {"active": True})
    f = api("GET", "firewall")
    assert f["active"] and {"allow 22/tcp", "allow 8443/tcp"} <= set(f["rules"]), f
    for rule in [r for r in f["rules"] if "5432" in r]:
        api("DELETE", "firewall/rules", {"rule": rule})
    assert not any("5432" in r for r in api("GET", "firewall")["rules"])
    api("POST", "firewall", {"active": False})


def t_roles():
    global token
    admin = token
    ids = {}
    for role in ("manager", "developer", "viewer"):
        api("POST", "users", {"name": role, "role": role, "password": "a-long-password", "apps": ["two"]})
    rejected("POST", "users", {"name": "manager", "role": "admin", "password": "a-long-password"})
    rejected("POST", "users", {"name": "x1", "role": "god", "password": "a-long-password"})
    ids = {u["name"]: u["id"] for u in api("GET", "users")}
    rejected("DELETE", f"users/{ids['admin']}")
    rejected("PATCH", f"users/{ids['admin']}", {"role": "viewer"})
    denied = "Your role does not allow"
    other = next(j["id"] for j in api("GET", "jobs") if j["app"] != "two")

    def be(name):
        global token
        token = ""
        token = api("POST", "login", {"name": name, "password": "a-long-password"})["token"]

    be("viewer")
    assert [a["name"] for a in api("GET", "apps")] == ["two"]
    assert api("GET", "apps/two")["hook_token"] == ""
    api("GET", "apps/two/logs/access")
    for m, p in (("GET", "apps/one"), ("PATCH", "apps/two"), ("POST", "apps/two/backups"), ("POST", "apps/two/files/read"), ("GET", "databases"), ("GET", "users")):
        assert denied in rejected(m, p, {}), p
    token = admin
    api("POST", "apps/one/crons", {"schedule": "0 1 * * *", "command": "id"})
    cron = api("GET", "apps/one")["crons"][-1]["id"]
    api("POST", "users", {"name": "boss2", "role": "admin", "password": "a-long-password"})
    boss = next(u["id"] for u in api("GET", "users") if u["name"] == "boss2")
    be("boss2")
    api_token = api("POST", "tokens", {"name": "t"})["token"]
    token = api_token
    api("GET", "me")
    token = admin
    api("PATCH", f"users/{boss}", {"role": "viewer"})
    token = api_token
    assert raw("GET", "/api/me")[0] == 401   # tokens do not outlive their owner's role
    token = admin
    api("DELETE", f"users/{boss}")
    be("developer")
    rejected("DELETE", f"apps/two/crons/{cron}")
    sh(f"test -f /etc/runlocal/scripts/cron-{cron}.sh")
    api("PATCH", "apps/two", {"php": "../../../etc/nginx/sites-enabled"}) if api("GET", "apps/two")["type"] != "php" else rejected("PATCH", "apps/two", {"php": "../../../etc/nginx/sites-enabled"})
    sh("test ! -L /etc/nginx/sites-enabled/php")
    assert {j["app"] for j in api("GET", "jobs")} <= {"two"}
    rejected("GET", f"jobs/{other}")
    api("POST", "apps/two/files/list", {"path": "."})
    write("two", "dev.txt", "from dev")
    ticket = api("POST", "ticket", {"app": "two", "path": "dev.txt", "server": 1})["ticket"]
    assert raw("GET", f"/api/download?ticket={ticket}")[1] == b"from dev"   # not from the linked server
    assert raw("PUT", "/api/upload?app=one&path=x.txt", b"x")[0] == 403
    assert denied in rejected("POST", "ticket", {"app": "one", "path": "index.php"})
    assert denied in rejected("GET", "apps/two/nginx") and denied in rejected("POST", "apps/two/nginx", {"configs": []})
    api("POST", "apps/two/check", {"deploy_script": "id"}), api("POST", "apps/two/check", {"file": "x.php", "text": ""})
    assert denied in rejected("POST", "apps/two/nginx/check", {}) and denied in rejected("POST", "apps/one/check", {"command": "id"}) and denied in rejected("GET", "checks") and denied in rejected("GET", "security")
    assert denied in rejected("PATCH", "apps/two", {"db_name": "my_db"})
    assert denied in rejected("GET", "crons") and denied in rejected("GET", "workers")
    assert denied in rejected("POST", "console", {"user": "runlocal", "password": PASSWORD, "cols": 80, "rows": 24}) and denied in rejected("GET", "console/" + "a" * 48)
    assert denied in rejected("GET", "@1/apps") and denied in rejected("POST", "servers/ssh", {})
    be("manager")
    assert len(api("GET", "apps")) > 1 and "databases" in api("GET", "databases")
    assert {c["app"] for c in api("GET", "crons")} and isinstance(api("GET", "workers"), list)
    assert denied in rejected("GET", "server-logs/ssh") and denied in rejected("GET", "summary") and denied in rejected("POST", "settings/name", {"name": "x"})
    api("PATCH", "apps/two", {"upload_mb": 65})
    assert all(denied in rejected(m, "apps/two/nginx" + p, {}) for m, p in (("GET", ""), ("POST", ""), ("POST", "/check"), ("PATCH", "/1"), ("DELETE", "/1"))) and api("POST", "apps/two/check", {"headers": "X-A: b"})["problems"] == []
    for m, p in (("GET", "firewall"), ("POST", "updates"), ("POST", "users"), ("POST", "tokens"), ("POST", "php"), ("POST", "reboot"), ("GET", "settings")):
        assert denied in rejected(m, p, {}), p
    assert denied in rejected("POST", "services/nginx", {"action": "stop"})
    old, token = token, admin
    api("PATCH", f"users/{ids['manager']}", {"role": "viewer", "apps": []})
    token = old
    assert raw("GET", "/api/me")[0] == 401   # a change of role closes the open sessions
    token = admin
    for role in ("manager", "developer", "viewer"):
        api("DELETE", f"users/{ids[role]}")
    assert any(e["user"] == "developer" and "rejected" in e["action"] for e in api("GET", "events"))


def t_ssh_keys():
    sh("systemctl start ssh; rm -rf /tmp/k*; ssh-keygen -q -t ed25519 -N '' -C ana -f /tmp/k1; ssh-keygen -q -t ed25519 -N '' -f /tmp/k2; mkdir -p /root/.ssh; echo '# mine' > /root/.ssh/authorized_keys")
    one, two = sh("cat /tmp/k1.pub"), sh("cat /tmp/k2.pub")
    enters = lambda key, user: sh(f"ssh -i /tmp/{key} -o BatchMode=yes -o StrictHostKeyChecking=no -o LogLevel=ERROR {user}@127.0.0.1 id -un", ok=False)
    api("POST", "keys", {"name": "ana", "key": one})
    rejected("POST", "keys", {"name": "again", "key": one.replace("ana", "other comment")})
    assert "private key" in rejected("POST", "keys", {"name": "oops", "key": sh("cat /tmp/k1")})
    rejected("POST", "keys", {"name": "two lines", "key": two + "\n" + two})
    assert enters("k1", "root") == "" and enters("k1", "duo") == ""   # saving gives no access
    api("POST", "ssh-access", {"user": "duo", "key": one})
    assert enters("k1", "duo") == "duo" and enters("k1", "root") == ""
    api("POST", "ssh-access", {"user": "root", "key": one})
    api("POST", "ssh-access", {"user": "root", "key": one})
    assert enters("k1", "root") == "root" and enters("k2", "root") == ""
    assert sh("cat /root/.ssh/authorized_keys") == "# mine\n" + one
    # the alias replaces the comment; keys added by hand on the server are listed too
    api("POST", "ssh-access", {"user": "duo", "key": one, "name": "Ana’s laptop"})
    rejected("POST", "ssh-access", {"user": "duo", "key": one, "name": "x\nssh-ed25519 AAAA"})
    sh("cat /tmp/k2.pub >> /home/duo/.ssh/authorized_keys")
    listed = next(u for u in api("GET", "ssh-access")["users"] if u["user"] == "duo")
    assert listed["apps"] == ["two"] and listed["keys"][-2:] == [" ".join(one.split()[:2]) + " Ana’s laptop", two] and listed["keys"] == api("GET", "apps/two")["ssh_keys"], listed
    api("DELETE", "ssh-access", {"user": "duo", "key": two})
    rejected("POST", "ssh-access", {"user": "daemon", "key": one})
    rejected("POST", "ssh-access", {"user": "root", "key": 'command="id" ' + two})
    api("POST", "ssh", {"password": False, "root_login": "prohibit-password"})
    assert "last key" in rejected("DELETE", "ssh-access", {"user": "root", "key": one})
    api("POST", "ssh-access", {"user": "root", "key": two})
    api("DELETE", "ssh-access", {"user": "root", "key": one})
    assert enters("k1", "root") == "" and enters("k2", "root") == "root"
    api("DELETE", "ssh-access", {"user": "duo", "key": one})
    assert enters("k1", "duo") == ""
    sh("id boss 2>/dev/null || useradd -m -G sudo boss")
    api("POST", "ssh", {"password": True, "root_login": "no"})
    assert "does not let root" in rejected("POST", "ssh-access", {"user": "root", "key": one})
    api("POST", "ssh", {"password": True, "root_login": "prohibit-password"})


def t_privileges():
    """The process that faces the network can do nothing by itself, and the agent only what it needs."""
    pid = sh("systemctl show runlocal-web -p MainPID --value")
    assert sh(f"stat -c %U /proc/{pid}") == "runlocal-web"
    assert "CapEff:\t0000000000000000" in sh(f"cat /proc/{pid}/status")
    assert sh("ss -Hltnp 'sport = :8443' | grep -c runlocal") == "1" and f"pid={pid}," in sh("ss -Hltnp 'sport = :8443'")
    sh("! runuser -u runlocal -- cat /var/lib/runlocal/runlocal.db 2>/dev/null")
    # the user of the web apps gets nothing from the name it shares with the panel
    assert sh("id -Gn runlocal") == "runlocal" and sh("systemctl show runlocal -p MainPID --value") != "0"
    for user in ("runlocal", "duo"):
        for path in ("/run/runlocal", "/var/lib/runlocal", "/etc/runlocal", "/etc/runlocal/scripts"):
            sh(f"runuser -u {user} -- ls {path} >/dev/null 2>&1; test $? != 0")
        sh(f"runuser -u {user} -- cat /etc/runlocal/panel.key >/dev/null 2>&1; test $? != 0")
        assert "Permission denied" in sh(f"""runuser -u {user} -- python3 -c 'import socket; socket.socket(socket.AF_UNIX).connect("/run/runlocal/agent.sock")' 2>&1""", ok=False)
    agent = sh("systemctl show runlocal -p MainPID --value")
    sh(f"! nsenter -t {agent} -m touch /usr/bin/planted 2>/dev/null")
    code, _ = raw("GET", "/api/status")
    assert code == 200
    # the client address cannot be forged to dodge the list of allowed addresses
    mine = api("GET", "settings")["your_ip"]
    assert "lock yourself out" in rejected("POST", "settings/ips", {"allowed_ips": "203.0.113.7"})
    api("POST", "settings/ips", {"allowed_ips": f"{mine}/32"})
    api("GET", "me")
    assert "not allowed" in sh(f"curl -sk --noproxy '*' -H 'x-runlocal-client: {mine}' https://{IP}:8443/api/me")
    api("POST", "settings/ips", {"allowed_ips": ""})


def t_services_and_link():
    api("POST", "services/cron", {"action": "restart"})
    rejected("POST", "services/dbus", {"action": "stop"})
    assert all(s["active"] == "active" for s in api("GET", "services")), api("GET", "services")
    code = sh("runlocal link").splitlines()[-1]   # linking a server to itself exercises the whole path
    sid = api("POST", "servers", {"name": "itself", "code": code})["id"]
    assert api("GET", f"@{sid}/apps") == api("GET", "apps")
    status, data = raw("PUT", f"/api/@{sid}/upload?app=two&path=remote.txt", b"via link")
    assert status == 200, data
    ticket = api("POST", f"@{sid}/ticket", {"app": "two", "path": "remote.txt"})["ticket"]
    assert raw("GET", f"/api/download?ticket={ticket}") == (200, b"via link")
    # the dashboard: a name for each server, and who did what on the linked ones
    seen = api("GET", f"@{sid}/summary")
    assert seen["apps"] == len(api("GET", "apps")) and seen["disk_total"] > 0 and seen["security"] <= seen["pending"]
    console("runlocal", f"@{sid}/")
    assert "Incorrect" in rejected("POST", f"@{sid}/console", {"user": "root", "password": "wrong", "cols": 80, "rows": 24})
    api("PATCH", f"servers/{sid}", {"name": " Production "})
    assert [s["name"] for s in api("GET", "servers")] == ["Production"]
    for bad in ("", "x" * 61, "a\nb"):
        rejected("PATCH", f"servers/{sid}", {"name": bad}), rejected("POST", "settings/name", {"name": bad})
    assert "not linked" in rejected("PATCH", "servers/999", {"name": "x"})
    api("POST", "settings/name", {"name": "Main box"})
    assert api("GET", "me")["server"] == "Main box" and api("GET", f"@{sid}/me")["name"] == "token: link"
    rejected("POST", f"@{sid}/services/dbus", {"action": "stop"})
    assert any(e["user"] == "admin" and e["action"] == f"POST @{sid}/services/dbus (rejected)" for e in api("GET", "events"))
    url, tok, pin = code.split("#")
    rejected("POST", "servers", {"name": "impostor", "code": f"{url}#{tok}#sha256//{'A' * 43}="})
    api("DELETE", f"servers/{sid}")
    assert sh("ls /var/lib/runlocal | grep -c curl- || true") == "0"


def t_whole_server():
    cron = {"schedule": "@daily", "command": "true"}
    api("POST", "apps/two/crons", cron), api("POST", "apps/two/workers", {"command": "sleep 1000", "procs": 2})
    crons, workers = api("GET", "crons"), api("GET", "workers")
    assert any(c["app"] == "two" and c["command"] == "true" for c in crons)
    w = next(w for w in workers if w["app"] == "two" and w["command"] == "sleep 1000")
    assert w["running"] == 2 and w["procs"] == 2
    api("POST", f"apps/two/workers/{w['id']}", {"action": "delete"})
    api("DELETE", f"apps/two/crons/{next(c['id'] for c in crons if c['app'] == 'two' and c['command'] == 'true')}")
    assert all(isinstance(api("GET", "server-logs/" + which), list) for which in ("system", "nginx", "database", "ssh", "fail2ban", "panel"))
    rejected("GET", "server-logs/..%2F..%2Fetc%2Fshadow"), rejected("GET", "server-logs/cron.service")


def t_cron_ran():
    for _ in range(65):
        if "100% runlocal" in sh("cat /home/runlocal/cron-ran 2>/dev/null", ok=False):
            assert eventually(lambda: any(c.get("last", {}).get("code") == 0 for c in api("GET", "apps/one")["crons"]))
            return
        time.sleep(1)
    raise AssertionError("cron did not run")


def t_rebuild():
    """Same as recreating the container: the data survives, users and /etc do not."""
    sh("systemctl stop runlocal; userdel duo; rm /etc/nginx/sites-enabled/runlocal-two.conf; systemctl start runlocal")
    for _ in range(40):
        try:
            if site("two.localhost").startswith("TWO") and api("GET", "me"):
                return
        except (OSError, AssertionError, RuntimeError):
            pass
        time.sleep(0.5)
    raise AssertionError("not rebuilt")


def t_delete():
    rejected("DELETE", "apps/two", {"confirm": "one"})
    for name in ("one", "two", "gitty", "one-staging"):
        job_ok(api("DELETE", "apps/" + name, {"confirm": name, "backup": name == "two"}))
    assert api("GET", "apps") == [] and len(api("GET", "apps/two/backups")) == 1
    left = sh("ls -d /home/runlocal/webapps/* /home/runlocal/.runlocal/* /home/duo/webapps/* /etc/cron.d/runlocal-one /etc/nginx/sites-enabled/* /etc/php/*/fpm/pool.d/runlocal-* 2>/dev/null; true")
    assert left == "", left
    assert sh("id -un duo runlocal").split() == ["duo", "runlocal"]   # deleting apps never deletes their user
    api("DELETE", "system-users/duo", {"confirm": "duo"})
    assert sh("getent passwd duo; ls -d /home/duo 2>/dev/null; true") == "" and [u["name"] for u in api("GET", "system-users")] == ["runlocal"]
    for db in ("my_db", "one_staging"):
        api("DELETE", "databases/" + db, {"confirm": db})
        api("DELETE", "dbusers/" + db)


def t_does_not_harm_others():
    """What one web app or one job does while others work, and the agent dying in the middle."""
    from concurrent.futures import ThreadPoolExecutor
    for name in ("calm", "busy"):
        api("POST", "apps", {"type": "php", "name": name, "domains": name + ".localhost", "php": PHP})
    api("PATCH", "apps/busy", {"memory_mb": 200})  # from here on PHP has the time limit
    write("calm", "slow.php", "<?php $end = microtime(true) + 2.5; while (microtime(true) < $end); echo 'finished';")
    write("busy", "wp-config.php", "<?php")
    write("busy", "wp-load.php", "<?php sleep(8);")
    with ThreadPoolExecutor(2) as pool:
        answer = pool.submit(site, "calm.localhost", "/slow.php")
        time.sleep(1)
        api("PATCH", "apps/busy", {"memory_mb": 201})
        assert answer.result().startswith("finished"), "changing PHP in a web app cut off a request of another"
        hangs = pool.submit(raw, "POST", "/api/apps/busy/wordpress/login", b'{"user":1}')
        time.sleep(1)
        start = time.time()
        api("PATCH", "apps/calm", {"max_requests": 400})
        assert time.time() - start < 5 and not hangs.done(), "the code of a web app holds up the whole panel"
        assert hangs.result()[0] == 400
    sh("cd /home/runlocal/webapps/calm; mkdir many; cd many; seq -f 'a-file-with-a-long-name-so-that-the-list-is-big-%06g' 60000 | xargs touch")
    assert len(api("POST", "apps/calm/files/list", {"path": "many"})) == 20000

    api("POST", "databases", {"name": "cut", "user": False})
    assert imported("cut", "create table t (v int);\ninsert into t values (7);\n")["status"] == "ok"
    code, data = raw("PUT", "/api/upload?database=cut&empty=1", ("create table z (v int);\n" + "insert into z values (1);\n" * 400000).encode())
    n = json.loads(data)["ok"]["job"]
    while "Importing" not in api("GET", f"jobs/{n}")["log"]:
        time.sleep(0.1)
    sh("sleep 1; systemctl kill -s KILL runlocal; sleep 4")
    lost = api("GET", f"jobs/{n}")
    assert lost["status"] == "error" and "in the middle" in lost["log"], lost
    undone = job_ok({"job": n + 1})
    assert "as it was before" in undone["log"] and tables("cut") == ["t"] and sql("cut", "select v from t") == "7", undone
    assert sh("ls /var/lib/runlocal | grep -E '^(import|secret)-'; true") == ""
    api("DELETE", "databases/cut", {"confirm": "cut"})
    for name in ("calm", "busy"):
        job_ok(api("DELETE", "apps/" + name, {"confirm": name, "backup": False}))


def t_lockout():
    global token
    saved, token = token, ""
    for _ in range(5):
        raw("POST", "/api/login", b'{"name":"admin","password":"wrong"}')
    assert b"attempts" in raw("POST", "/api/login", json.dumps({"name": "admin", "password": PASSWORD}).encode())[1]
    token = saved


token = api("POST", "login", {"name": "admin", "password": PASSWORD})["token"]
only = sys.argv[3:]
failed = 0
for name, test in [(n, f) for n, f in list(globals().items()) if n.startswith("t_") and (not only or n[2:] in only)]:
    start = time.time()
    try:
        test()
        print(f"ok    {name[2:]} ({time.time() - start:.1f}s)", flush=True)
    except Skip as why:
        print(f"skip  {name[2:]}: {why}", flush=True)
    except Exception as e:
        failed += 1
        print(f"FAIL  {name[2:]}: {type(e).__name__} at line {e.__traceback__.tb_next and e.__traceback__.tb_next.tb_lineno}: {str(e)[-900:]}", flush=True)
sys.exit(bool(failed))
