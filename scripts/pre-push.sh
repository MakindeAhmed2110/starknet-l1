#!/usr/bin/env bash
# The checks AGENTS.md asks for before a push, on the root workspace: `cargo fmt`, `cargo clippy`,
# and the unit and doc tests of the packages the change selects, chosen as CI chooses them
# (`.github/scripts/test_selection.py`). It checks HEAD.
#
# Both agents pass the Bash tool call on stdin with --hook. Only standalone pushes
# with an explicit HEAD refspec start checks. Exit 2 blocks a rejected command or
# a failed check. Run without arguments to check the current tree before pushing.
# Success is cached per Git tree, including retries after a network error.
#
# It leaves to the author what takes a long time or a network: the prover workspace's checks,
# `scripts/verify-devnet.sh` and `cargo deny` (the `ship` skill, `.claude/skills/ship/SKILL.md`).
set -euo pipefail
# Both clients expect exit 2 even for unexpected errors (including a failed detector).
trap 'status=$?; if (( status != 0 )); then exit 2; fi' EXIT

cd "$(dirname "$0")/.."
if [ "${1:-}" = --hook ]; then
  # It refuses, with its reason, by exiting 2, which `set -e` passes on.
  verdict=$(python3 scripts/push_command.py)
  case "$verdict" in
    none) exit 0 ;;
    push) ;;
    *) echo "Unexpected push detector output" >&2; exit 2 ;;
  esac
fi

git_dir=$(git rev-parse --absolute-git-dir)
passed_file="$git_dir/pre-push-passed"

fail() {
  echo "pre-push checks: $*" >&2
  exit 2
}

uncommitted=$(git status --porcelain)
if [ -n "$uncommitted" ]; then
  echo "$uncommitted" >&2
  fail "these files are uncommitted or untracked, so the checks would not judge the commit that is pushed. Commit those that belong to the change, in a command before the one that pushes (the checks run before the command starts). Stash the others, or list a local file that is no part of the repository in .git/info/exclude; delete nothing you did not create."
fi

tree=$(git rev-parse 'HEAD^{tree}')
if [ -f "$passed_file" ] && [ "$(cat "$passed_file")" = "$tree" ]; then
  exit 0
fi

if git rev-parse --verify --quiet origin/main >/dev/null; then
  selection=$(python3 .github/scripts/test_selection.py select --base origin/main --head HEAD) ||
    fail "the test selection failed; its error is above."
else
  selection=$(python3 .github/scripts/test_selection.py select --all "there is no origin/main to compare with")
fi
tests=$(sed -n 's/^tests=//p' <<<"$selection")
packages=$(sed -n 's/^packages=//p' <<<"$selection")
prover=$(sed -n 's/^prover=//p' <<<"$selection")

case "$tests" in
  all|some) [ -n "$packages" ] || fail "test selection returned no packages" ;;
  none) ;;
  *) fail "invalid test selection" ;;
esac

run() {
  echo "+ $*" >>"$log"
  if ! CARGO_TERM_COLOR=never "$@" >>"$log" 2>&1; then
    tail -n 80 "$log" >&2
    fail "\`$*\` failed; above is the end of its output, all of it is in $log."
  fi
}

if [ "$tests" != none ]; then
  cargo nextest --version >/dev/null 2>&1 ||
    fail "cargo-nextest is not installed (\`cargo install cargo-nextest --locked\`)."
  # A log of its own per run: a run by hand and the push hook's may overlap.
  log=$(mktemp "${TMPDIR:-/tmp}/pre-push.XXXXXX")
  # The `$packages` value is `--workspace` or `-p <package>` per selected package, split into words here.
  read -ra package_args <<<"$packages"
  run cargo fmt --all --check -- --color=never
  run cargo clippy --workspace --all-targets --locked -- -D warnings
  run cargo nextest run "${package_args[@]}" --all-targets --locked --no-tests=pass
  run cargo test --doc "${package_args[@]}" --locked
  rm -f "$log"
fi
echo "$tree" >"$passed_file"
if [ "$prover" = true ]; then
  echo "pre-push checks: passed. The change reaches the prover workspace: run its checks from prover/ as AGENTS.md says." >&2
fi
