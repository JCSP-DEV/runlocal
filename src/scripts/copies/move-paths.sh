# Usage: move-paths.sh <old folder of the app> <sed expression>... Changes the old folder for the new one in the settings of
# the app, and says which other files still mention it.
set -euo pipefail
cd "$RUNLOCAL_PATH"
old=$1; shift
change=(); for expression in "$@"; do change+=(-e "$expression"); done
find . bootstrap/cache -maxdepth 1 \( -type f -o -type l \) \( -name '*.php' -o -name '.env*' -o -name '*.ini' -o -name .htaccess \) -print0 2>/dev/null \
  | xargs -0r grep -lZF -- "$old" 2>/dev/null | xargs -0r sed -i --follow-symlinks -E "${change[@]}" || true
rest=$(timeout 60 grep -rIlF --include='*.php' --include='*.env' --include='*.ini' --include='*.json' --include='*.yml' --include='*.yaml' --include='*.conf' --include=.htaccess -- "$old/" . 2>/dev/null | head -n 10 || true)
if [ -n "$rest" ]; then printf 'These files still mention the old folder. Check them:\n%s\n' "$rest"; fi
