"""Adding servers from the panel. Needs Internet (it installs the packages on each new server).
    e2e_enroll.py <panel container> <password> <image of a clean supported system with systemd, sshd and sudo>"""
import concurrent.futures
import pathlib
import subprocess
import sys
import traceback

source = (pathlib.Path(__file__).parent / "e2e.py").read_text()
exec(compile(source[:source.index("\ndef t_")], "e2e.py", "exec"))
IMAGE = sys.argv.pop(3)


def new_server(name, prepare):
    subprocess.run(["docker", "rm", "-f", name], capture_output=True)
    subprocess.run(["docker", "run", "-d", "--name", name, "--hostname", name, "--privileged", "--cgroupns=host", "-v", "/sys/fs/cgroup:/sys/fs/cgroup:rw",
                    "--tmpfs", "/run", "--tmpfs", "/run/lock", IMAGE, "/sbin/init"], check=True, capture_output=True)
    time.sleep(4)
    on(name, prepare + "\nsystemctl restart ssh")
    return subprocess.run(["docker", "inspect", "-f", "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}", name], check=True, capture_output=True, text=True).stdout.strip()


def on(name, script):
    r = subprocess.run(["docker", "exec", name, "bash", "-c", script], capture_output=True, text=True)
    assert r.returncode == 0, r.stderr + r.stdout[-1500:]
    return r.stdout.strip()


def works(name, engine="mariadb"):
    server = next(s for s in api("GET", "servers") if s["name"] == name)
    assert api("GET", f"@{server['id']}/me")["role"] == "admin"
    assert api("GET", f"@{server['id']}/status")
    assert on(name, f"systemctl is-active runlocal runlocal-web nginx {engine} fail2ban apt-daily-upgrade.timer | sort -u") == "active"
    assert api("GET", f"@{server['id']}/databases")["engine"] == engine
    assert on(name, "ls /usr/sbin/mariadbd /usr/sbin/mysqld /usr/lib/postgresql/*/bin/postgres 2>/dev/null; true").count("\n") == (engine == "mariadb")  # MariaDB has a link called mysqld
    assert on(name, "ls -d ~/.runlocal-install /home/*/.runlocal-install 2>/dev/null; true") == ""


def t_password():
    ip = new_server("en-pass", "echo 'root:root pass $1 \"x\"' | chpasswd; echo 'PermitRootLogin yes' > /etc/ssh/sshd_config.d/00-t.conf; sed -i 's/PasswordAuthentication no/PasswordAuthentication yes/' /etc/ssh/sshd_config.d/* ")
    body = {"name": "en-pass", "address": ip, "port": 22, "user": "root", "method": "password"}
    bad = api("POST", "servers/ssh", {**body, "password": "wrong"})
    assert "Could not sign in" in job(bad)["log"]
    good = job(api("POST", "servers/ssh", {**body, "password": 'root pass $1 "x"'}))
    assert good["status"] == "ok", good["log"][-1500:]
    assert "root pass" not in good["log"] and "#sha256" not in good["log"]
    works("en-pass")


def t_key_and_sudo():
    ip = new_server("en-key", """useradd -m -s /bin/bash -G sudo ana; echo ana:sudo-pass | chpasswd
        ssh-keygen -q -t ed25519 -N 'my phrase' -f /root/k; mkdir -p /home/ana/.ssh; cp /root/k.pub /home/ana/.ssh/authorized_keys; chown -R ana: /home/ana/.ssh; chmod 700 /home/ana/.ssh""")
    body = {"name": "en-key", "address": ip, "port": 22, "user": "ana", "method": "key", "database": "postgresql", "key": on("en-key", "cat /root/k").replace("\n", "\r\n")}
    assert "Could not sign in" in job(api("POST", "servers/ssh", {**body, "passphrase": "no"}))["log"]
    assert "cannot use sudo" in job(api("POST", "servers/ssh", {**body, "passphrase": "my phrase", "sudo_password": "no"}))["log"]
    good = job(api("POST", "servers/ssh", {**body, "passphrase": "my phrase", "sudo_password": "sudo-pass"}))
    assert good["status"] == "ok", good["log"][-1500:]
    works("en-key", "postgresql")


def t_command():
    ip = new_server("en-cmd", "true")
    rejected("POST", "servers/invite", {"name": "en-cmd", "address": "a b", "hub": f"{IP}:8443"})
    rejected("POST", "servers/invite", {"name": "en-cmd", "address": ip, "hub": "x'; id; '"})
    assert "mariadb, mysql or postgresql" in rejected("POST", "servers/invite", {"name": "en-cmd", "address": ip, "hub": f"{IP}:8443", "database": "mysql-server; id"})
    command = api("POST", "servers/invite", {"name": "en-cmd", "address": ip, "hub": f"{IP}:8443", "database": "mysql"})["command"].replace("sudo bash", "bash")
    out = on("en-cmd", "set -o pipefail; " + command)
    assert 'now in the panel as "en-cmd"' in out, out[-1500:]
    works("en-cmd", "mysql")
    # an update does not change it, whatever it is told, and never installs a second one
    out = on("en-cmd", "runlocal agent-script postgresql > /tmp/a; cp /usr/local/bin/runlocal /tmp/b; bash /tmp/a /tmp/b 2>&1")
    assert "mysql, already installed" in out, out[-1500:]
    time.sleep(3)
    works("en-cmd", "mysql")
    # through the panel to another server: import and export
    at = "@%s/" % next(s["id"] for s in api("GET", "servers") if s["name"] == "en-cmd")
    api("POST", at + "databases", {"name": "far"})
    code, answer = raw("PUT", f"/api/{at}upload?database=far&empty=0", b"create table t(v int); insert into t values (42);")
    answer = json.loads(answer)["ok"]
    while (j := api("GET", f"{at}jobs/{answer['job']}"))["status"] in ("queued", "running"):
        time.sleep(0.5)
    assert j["status"] == "ok", j["log"]
    code, dump = raw("GET", "/api/download?ticket=" + api("POST", at + "ticket", {"database": "far"})["ticket"], auth=False)
    assert code == 200 and b"(42)" in gzip.decompress(dump)
    path = command.split("8443")[1].split()[0]
    assert raw("GET", path)[0] == 400 and raw("GET", "/install/x/binary")[0] == 400   # it only works once


token = api("POST", "login", {"name": "admin", "password": PASSWORD})["token"]
failed = False
chosen = [t for n, t in list(globals().items()) if n.startswith("t_") and (not sys.argv[3:] or n[2:] in sys.argv[3:])]
with concurrent.futures.ThreadPoolExecutor() as pool:
    for test, run in [(t, pool.submit(t)) for t in chosen]:
        error = run.exception()
        failed |= bool(error)
        print("FAIL " if error else "ok   ", test.__name__[2:], "".join(traceback.format_exception(error))[-1800:] if error else "", flush=True)
assert sh("ls /var/lib/runlocal | grep -c '^secret-' || true") == "0", "credentials left behind"
sys.exit(failed)
