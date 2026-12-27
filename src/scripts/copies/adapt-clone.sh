# Usage: adapt-clone.sh <name of the original app>. Cuts every tie between a clone and its original.
set -euo pipefail
cd "$RUNLOCAL_PATH"
# Laravel ignores .env while this cache exists, and it holds the original's credentials.
rm -f bootstrap/cache/config.php
for file in .env wp-config.php .user.ini; do
  if [ -f "$file" ]; then sed -i --follow-symlinks -E "s|/run/runlocal-redis-$1/|/run/runlocal-redis-$RUNLOCAL_APP/|g; s#/home/([^/]+/webapps/$1|$1/app)/#$RUNLOCAL_PATH/#g" "$file"; fi
done
[ -n "$RUNLOCAL_DB" ] || exit 0
if [ -f wp-config.php ]; then
  sed -i --follow-symlinks -E \
    -e "s/^(\s*define\(\s*['\"]DB_NAME['\"]\s*,).*/\1 '$RUNLOCAL_DB');/" \
    -e "s/^(\s*define\(\s*['\"]DB_USER['\"]\s*,).*/\1 '$RUNLOCAL_DB');/" \
    -e "s/^(\s*define\(\s*['\"]DB_PASSWORD['\"]\s*,).*/\1 '$RUNLOCAL_DB_PASS');/" wp-config.php
  echo "wp-config.php updated"
elif [ -f .env ]; then
  sed -i --follow-symlinks -E -e "s/^DB_DATABASE=.*/DB_DATABASE=$RUNLOCAL_DB/" -e "s/^DB_USERNAME=.*/DB_USERNAME=$RUNLOCAL_DB/" \
    -e "s/^DB_PASSWORD=.*/DB_PASSWORD=$RUNLOCAL_DB_PASS/" .env
  echo ".env updated"
else
  echo "Could not find wp-config.php or .env. The clone may still use the original database: set its credentials by hand (database and user $RUNLOCAL_DB)." >&2
  exit 1
fi
