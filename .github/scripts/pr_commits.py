#!/usr/bin/env python3
"""Fails when a commit of a PR carries a coding agent's attribution line.

A PR is squash-merged, and the squash commit copies the `Co-authored-by:` trailers of the PR's
commits under the description, so a trailer no one wrote in the description still reaches
`main`. This checks each commit's message for `pr_text.ATTRIBUTION_PATTERNS`.

Usage: pr_commits.py --count COUNT [--label NAME] < commits, one JSON object per line with `sha`
and `message`, as `gh api repos/OWNER/REPO/pulls/N/commits --paginate -q '.[] | {sha, message:
.commit.message} | @json'` prints them. COUNT is the number of commits the PR has (`.commits` of
`repos/OWNER/REPO/pulls/N`): that listing stops at 250 commits, and a PR whose commits were not
all read is refused, not passed on those that were. Exits 1 and names each match by its commit
and line; exits 2 when it read no commit or another number than COUNT.
"""

import argparse
import json
import sys

import pr_text

# The characters of a commit's hash an annotation shows.
SHORT_SHA_LENGTH = 8


def findings(commits):
    """(sha, line number, matched text) for each attribution line in the messages of `commits`,
    in order."""
    return [
        (commit["sha"], number, matched)
        for commit in commits
        for number, matched in pr_text.findings(commit["message"], pr_text.ATTRIBUTION_PATTERNS)
    ]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--count", type=int, required=True)
    parser.add_argument("--label", default="the PR")
    arguments = parser.parse_args()
    commits = [json.loads(line) for line in sys.stdin if line.strip()]
    if not commits or len(commits) != arguments.count:
        print(f"::error::{arguments.label}: {len(commits)} of its {arguments.count} commits were read, so it is not checked")
        sys.exit(2)
    found = findings(commits)
    for sha, number, matched in found:
        print(
            f"::error::{arguments.label}: commit {sha[:SHORT_SHA_LENGTH]} holds `{pr_text.annotation_text(matched)}` on line {number} "
            "of its message, an agent's attribution, which the squash commit would copy; reword the commit"
        )
    sys.exit(1 if found else 0)


if __name__ == "__main__":
    main()
