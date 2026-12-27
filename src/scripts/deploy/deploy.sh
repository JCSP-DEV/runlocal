# Usage: deploy.sh <repo> <branch> <force 0|1>. Runs as the app's user.
set -euo pipefail
mkdir -p "$RUNLOCAL_PATH"; cd "$RUNLOCAL_PATH"
if [ ! -d .git ]; then
  { grep -lsr --include='index.*' 'runlocal-placeholder' . || true; } | xargs -r rm -f
  git init -q
  git remote add origin "$1"
fi
git remote set-url origin "$1"
git fetch --prune origin "+refs/heads/$2:refs/remotes/origin/$2"
if [ "$3" = 1 ]; then
  git checkout -f -B "$2" "origin/$2" --
else
  git checkout "$2" --
  git merge --ff-only "origin/$2"
fi
git submodule update --init --recursive
git log -1 --format='Version: %h %s (%an)'
