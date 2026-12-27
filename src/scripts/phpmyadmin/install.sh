# Usage: phpmyadmin.sh <folder of the app> <version>. Runs as the app's user. Puts that release in the folder,
# with the configuration it had, and leaves what was there in <folder>.old.
set -euo pipefail
umask 022
new=$1.new
trap 'rm -rf "$new"' EXIT
rm -rf "$new" "$1.old"
mkdir "$new"
cd "$new"
url=https://files.phpmyadmin.net/phpMyAdmin/$2/phpMyAdmin-$2-all-languages.tar.gz
get() { curl -fsSL --retry 3 --proto =https --proto-redir =https "$1"; }
echo "Downloading phpMyAdmin $2…"
get "$url" > release
echo "$(get "$url.sha256" | cut -d' ' -f1)  release" | sha256sum -c -
# -m: with the dates of the archive, PHP could keep using what it remembers of the previous release.
tar -xzmf release --strip-components=1 --no-same-owner
rm -rf release setup examples doc config.sample.inc.php
mkdir -m 700 .tmp
if [ -f "$1/config.inc.php" ]; then
  cp -p "$1"/config*.inc.php .
else
  secret=$(head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n')
  printf '%s' "${RUNLOCAL_CONFIG/@SECRET@/$secret}" > config.inc.php
  chmod 600 config.inc.php
fi
mv "$1" "$1.old"
mv "$new" "$1" || { mv "$1.old" "$1"; exit 1; }
