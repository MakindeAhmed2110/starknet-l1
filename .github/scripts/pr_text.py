#!/usr/bin/env python3
"""Fails when a PR's title or description holds a link or name that must not be published.

A PR is squash-merged with its title and description as the commit message, and `main` is
published read-only, so they are public once merged. This checks them for the private patterns
below, a deterministic net under the reviewers' checklist row 11. Names of private repositories
or organizations do not belong in this public file: the repository variable
`PRIVATE_TEXT_PATTERNS` adds them, one regular expression per line, read from the environment.

It also refuses a coding agent's attribution line (`ATTRIBUTION_PATTERNS`), which no commit of
`main` carries; `pr_commits.py` refuses the same in the PR's commits.

Usage: pr_text.py [--label NAME] < text, where the text is the title, a blank line, then the
description, as GitHub keeps them. Exits 1 and names each match: in the title, or by its line in
the description.
"""

import os
import re
import sys
from urllib.parse import unquote

# Links to pages that are not public. Case does not matter.
PRIVATE_PATTERNS = [
    # A Claude Code session or artifact, an artifact, a shared chat or a project; `claude.ai/code`
    # alone, the tool's own page, is public.
    r"claude\.ai/(?:code/(?:session_|artifact/)|artifact/|share/|chat/|project/)",
    # A share key in a link: after `?`, `&`, `#`, `;`, `/` or any other non-word character. An
    # encoded one (`%3Fsk=`, `sk%3D`) is found in the decoded line (`findings`).
    r"\bsk=[A-Za-z0-9_-]{8,}",
    # A workspace host, and any page of Slack's own host (`slack.com/archives/…`,
    # `slack.com/app_redirect?…`).
    r"\b[a-z0-9-]+\.slack\.com\b",
    r"(?<![a-z0-9.-])slack\.com/",
    r"\b(?:docs|drive)\.google\.com\b",
    r"\bnotion\.(?:so|site)\b",
    r"\bshare-md\.com\b",
    r"\btypefully\.com\b",
]

# The lines Claude Code signs its work with: the co-author trailer and the line that ends a
# description. Each is matched as a whole line, alone or with punctuation around it (a quote
# mark, a dash, emphasis, an emoji). A word before or after it makes the line pass: a sentence
# that names the line, or the line after a list number. The trailer is known by its address: a
# `Co-Authored-By:` line that ends in an `@anthropic.com` address is refused, whatever stands
# between the two. Case does not matter, nor how much whitespace separates the footer's words.
PUNCTUATION = r"[\W_]*"
ATTRIBUTION_PATTERNS = [
    re.compile(rf"^{PUNCTUATION}{line}{PUNCTUATION}$", re.IGNORECASE)
    for line in [
        r"co-authored-by:.*@anthropic\.com>?",
        r"generated\s+(?:with|by)\s+\[?claude\s+code\]?(?:\([^()\s]*\))?",
    ]
]


def patterns(extra):
    """The built-in patterns and those of `extra`, one per non-empty line, compiled."""
    lines = [line.strip() for line in extra.splitlines() if line.strip()]
    return [re.compile(pattern, re.IGNORECASE) for pattern in PRIVATE_PATTERNS + lines]


def findings(text, compiled):
    r"""(line number, matched text) for each match in `text`, in order. Lines are split on `\n`
    alone, as GitHub shows them. A pattern that finds nothing in a line is tried on the line
    percent-decoded, once and twice, so a link wrapped in another (`%2F` for `/`) is caught too."""
    found = []
    for number, line in enumerate(text.replace("\r\n", "\n").split("\n"), start=1):
        decoded_once = unquote(line)
        forms = [line, decoded_once, unquote(decoded_once)]
        for pattern in compiled:
            for form in forms:
                matches = [match.group(0) for match in pattern.finditer(form)]
                if matches:
                    found.extend((number, matched) for matched in matches)
                    break
    return found


def where(number):
    """Where line `number` of the title-blank-description text is, as the PR page shows it."""
    return "the title" if number == 1 else f"line {number - 2} of the description"


def annotation_text(text):
    """`text` escaped for a GitHub Actions workflow command, which unescapes `%25`, `%0D` and
    `%0A`, so the annotation shows the text as written."""
    return text.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")


def main():
    label = sys.argv[2] if len(sys.argv) == 3 and sys.argv[1] == "--label" else "the PR"
    text = sys.stdin.read()
    private = findings(text, patterns(os.environ.get("PRIVATE_TEXT_PATTERNS", "")))
    for number, matched in private:
        print(f"::error::{label}: {where(number)} holds `{annotation_text(matched)}`, which must not be published")
    attributions = findings(text, ATTRIBUTION_PATTERNS)
    for number, matched in attributions:
        print(f"::error::{label}: {where(number)} holds `{annotation_text(matched)}`, an agent's attribution, which must be removed")
    sys.exit(1 if private or attributions else 0)


if __name__ == "__main__":
    main()
