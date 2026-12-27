#!/usr/bin/env bash
# Installs or updates RunLocal from an already built binary: agent.sh <binary>
# `runlocal agent-script` prints it with the values in @...@ filled in.
set -euo pipefail
stop() { echo "$1" >&2; exit 1; }

main() {
  [ "$(id -u)" = 0 ] || stop "It has to run as root (with sudo)."
  . /etc/os-release
  case "$ID $VERSION_ID" in
    "ubuntu 22.04" | "ubuntu 24.04" | "ubuntu 26.04" | "debian 12" | "debian 13") ;;
    *) stop "RunLocal needs Ubuntu 22.04, 24.04 or 26.04, or Debian 12 or 13 (this is $PRETTY_NAME)." ;;
  esac
  # On the disk it will stay on: some servers do not let programs run from /tmp.
  install -m 755 "$1" /usr/local/bin/runlocal.new
  /usr/local/bin/runlocal.new help >/dev/null 2>&1 || { rm /usr/local/bin/runlocal.new; stop "This runlocal is not for the processor of this server ($(uname -m))."; }
  if [ ! -f /etc/nginx/conf.d/runlocal.conf ] && { command -v nginx || command -v apache2; } >/dev/null; then
    stop "A web server is already installed. RunLocal takes over nginx, so use a clean server."
  fi

  export DEBIAN_FRONTEND=noninteractive
  # A server that has just been created is usually installing its own updates: wait for it.
  for try in $(seq 30); do
    apt-get update && break
    [ "$try" -lt 30 ] || stop "apt-get update keeps failing."
    sleep 10
  done
  # The list has the names of Ubuntu 24.04. Each system has a PHP of its own, and no other until someone adds one.
  case "$VERSION_ID" in 22.04) php=8.1 ;; 26.04) php=8.5 ;; 12) php=8.2 ;; 13) php=8.4 ;; *) php=8.3 ;; esac
  packages=$(printf '%s\n' @PACKAGES@ | sed "s/^php8\.3-/php$php-/")
  # It comes with the panel, but someone may have removed it once there was another version.
  if ls /usr/sbin/php-fpm* >/dev/null 2>&1 && [ ! -e "/usr/sbin/php-fpm$php" ]; then
    packages=$(printf '%s\n' $packages | grep -v "^php$php-")
  fi
  # What some of them do not have: PHP 8.5 has opcache inside, Ubuntu 22.04 has no web firewall for nginx.
  for package in "php$php-opcache" libnginx-mod-http-modsecurity; do
    [ -n "$(apt-cache madison "$package")" ] || packages=$(printf '%s\n' $packages | grep -vx "$package")
  done
  # Never two database engines. MariaDB last, because it also has a "mysqld".
  found=
  if compgen -G "/usr/lib/postgresql/*/bin/postgres" > /dev/null; then found=postgresql; fi
  if [ -x /usr/sbin/mysqld ]; then found=mysql; fi
  if [ -x /usr/sbin/mariadbd ]; then found=mariadb; fi
  if [ -n "$found" ]; then
    if [ "$found" != @ENGINE@ ] && [ ! -f /var/lib/runlocal/runlocal.db ]; then
      stop "This server already has $found. Choose that one, or use a clean server."
    fi
    echo "Database: $found, already installed. It is not changed."
    database=
  elif [ -f /var/lib/runlocal/runlocal.db ]; then
    database=   # an update never adds one
  else
    database=@DATABASE@
    [ -n "$(apt-cache madison "$database")" ] || stop "$PRETTY_NAME does not have @ENGINE@. Choose mariadb or postgresql."
  fi
  apt-get install -y --no-install-recommends -o DPkg::Lock::Timeout=600 $packages $database

  mv /usr/local/bin/runlocal.new /usr/local/bin/runlocal
  # If a firewall is already on, open the web and the panel in it.
  if ufw status | grep -q "Status: active"; then
    for port in 80 443 @PORT@; do ufw allow "$port/tcp"; done
  fi
  runlocal setup
  runlocal sync
}
main "$@" </dev/null
