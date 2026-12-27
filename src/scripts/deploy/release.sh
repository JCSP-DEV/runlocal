# Usage: release.sh <repo> <branch> <name>. Prepares a new release without touching the live one.
set -euo pipefail
cd "$RUNLOCAL_PRIVATE"; mkdir -p releases shared
new="releases/$3"
git clone --depth 1 --recurse-submodules --shallow-submodules --branch "$2" -- "$1" "$new"
git -C "$new" log -1 --format='Version: %h %s (%an)'
for path in ${RUNLOCAL_SHARED:-}; do
  mkdir -p "$(dirname "shared/$path")" "$(dirname "$new/$path")"
  if [ ! -e "shared/$path" ]; then
    if [ -e "$RUNLOCAL_PATH/$path" ]; then cp -a "$RUNLOCAL_PATH/$path" "shared/$path"
    elif [ -e "$new/$path" ]; then cp -a "$new/$path" "shared/$path"; fi
  fi
  rm -rf "${new:?}/$path"
  ln -s "$PWD/shared/$path" "$new/$path"
done
