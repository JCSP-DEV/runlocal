#!/usr/bin/env bash
# Installs or updates RunLocal on Ubuntu 22.04, 24.04 or 26.04, or Debian 12 or 13. From a published version or from the repository: sudo ./install.sh [mariadb|mysql|postgresql]
set -euo pipefail
cd "$(dirname "$0")"
[ "$(id -u)" = 0 ] || { echo "Run it as root: sudo ./install.sh"; exit 1; }

first=1; [ -f /var/lib/runlocal/runlocal.db ] && first=0
# Only for a new server: an update keeps the engine it has.
database=${1:-${DATABASE:-}}
if [ "$first" = 1 ] && [ -z "$database" ] && [ -t 0 ]; then
  read -rp "Database: mariadb, mysql or postgresql? (WordPress needs one of the first two) [mariadb] " database
fi
case "${database:=mariadb}" in mariadb | mysql | postgresql) ;; *) echo "Choose a database: mariadb, mysql or postgresql."; exit 1 ;; esac

if [ -f "runlocal-$(uname -m)" ]; then
  bin=runlocal-$(uname -m)   # published version: it has the program for each processor
  mkdir -p /usr/local/lib/runlocal && cp runlocal-* /usr/local/lib/runlocal/   # to add servers with the other one
  chmod +x "$bin"
elif [ -x ./runlocal ]; then
  bin=./runlocal   # built somewhere else and put next to this script
else
  if ! command -v cargo >/dev/null && [ ! -x "$HOME/.cargo/bin/cargo" ]; then
    apt-get update
    apt-get install -y --no-install-recommends build-essential curl ca-certificates
    curl -fsSL --proto '=https' https://sh.rustup.rs | sh -s -- -y --profile minimal
  fi
  # With everything inside, so that it also runs on servers with an older system.
  PATH="$HOME/.cargo/bin:$PATH" cargo rustc --release --locked -- -C target-feature=+crt-static
  bin=target/release/runlocal
fi
"./${bin#./}" agent-script "$database" | bash -s -- "$bin"
echo
if [ "$first" = 1 ]; then runlocal passwd; fi
echo "Panel: https://$(hostname -I | awk '{print $1}'):8443 (the browser warns about the self-signed certificate)"
