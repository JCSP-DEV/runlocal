# Usage: restore.sh <temporary folder with the extracted backup> <name> <app it comes from> [keep-credentials]. Swaps the files in one go at the end.
set -euo pipefail
cd "$RUNLOCAL_PRIVATE"
app=$RUNLOCAL_PATH
if [ -d "$1/app" ]; then relink "$1/app" "$3"; fi
# From another app's backup: this app's own credentials stay.
if [ -n "${4:-}" ] && [ -e "$app" ]; then
  for file in .env wp-config.php; do
    if [ -f "$app/$file" ]; then rm -f "$1/app/$file"; cp -p "$app/$file" "$1/app/$file"; fi
  done
  rm -f "$1/app/bootstrap/cache/config.php"
fi
# What the backup left out is taken from the current files.
if [ -f "$1/tmp/excluded" ]; then
  while IFS= read -r path; do
    case "/$path/" in */../*) continue ;; esac
    if [ -e "$app/$path" ] && [ ! -e "$1/app/$path" ]; then
      mkdir -p "$(dirname "$1/app/$path")"
      cp -a "$app/$path" "$1/app/$path"
      echo "Kept as it is now, because the backup does not have it: $path"
    fi
  done < "$1/tmp/excluded"
fi
if [ -L "$app" ]; then
  mkdir -p releases
  mv "$1/app" "releases/$2"
  ln -sfn "$PWD/releases/$2" .app-next
  mv -T .app-next "$app"
else
  rm -rf app.old
  if [ -e "$app" ]; then mv "$app" app.old; fi
  mv "$1/app" "$app"
  rm -rf app.old
fi
if [ -d "$1/shared" ]; then
  rm -rf shared.old
  if [ -e shared ]; then mv shared shared.old; fi
  mv "$1/shared" shared
  rm -rf shared.old
fi
rm -rf "$1"
