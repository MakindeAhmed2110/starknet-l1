#!/usr/bin/env bash
# Publishes this repository's main to the public repository at PUBLIC_URL: moves its main
# forward to the newest commit of main that merged before a cutoff, never backwards and never
# by force. Run by .github/workflows/publish.yml from a full clone of this repository.
#
# Environment:
#   PUBLIC_URL  the public repository to push to, with its credentials
#   DELAY       how long a commit waits on main before it is published: now, a duration such
#               as 30m, 6h, 2d, 1w, 3mo, 1y or 1d12h (m is minutes, mo months of 30 days, y
#               years of 365 days), "N days ago" (any unit), or a UTC date "2026-12-10 12:00"
#   REF         optional: publish up to this commit or tag of main instead (DELAY is ignored)
#   DRY_RUN     true: report what would be published and check the push, push nothing
#
# Writes status (published, dry_run, up_to_date, skipped or diverged), mode, sha and count to
# GITHUB_OUTPUT, the commits published to $RUNNER_TEMP/commits.txt, and a report to
# GITHUB_STEP_SUMMARY.
set -euo pipefail

: "${PUBLIC_URL:?}" "${DELAY:?}" "${GITHUB_OUTPUT:?}" "${GITHUB_STEP_SUMMARY:?}" "${RUNNER_TEMP:?}"
REF="${REF:-}"
DRY_RUN="${DRY_RUN:-false}"
COMMITS="$RUNNER_TEMP/commits.txt"
: >"$COMMITS"

# The inputs as printed: on one line, since a printed line that starts with `::` is a command to
# the runner, and an output is one line. Only these forms are printed or written as outputs.
one_line() { printf '%s' "$1" | tr '\r\n' '  '; }
DELAY_SHOWN=$(one_line "$DELAY")
REF_SHOWN=$(one_line "$REF")

out() { echo "$1=$2" >>"$GITHUB_OUTPUT"; }
report() { echo "$*" | tee -a "$GITHUB_STEP_SUMMARY"; }

# The cutoff for `git rev-list --before`, as an exact UTC time in the past, or `now`. Anything
# else is refused: git reads a date it does not understand as the current time, which would
# publish all of main at once, and GNU date moves an impossible date such as 2026-02-30 to
# another day. Every time is computed here and checked, so git is only given one it reads
# exactly.
cutoff() {
  local raw="$1" spec rest n unit seconds=0 now when day time sec normal
  now=$(date -u +%s) || return 1
  spec=$(printf '%s' "$raw" | tr '[:upper:]' '[:lower:]' | tr -d '[:space:]')
  if [ "$spec" = now ] || [ "$spec" = 0 ]; then
    echo now
    return 0
  fi
  # "2 days ago" is read as 2d.
  if [[ "$spec" =~ ^([0-9]{1,6})(second|minute|hour|day|week|month|year)s?ago$ ]]; then
    case "${BASH_REMATCH[2]}" in
      second) unit=s ;; minute) unit=m ;; hour) unit=h ;; day) unit=d ;;
      week) unit=w ;; month) unit=mo ;; year) unit=y ;;
    esac
    spec="${BASH_REMATCH[1]}$unit"
  fi
  # At most six digits a number, so the sum cannot overflow.
  if [[ "$spec" =~ ^([0-9]{1,6}(mo|s|m|h|d|w|y))+$ ]]; then
    rest="$spec"
    while [ -n "$rest" ]; do
      # The rest must start with a digit, so `2mo` is two months and not two minutes and an `o`.
      [[ "$rest" =~ ^([0-9]+)(mo|s|m|h|d|w|y)([0-9].*)?$ ]] || return 1
      n=$((10#${BASH_REMATCH[1]}))
      unit=${BASH_REMATCH[2]}
      rest=${BASH_REMATCH[3]}
      case "$unit" in
        s) seconds=$((seconds + n)) ;;
        m) seconds=$((seconds + n * 60)) ;;
        h) seconds=$((seconds + n * 3600)) ;;
        d) seconds=$((seconds + n * 86400)) ;;
        w) seconds=$((seconds + n * 604800)) ;;
        mo) seconds=$((seconds + n * 2592000)) ;;
        y) seconds=$((seconds + n * 31536000)) ;;
      esac
    done
    when=$((now - seconds))
    [ "$when" -ge 0 ] || return 1
    date -u -d "@$when" '+%Y-%m-%d %H:%M:%S +0000' || return 1
    return 0
  fi
  # A UTC date, with an optional time; it must name a real moment in the past.
  if [[ "$raw" =~ ^\ *([0-9]{4}-[0-9]{2}-[0-9]{2})([\ T]([0-9]{2}:[0-9]{2})(:[0-9]{2})?)?\ *$ ]]; then
    day=${BASH_REMATCH[1]}
    time=${BASH_REMATCH[3]:-00:00}
    sec=${BASH_REMATCH[4]:-:00}
    normal=$(date -u -d "$day $time$sec" '+%Y-%m-%d %H:%M:%S') || return 1
    [ "$normal" = "$day $time$sec" ] || return 1
    when=$(date -u -d "$normal" +%s) || return 1
    [ "$when" -le "$now" ] || return 1
    echo "$normal +0000"
    return 0
  fi
  return 1
}

# Git with the credentials in PUBLIC_URL alone. A header that actions/checkout leaves for
# github.com would be sent in their place, and the workflow's own token cannot read or write
# the public repository; an empty value clears it.
public_git() { git -c http.https://github.com/.extraheader= "$@"; }

# The public main, if it has one. Only a repository that answers without a main is taken for
# one that has none: a failure to read it would otherwise skip the checks below.
has_public=false
if public_git ls-remote --exit-code "$PUBLIC_URL" refs/heads/main >/dev/null; then
  public_git fetch --quiet "$PUBLIC_URL" +main:refs/remotes/public/main
  has_public=true
else
  status=$?
  if [ "$status" -ne 2 ]; then
    echo "::error::could not read the public repository (git ls-remote exited $status); nothing pushed"
    exit 1
  fi
fi

if [ -n "$REF" ]; then
  sha=$(git rev-parse -q --verify "${REF}^{commit}") || {
    echo "::error::$REF_SHOWN is not a commit or tag of this repository"
    exit 1
  }
  # A commit that is not on main (a branch under review) is never published.
  git merge-base --is-ancestor "$sha" origin/main || {
    echo "::error::$REF_SHOWN ($sha) is not on main"
    exit 1
  }
  mode="up to $REF_SHOWN"
else
  if ! when=$(cutoff "$DELAY") || [ -z "$when" ]; then
    echo "::error::delay '$DELAY_SHOWN' is not understood: use now, 30m, 6h, 2d, 1w, 3mo, 1y, 1d12h or a past UTC date such as '2026-12-10 12:00'"
    exit 1
  fi
  if [ "$when" = now ]; then
    sha=$(git rev-parse origin/main)
    mode="now"
  else
    sha=$(git rev-list -1 --first-parent --before="$when" origin/main)
    mode="delay $DELAY_SHOWN (merged before $when)"
  fi
fi
if [ "${GITHUB_EVENT_NAME:-}" = workflow_dispatch ]; then
  mode="$mode, run by ${GITHUB_ACTOR:-unknown}"
fi
if [ "$DRY_RUN" = true ]; then
  mode="$mode, dry run"
fi
out mode "$mode"

# Checked first, so that every run reports a public main with a commit of its own, whatever
# commit this run would publish.
if $has_public && ! git merge-base --is-ancestor refs/remotes/public/main origin/main; then
  echo "::error::the public main has commits that are not on this main; nothing pushed"
  out status diverged
  exit 1
fi

if [ -z "$sha" ]; then
  report "Nothing on main is old enough to publish ($mode)."
  out status skipped
  exit 0
fi
out sha "$sha"

range="$sha"
if $has_public; then
  if git merge-base --is-ancestor "$sha" refs/remotes/public/main; then
    report "The public main already has $sha ($mode)."
    out status up_to_date
    exit 0
  fi
  if ! git merge-base --is-ancestor refs/remotes/public/main "$sha"; then
    echo "::error::the public main has commits that are not on this main, so it cannot move forward to $sha; nothing pushed"
    out status diverged
    exit 1
  fi
  range="refs/remotes/public/main..$sha"
fi

git log --oneline --no-decorate --first-parent "$range" >"$COMMITS"
count=$(wc -l <"$COMMITS" | tr -d ' ')
out count "$count"

if [ "$DRY_RUN" = true ]; then
  report "### Would publish $count commit(s), up to $sha"
else
  report "### Publishing $count commit(s), up to $sha"
fi
report "Mode: $mode"
# A backtick in a commit subject or a file path would end a code block early.
{
  echo '```'
  tr '`' "'" <"$COMMITS"
  echo '```'
  if $has_public; then
    echo '```'
    git diff --stat refs/remotes/public/main "$sha" | tail -n 50 | tr '`' "'"
    echo '```'
  fi
} >>"$GITHUB_STEP_SUMMARY"

if [ "$DRY_RUN" = true ]; then
  # Checks the credentials and that the push moves main forward; changes nothing.
  public_git push --dry-run "$PUBLIC_URL" "$sha:refs/heads/main"
  out status dry_run
  exit 0
fi

public_git push "$PUBLIC_URL" "$sha:refs/heads/main"
out status published
