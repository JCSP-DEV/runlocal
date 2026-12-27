# Usage: sync.sh <app the files come from> <path to keep>... Receives a tar of its folder and leaves this app's the same,
# except for the paths to keep and the files with this app's credentials.
set -euo pipefail
from=$1; shift
cd "$RUNLOCAL_PRIVATE"
rm -rf tmp/sync; mkdir -p tmp/sync "$RUNLOCAL_PATH"
trap 'rm -rf "$RUNLOCAL_PRIVATE/tmp/sync"' EXIT
tar -xf - -C tmp/sync
relink tmp/sync "$from"
keep=(--exclude=/.env --exclude=/wp-config.php --exclude=/bootstrap/cache/config.php)
for path in "$@"; do keep+=("--exclude=/$path"); done
report=$(rsync -a --delete --stats "${keep[@]}" tmp/sync/ "$RUNLOCAL_PATH/")
grep -E '^Number of (created|deleted|regular files transferred)' <<< "$report" || true
rm -f "$RUNLOCAL_PATH/bootstrap/cache/config.php"
