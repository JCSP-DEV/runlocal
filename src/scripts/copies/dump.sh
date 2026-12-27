# Usage: dump.sh <engine> <skip|only|rows> <database> [table]... Writes the compressed dump of a database to its output. Runs as root.
# skip: everything, but without the data of those tables. only: just those tables, replacing the ones there are when it is loaded.
# rows: the content of those tables, for a database that has just been filled without it.
set -euo pipefail
engine=$1 mode=$2 database=$3; shift 3
if [ "$mode" = skip ] && [ $# -gt 0 ]; then
  # The restore reads this first line: it must not delete tables the backup cannot give back.
  note="-- Without the data of: $*"
fi

if [ "$engine" = postgresql ]; then
  # Names are lowercased unless they are between quotes. Owners and permissions are those of wherever it is loaded.
  options=(--no-owner --no-privileges)
  case $mode in only) options+=(--clean --if-exists) ;; rows) options+=(--data-only) ;; esac
  for table in "$@"; do
    name="\"${table//\"/\"\"}\""
    if [ "$mode" = skip ]; then options+=("--exclude-table-data=$name"); else options+=("--table=$name"); fi
  done
  cd /
  { [ -z "${note:-}" ] || echo "$note"; setpriv --reuid postgres --regid postgres --init-groups -- pg_dump "${options[@]}" -- "$database"; } | gzip
  exit
fi

if [ "$engine" = mysql ]; then dump=(mysqldump --set-gtid-purged=OFF); else dump=(mariadb-dump); fi
dump+=(--single-transaction --no-tablespaces)
{
  if [ "$mode" != skip ]; then
    "${dump[@]}" -- "$database" "$@"
  else
    if [ $# -gt 0 ]; then
      echo "$note"
      "${dump[@]}" --no-data --skip-triggers --skip-add-drop-table -- "$database" "$@" | sed 's/^CREATE TABLE `/CREATE TABLE IF NOT EXISTS `/'
    fi
    "${dump[@]}" --routines --triggers --events "${@/#/--ignore-table=$database.}" -- "$database"
  fi
} | gzip
