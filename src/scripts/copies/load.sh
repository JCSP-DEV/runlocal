# Usage: load.sh <engine> <database>. Runs the SQL dump it receives, compressed or not, as the owner of that database, whose password is
# in the environment. It works in a sandbox: these clients can run programs and read files if the dump says so.
set -euo pipefail
export LC_ALL=C   # the data can be in any encoding, or in none
owner="$2:o"

if [ "$1" = postgresql ]; then
  # Outside the data: owners and permissions that do not exist here, descriptions of extensions that belong to the administrator,
  # and an option of newer versions.
  gzip -dcf | sed -E '/^COPY .* FROM stdin;$/,/^\\\.$/!{
    /^ALTER .* OWNER TO [^;]*;$/d
    /^(GRANT|REVOKE|ALTER DEFAULT PRIVILEGES) .*;$/d
    /^COMMENT ON EXTENSION /d
    /^SET transaction_timeout = /d
  }' | psql -X -q -v ON_ERROR_STOP=1 --single-transaction -h localhost -U "$owner" -d "$2" -f - > /dev/null
  exit
fi

# Creating things in the name of others would be a way out of this database, so they all belong to its owner.
rules='/^(CREATE|\/\*!50)/s/DEFINER=`[^`]*`@`[^`]*`//
  /^\/\*M!999999/d
  /^SET @@SESSION\.SQL_LOG_BIN/d
  /^SET @@GLOBAL\.GTID_PURGED/{:more; /;$/!{N; b more}; d}'
# What each of the two calls differently. Never in the rows, which start like this.
if [ "$1" = mysql ]; then
  rules+='
  /^(INSERT|\()/!{ s/utf8mb4_uca1400_(nopad_)?(ai|as)_(ci|cs)/utf8mb4_0900_\2_\3/g; s/^(\/\*!50003 SET sql_mode .*)NO_AUTO_CREATE_USER,?/\1/; }'
else
  rules+='
  /^(INSERT|\()/!{ s/utf8mb4_0900_(ai|as)_(ci|cs)/utf8mb4_uca1400_nopad_\1_\2/g; s/utf8mb4_0900_bin/utf8mb4_nopad_bin/g; }'
fi
gzip -dcf | sed -E "$rules" | "$1" --binary-mode --default-character-set=utf8mb4 --user="$owner" -- "$2"
