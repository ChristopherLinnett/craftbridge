#!/usr/bin/env bash
# Puts back what an update wrote in its steps 1 to 4 (rust/xtask/src/update.rs), for a step that failed and
# a run stopped on the way alike. Before step 1 the update writes a marker into the checkout's git folder: the
# commit it started from, then each path it may write, a line each; it removes the marker once its
# regeneration has ended well. Where a marker stands, each path is made as that commit holds it, in the work
# tree and in git's index, which takes back the update's `git add --intent-to-add` marks too, whatever mark
# the index keeps on a file there (skip-worktree, assume-unchanged), which stays; each file git does not track
# inside them goes as the update's own, since it starts only where they stand as the commit holds them; then
# the marker goes, and the script names each file it put back. Git alone does it, never Cargo, which may not
# read the manifest of a run stopped in step 1. Where no marker stands, nothing changes.
#
#   tools/update-put-back.sh                              puts back holding the update's lock (tools/env.sh),
#                                                         which it waits for first, saying so, unless the
#                                                         update that holds it runs it
#   tools/update-put-back.sh --differs <commit> <path>…   names each file of <path>… that does not stand as
#                                                         <commit> holds it, a NUL after each: the update's
#                                                         start asks it before step 1, so the put-back reads
#                                                         the tree as the start read it
set -euo pipefail
# Git exports its repository variables to a hook and to what `git rebase --exec` starts; the commands here
# must act on the checkout this script stands in. Git runs with the update lock's descriptor closed even
# before the lock is taken below: run by an update, this script already holds it, and no git command may hand
# it to a daemon of its own (tools/env.sh).
# shellcheck disable=SC2046 # one variable name per word, split on purpose
unset $(git rev-parse --local-env-vars 2>/dev/null 9>&-)
# shellcheck source=tools/env.sh
source "$(dirname "$0")/env.sh"
cd "$CRAFTBRIDGE_ROOT"
git_dir="$(craftbridge_git rev-parse --absolute-git-dir)"
scratch="$(mktemp -d "${TMPDIR:-/tmp}/craftbridge-put-back.XXXXXX")"
craftbridge_remove_on_exit "$scratch"

# Git as xtask runs it (rust/xtask/src/git.rs): each path a name, never a pattern, each listed as stored,
# and no hold on the update's lock left behind by anything git starts.
named_git() {
  craftbridge_git -c core.precomposeunicode=false --literal-pathspecs "$@"
}

# Each file of the paths after the commit $1 that does not stand as that commit holds it, once each and in
# order, a NUL after each: a change git's diff reads in the work tree, an `--intent-to-add` mark among them,
# or in the index; a file git does not track, an ignored one included; and a file whose bytes differ from
# those a checkout of the commit writes (`git cat-file --filters`). The bytes name what git reads as no
# change: a change its filters undo, as of line endings alone under `text=auto`, and any change to a file its
# index marks skip-worktree or assume-unchanged, which its diff and status read as the index holds it.
differs() {
  local commit="$1" file listing="$scratch/listing" files="$scratch/files" blob="$scratch/blob"
  shift
  named_git diff --name-only -z "$commit" -- "$@" >"$listing" &&
    named_git diff --cached --name-only -z "$commit" -- "$@" >>"$listing" &&
    named_git ls-files -z --others -- "$@" >>"$listing" &&
    named_git ls-tree -r -z --name-only "$commit" -- "$@" >"$files" || return 1
  while IFS= read -r -d '' file; do
    named_git cat-file --filters "$commit:$file" >"$blob" || return 1
    cmp -s "$blob" "$file" 2>/dev/null || printf '%s\0' "$file" >>"$listing"
  done <"$files"
  LC_ALL=C sort -z -u "$listing"
}

usage() {
  echo "usage: tools/update-put-back.sh [--differs <commit> <path>…]" >&2
  exit 64
}
case "$#:${1:-}" in
  0:) ;;
  *:--differs)
    [ "$#" -ge 3 ] || usage
    shift
    differs "$@"
    craftbridge_passed=1
    exit 0
    ;;
  *) usage ;;
esac

craftbridge_hold_update_lock
marker="$git_dir/craftbridge-update-window"
if [ ! -e "$marker" ]; then
  craftbridge_passed=1
  exit 0
fi
base=""
paths=()
{
  IFS= read -r base || true
  while IFS= read -r path; do paths+=("$path"); done
} <"$marker"
if ! craftbridge_git rev-parse --quiet --verify "$base^{commit}" >/dev/null || [ ${#paths[@]} -eq 0 ]; then
  echo "upstream: $marker names no commit and paths to put back: put them back by hand, then remove it" >&2
  exit 1
fi

differs "$base" "${paths[@]}" >"$scratch/changed"
# `git restore` refuses a path that neither the commit nor the index knows, such as a folder the update made,
# and one the index marks skip-worktree unless told to ignore the mark, which it then keeps; it reads a file
# marked assume-unchanged itself, as every checkout does.
known=()
for path in "${paths[@]}"; do
  if named_git ls-files --error-unmatch --with-tree="$base" -- "$path" >/dev/null 2>&1; then known+=("$path"); fi
done
if [ ${#known[@]} -gt 0 ]; then
  named_git restore --source="$base" --staged --worktree --ignore-skip-worktree-bits -- "${known[@]}"
fi
named_git clean -f -d -x -q -- "${paths[@]}"
rm "$marker"
if [ -s "$scratch/changed" ]; then
  printf 'upstream: put back what steps 1 to 4 of an update wrote, as commit %s holds it:\n%s\n' "${base:0:12}" "$(tr '\0' '\n' <"$scratch/changed")"
else
  echo "upstream: nothing to put back: what steps 1 to 4 of an update write stands as commit ${base:0:12} holds it"
fi
craftbridge_passed=1
