# Downloads and installs the agent from the panel, and links this server to it.
# Everything is inside a function so that a download cut halfway runs nothing.
set -euo pipefail
join() {
  [ "$(id -u)" = 0 ] || { echo "Run it as root: add sudo before bash." >&2; exit 1; }
  dir=$(mktemp -d); trap 'rm -rf "$dir"' EXIT
  get() { curl -sSk --pinnedpubkey '@PIN@' "$@"; }
  get -f '@URL@/agent' -o "$dir/agent.sh"
  get --fail-with-body "@URL@/binary-$(uname -m)" -o "$dir/runlocal" || { cat "$dir/runlocal" >&2; exit 1; }
  bash "$dir/agent.sh" "$dir/runlocal"
  echo "Linking to the panel..."
  runlocal link | tail -n 1 | get --data-binary @- '@URL@/done'
}
join </dev/null
