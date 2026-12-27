#!/usr/bin/env python3
"""Updating from the version in which every app had its own user and the panel faced the network as `runlocal`.
    e2e_update.py <container set up with a runlocal older than system users> <password> <new binary>"""
import pathlib
import subprocess
import sys

source = (pathlib.Path(__file__).parent / "e2e.py").read_text()
NEW = sys.argv.pop(3)
exec(compile(source[:source.index("\ndef t_")], "e2e.py", "exec"))


def sign_in():
    global token
    for _ in range(60):
        try:
            token = api("POST", "login", {"name": "admin", "password": PASSWORD})["token"]
            return
        except (OSError, RuntimeError):
            time.sleep(0.5)
    raise AssertionError("the panel does not answer")


sign_in()
assert sh("getent passwd runlocal | cut -d: -f6") == "/nonexistent", "this is not the old version"
for name in ("shop", "blog"):
    api("POST", "apps", {"type": "php", "name": name, "domains": name + ".localhost", "php": PHP})
    write(name, "app/index.php", "<?php file_put_contents('../count', '.', FILE_APPEND); echo get_current_user(), ' ', getcwd();")
api("POST", "apps/shop/crons", {"schedule": "* * * * *", "command": "id -un > ~/cron-ran"})
api("POST", "apps/shop/workers", {"command": "id -un; sleep 1000", "procs": 1})
job_ok(api("POST", "apps/shop/backups", {}))
key = api("GET", "apps/shop")["deploy_key"]
api("POST", "ssh-access", {"user": "shop", "key": key})
state = "getent passwd shop blog; find /home/shop /home/blog -printf '%p %U %G %m\\n' | grep -v cron-ran | sort; cat /etc/nginx/sites-enabled/runlocal-shop.conf"
page, before = site("shop.localhost"), sh(state)
number = sh("id -u runlocal")

subprocess.run(["docker", "cp", NEW, BOX + ":/usr/local/bin/runlocal.new"], check=True, capture_output=True)
sh("mv /usr/local/bin/runlocal.new /usr/local/bin/runlocal; runlocal setup")
for again in range(2):  # every update runs it
    sign_in()
    assert sh("id -u runlocal-web") == number and sh("getent passwd runlocal-web | cut -d: -f6") == "/nonexistent"
    assert sh("stat -c '%U %a' /home/runlocal") == "runlocal 750" and sh("id -Gn runlocal") == "runlocal" and int(sh("id -u runlocal")) >= 20000
    assert sh("stat -c %U /proc/$(systemctl show runlocal-web -p MainPID --value)") == "runlocal-web"
    assert sh("stat -c '%U:%G' /run/runlocal /etc/runlocal/panel.key | sort -u") == "root:runlocal-web"
    for path in ("ls /run/runlocal", "ls /etc/runlocal", "ls /var/lib/runlocal", "cat /etc/runlocal/panel.key"):
        sh(f"! runuser -u runlocal -- {path} >/dev/null 2>&1")
    after = sh(state)
    assert after == before, set(after.splitlines()) ^ set(before.splitlines())
    assert site("shop.localhost") == page and page.startswith("shop /home/shop/app") and page.endswith("200"), page
    assert "* * * * * shop t=" in sh("cat /etc/cron.d/runlocal-shop")   # it writes how each run went
    sh("runlocal setup")
sh("runlocal sync")   # what the update runs next: the sites with the settings of this version
assert "runlocal_log" in sh("cat /etc/nginx/sites-enabled/runlocal-shop.conf") and site("shop.localhost") == page
sign_in()
shop = api("GET", "apps/shop")
assert (shop["owner"], shop["path"], shop["own_user"], shop["deploy_key"]) == ("shop", "/home/shop/app", True, key) and shop["workers"][0]["running"] == 1
assert [(u["name"], u["shared"]) for u in api("GET", "system-users")] == [("blog", False), ("runlocal", True), ("shop", False)]
write("shop", "app/index.php", "changed")
job_ok(api("POST", "apps/shop/backups/" + api("GET", "apps/shop/backups")[0]["name"], {}))
assert site("shop.localhost") == page
for _ in range(65):
    if sh("cat /home/shop/cron-ran 2>/dev/null", ok=False) == "shop": break
    time.sleep(1)
else:
    raise AssertionError("cron did not run")
api("POST", "apps", {"type": "php", "name": "fresh", "domains": "fresh.localhost", "php": PHP})
write("fresh", "index.php", "<?php echo getcwd(), @file_get_contents('/home/shop/app/index.php') ? 'LEAK' : '';")
assert site("fresh.localhost").startswith("/home/runlocal/webapps/fresh\n"), site("fresh.localhost")
job_ok(api("DELETE", "apps/shop", {"confirm": "shop", "backup": False}))
assert sh("getent passwd shop; ls -d /home/shop 2>/dev/null; true") == "" and site("blog.localhost").startswith("blog /home/blog/app") and site("fresh.localhost").endswith("200")
print("ok")
