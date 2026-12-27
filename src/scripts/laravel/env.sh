# Saves the .env that comes in the standard input. If Laravel does not start with it, puts back the one there was.
set -euo pipefail
cd "$RUNLOCAL_PATH"
umask 077
env=$(readlink -f .env)
new=$env.runlocal-new old=$env.runlocal-old
trap 'rm -f "$new" "$old"' EXIT
cat > "$new"
cached=0; [ ! -f bootstrap/cache/config.php ] || cached=1
# With a cached configuration Laravel does not read .env until it is cached again.
try() { if [ $cached = 1 ]; then php artisan config:cache --no-ansi; else php artisan env --no-ansi; fi; }
[ ! -e "$env" ] || cp -p "$env" "$old"
mv "$new" "$env"
if ! out=$(try 2>&1); then
  if [ -e "$old" ]; then mv "$old" "$env"; else rm -f "$env"; fi
  try > /dev/null 2>&1 || true
  printf 'Not saved, because Laravel does not start with it: %s\n' "$out" >&2
  exit 1
fi
