#!/usr/bin/env bash
# Posts the outcome of .github/scripts/publish.sh to a Slack channel. A failure to post is a
# warning: it never fails the run that published.
#
# Environment: SLACK_BOT_TOKEN (a bot with chat:write, invited to the channel), SLACK_CHANNEL
# (the channel's ID), STATUS, MODE, SHA and COUNT (publish.sh's outputs), PUBLIC_REPO
# (owner/name), RUN_URL, and RUNNER_TEMP, where publish.sh left commits.txt.
set -uo pipefail

if [ -z "${SLACK_BOT_TOKEN:-}" ] || [ -z "${SLACK_CHANNEL:-}" ]; then
  echo "::warning::SLACK_BOT_TOKEN or the MIRROR_SLACK_CHANNEL variable is not set; not posting"
  exit 0
fi

count="${COUNT:-0}"
case "${STATUS:-}" in
  published) title=":white_check_mark: Published $count commit(s) to $PUBLIC_REPO" ;;
  dry_run) title=":mag: Dry run: would publish $count commit(s) to $PUBLIC_REPO" ;;
  up_to_date) title=":information_source: $PUBLIC_REPO is up to date" ;;
  skipped) title=":hourglass: Nothing old enough to publish to $PUBLIC_REPO" ;;
  diverged) title=":x: $PUBLIC_REPO has commits that are not on main; nothing pushed" ;;
  *) title=":x: Publishing to $PUBLIC_REPO failed" ;;
esac

sha="${SHA:-}"
if [ "${STATUS:-}" = published ]; then
  commit="Commit: <https://github.com/$PUBLIC_REPO/commit/$sha|${sha:0:10}>"
else
  commit="Commit: ${sha:0:10}"
  [ -n "$sha" ] || commit="Commit: none"
fi

list=""
commits="$RUNNER_TEMP/commits.txt"
if [ -s "$commits" ]; then
  # A backtick in a commit subject would end the code block early.
  list=$(head -n 20 "$commits" | tr '`' "'")
  total=$(wc -l <"$commits" | tr -d ' ')
  if [ "$total" -gt 20 ]; then
    list="$list"$'\n'"…and $((total - 20)) more"
  fi
  list=$'\n```\n'"$list"$'\n```'
fi

text="*$title*"$'\n'"Mode: ${MODE:-none}"$'\n'"$commit"$'\n'"<$RUN_URL|Run log>$list"

payload=$(jq -n --arg channel "$SLACK_CHANNEL" --arg text "$text" \
  '{channel: $channel, text: $text, unfurl_links: false, unfurl_media: false}')
response=$(curl -sS -X POST https://slack.com/api/chat.postMessage \
  -H "Authorization: Bearer $SLACK_BOT_TOKEN" \
  -H "Content-Type: application/json; charset=utf-8" \
  --data "$payload")
if ! jq -e '.ok' >/dev/null <<<"$response"; then
  echo "::warning::Slack did not take the message: $(jq -r '.error // .' <<<"$response")"
fi
exit 0
