# Usage: archive.sh [path in the app to leave out]... Writes the app's files to standard output. "app/." follows the live release.
cd "$RUNLOCAL_PRIVATE"
[ -e "$RUNLOCAL_PATH" ] || { rm -f "$RUNLOCAL_PATH"; mkdir "$RUNLOCAL_PATH"; }
# Always "app" inside the backup, so that it can be restored on any other app.
[ "$RUNLOCAL_PATH" = "$PWD/app" ] || ln -sfn "$RUNLOCAL_PATH" app
what=(app/.)
[ -d shared ] && what+=(shared)
exclude=()
rm -f tmp/excluded
if [ $# -gt 0 ]; then
  # Travels in the backup, so that restoring it does not delete what it lacks.
  printf '%s\n' "$@" > tmp/excluded
  what=(tmp/excluded "${what[@]}")
  for path in "$@"; do exclude+=("--exclude=app/./$path"); done
fi
tar --warning=no-file-changed --warning=no-file-removed --anchored --no-wildcards "${exclude[@]}" -czf - "${what[@]}"; code=$?
[ $code = 1 ] || exit $code # 1: a file changed while being archived, normal on a live app
