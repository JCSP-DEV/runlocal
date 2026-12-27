# Usage: move-out.sh <live release, or nothing>. Writes everything the app has to standard output: "app/." is its folder.
cd "$RUNLOCAL_PRIVATE" || exit 2
what=()
if [ -z "$1" ]; then
  [ "$RUNLOCAL_PATH" = "$PWD/app" ] || ln -sfn "$RUNLOCAL_PATH" app
  what=(app/.)
fi
for path in releases shared redis .ssh/id_ed25519 .ssh/id_ed25519.pub; do
  if [ -e "$path" ]; then what+=("$path"); fi
done
tar --warning=no-file-changed --warning=no-file-ignored -cf - "${what[@]}"; code=$?
[ $code = 1 ] || exit $code # 1: a file changed meanwhile, because someone is working in the folder
