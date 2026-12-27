# Usage: laravel.sh <address of the site>. Gets the Laravel project of the app ready to work, as the app's user.
set -euo pipefail
cd "$RUNLOCAL_PATH"
[ -f artisan ] || { echo "This is not a Laravel project: there is no artisan file at its root." >&2; exit 1; }
[ -f .env ] || { [ -f .env.example ] && cp .env.example .env || touch .env; }
chmod 600 .env
put() {
  if grep -qE "^#? *$1=" .env; then sed -i -E "s|^#? *$1=.*|$1=$2|" .env; else printf '\n%s=%s\n' "$1" "$2" >> .env; fi
}
put APP_ENV production
put APP_DEBUG false
put APP_URL "$1"
if [ "$RUNLOCAL_DB_ENGINE" = postgresql ]; then connection=pgsql port=5432; else connection=mysql port=3306; fi
put DB_CONNECTION $connection
put DB_HOST localhost
put DB_PORT $port
put DB_DATABASE "$RUNLOCAL_DB"
put DB_USERNAME "$RUNLOCAL_DB"
put DB_PASSWORD "$RUNLOCAL_DB_PASS"
# A cached configuration from before would hide the new one.
rm -f bootstrap/cache/config.php
composer install --no-dev --no-interaction --prefer-dist --optimize-autoloader
grep -qE '^APP_KEY=.+' .env || { put APP_KEY ""; php artisan key:generate --force; }
if [ -f package.json ] && command -v npm > /dev/null; then
  npm install --no-audit --no-fund
  npm run build --if-present
fi
php artisan migrate --force
[ -e public/storage ] || php artisan storage:link
php artisan optimize
