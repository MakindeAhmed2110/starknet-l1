#!/usr/bin/env python3
"""Fails when a PR's title or description is longer than its word limit.

A PR is squash-merged with its title as the commit's subject and its description as its body, so
these limits keep `main`'s commit messages short. A word is a run of characters between
whitespace, so a link or `type(scope):` counts as one.

Usage: pr_length.py [--label NAME] < text, where the text is the title, a blank line, then the
description, as GitHub keeps them. Exits 1 and names each part over its limit.
"""

import sys

# Inclusive limits, in words: a title of at most 20, a description of at most 100.
MAX_TITLE_WORDS = 20
MAX_DESCRIPTION_WORDS = 100


def split(text):
    """(title, description) of the title-blank-description `text`."""
    title, _, description = text.replace("\r\n", "\n").partition("\n")
    return title, description


def word_count(text):
    return len(text.split())


def findings(text):
    """(part, words, limit) for each part of `text` over its limit: the title, then the description."""
    title, description = split(text)
    found = []
    for part, words, limit in [
        ("title", word_count(title), MAX_TITLE_WORDS),
        ("description", word_count(description), MAX_DESCRIPTION_WORDS),
    ]:
        if words > limit:
            found.append((part, words, limit))
    return found


def main():
    label = sys.argv[2] if len(sys.argv) == 3 and sys.argv[1] == "--label" else "the PR"
    found = findings(sys.stdin.read())
    for part, words, limit in found:
        print(f"::error::{label}: the {part} has {words} words; the limit is {limit}, since it becomes the squash commit's message")
    sys.exit(1 if found else 0)


if __name__ == "__main__":
    main()
