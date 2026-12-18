#!/usr/bin/env bash
# Puts back what an update wrote in its steps 1 to 4 (rust/xtask/src/update.rs), for a step that failed and
# a run stopped on the way alike. Before step 1 the update writes a marker into the checkout's git folder: the
# commit it started from, then each path it may write, a line each; it removes the marker once its
# regeneration has ended well. Where a marker stands, each path is made as that commit holds it, in the work
# tree and in git's index, which takes back the update's `git add --intent-to-add` marks too; each file git
# does not track inside them goes as the update's own, since it starts only where they stand as the commit
# holds them; then the marker goes. Git alone does it, never Cargo, which may not read the manifest of a run
# stopped in step 1. Where no marker stands, nothing changes.
#
#   tools/update-put-back.sh         waits first, saying so, for the lock an update holds from its start to
#                                    its end, so a running update's marker is never put back under it
#   tools/update-put-back.sh --held  for the update itself, which holds that lock
set -euo pipefail
# Git exports its repository variables to a hook and to what `git rebase --exec` starts; the commands here
# must act on the checkout this script stands in.
# shellcheck disable=SC2046 # one variable name per word, split on purpose
unset $(git rev-parse --local-env-vars 2>/dev/null)
# shellcheck source=tools/env.sh
source "$(dirname "$0")/env.sh"
cd "$CRAFTBRIDGE_ROOT"
git_dir="$(git rev-parse --absolute-git-dir)"

if [ "${1:-}" != --held ]; then
  lock="$git_dir/craftbridge-update-lock"
  # util-linux's flock where there is one, as on Linux, and BSD's lockf on macOS: both take the system's
  # flock lock, the one the update takes on the same file, and keep the file for the next taker.
  if command -v flock >/dev/null; then
    free() { flock -n "$lock" true; }
    held() { flock "$lock" "$CRAFTBRIDGE_ROOT/tools/update-put-back.sh" --held; }
  else
    free() { lockf -k -s -t 0 "$lock" true; }
    held() { lockf -k "$lock" "$CRAFTBRIDGE_ROOT/tools/update-put-back.sh" --held; }
  fi
  if ! free; then echo "upstream: another update in this checkout runs until its gate has ended: waiting for it"; fi
  held
  exit 0
fi

marker="$git_dir/craftbridge-update-window"
[ -e "$marker" ] || exit 0
base=""
paths=()
{
  IFS= read -r base || true
  while IFS= read -r path; do paths+=("$path"); done
} <"$marker"
if ! git rev-parse --quiet --verify "$base^{commit}" >/dev/null || [ ${#paths[@]} -eq 0 ]; then
  echo "upstream: $marker names no commit and paths to put back: put them back by hand, then remove it" >&2
  exit 1
fi

changed="$(git status --porcelain --untracked-files=all --ignored -- "${paths[@]}")"
# `git restore` refuses a path that neither the commit nor the index knows, such as a folder the update made.
known=()
for path in "${paths[@]}"; do
  if git ls-files --error-unmatch --with-tree="$base" -- "$path" >/dev/null 2>&1; then known+=("$path"); fi
done
if [ ${#known[@]} -gt 0 ]; then git restore --source="$base" --staged --worktree -- "${known[@]}"; fi
git clean -f -d -x -q -- "${paths[@]}"
rm "$marker"
if [ -n "$changed" ]; then
  printf 'upstream: put back what steps 1 to 4 of an update wrote, as commit %s holds it:\n%s\n' "${base:0:12}" "$changed"
else
  echo "upstream: nothing to put back: what steps 1 to 4 of an update write stands as commit ${base:0:12} holds it"
fi
