# Usage: move-in.sh <live release, or nothing> <app>. Receives what move-out.sh writes, as the new user of the app.
set -euo pipefail
cd "$RUNLOCAL_PRIVATE"
rm -rf tmp/move; mkdir -p tmp/move
trap 'rm -rf "$RUNLOCAL_PRIVATE/tmp/move"' EXIT
tar -xpf - -C tmp/move
for path in releases shared redis; do
  if [ -e "tmp/move/$path" ]; then mv "tmp/move/$path" "$path"; fi
done
# The same deploy key: the repository already knows it.
for key in id_ed25519 id_ed25519.pub; do
  if [ -f "tmp/move/.ssh/$key" ]; then mv -f "tmp/move/.ssh/$key" ".ssh/$key"; fi
done
rmdir "$RUNLOCAL_PATH"
if [ -n "$1" ]; then ln -s "$PWD/releases/$1" "$RUNLOCAL_PATH"; else mv tmp/move/app "$RUNLOCAL_PATH"; fi
for path in "$RUNLOCAL_PATH" releases shared; do
  if [ -d "$path" ] && [ ! -L "$path" ]; then relink "$path" "$2"; fi
done
