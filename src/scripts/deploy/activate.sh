# Usage: activate.sh <name>. Publishes a prepared release by swapping a symlink (atomic) and prunes old ones, except the one that was live.
set -euo pipefail
cd "$RUNLOCAL_PRIVATE"
app=$RUNLOCAL_PATH
[ -d "releases/$1" ] || { echo "That release no longer exists." >&2; exit 1; }
if [ -d "$app" ] && [ ! -L "$app" ]; then
  original=releases/0-original
  [ ! -e "$original" ] || original="$original-$1"
  mv "$app" "$original"
fi
live=$(basename "$(readlink "$app" || true)")
ln -sfn "$PWD/releases/$1" .app-next
mv -T .app-next "$app"
{ ls -1 releases | grep -v -x -e "$1" -e "$live" -e "0-original.*" || true; } | sort -r | tail -n +5 | while read -r old; do rm -rf "releases/${old:?}"; done
echo "Published release $1"
