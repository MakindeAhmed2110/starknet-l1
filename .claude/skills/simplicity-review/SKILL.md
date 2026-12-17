---
name: simplicity-review
description: Review a Starknet L1 change for unnecessary complexity, work and public API surface. Use for author self-review before pushing a PR, when reviewing a PR, or when asked to simplify a diff, branch, PR, file or directory.
---

# Simplicity review

## Establish the scope

Identify the intended behavior and what must stay unchanged. For a PR, read its description
and full diff against its base. For a branch, compare from its merge base with the target.
For a file or directory, focus on the requested code. With no target, review staged and
unstaged changes and inspect relevant untracked files. For a pre-push review, include all
commits in the proposed PR and any local changes intended for it.

Read the affected functions, callers and tests. Use the repository's `.claude/rules/code-style.md`
and `.claude/rules/testing.md` to judge alternatives.

## Look for a smaller change

- What could be deleted while still meeting the goal? Identify unrelated edits and speculative
  options, layers or extension points. Check whether a standard operation or an existing helper
  already implements the same rule.
- Which code exists only to produce a shape this change chose? A hand-written implementation
  of a trait that can be derived (`Serialize`, `PartialEq`, `Ord`), a custom format, or a name
  that differs from the Rust one is such code. Where no client, stored record, peer or
  published document depends on the shape yet, take the shape the derive gives and delete the
  code. Keep an implementation that holds a secret out of the output, such as a redacting
  `Debug`.
- What does each abstraction protect? Keep a single-use helper that isolates a protocol step
  or enforces an invariant. Check callers and re-exports before suggesting narrower visibility.
- Trace ownership and work from caller to callee. Which clone, allocation or repeated pass can
  be avoided? For example, a clone that lets a task release a lock before awaiting may be needed.
- Can the test use a smaller fixture and still fail for the same regression? Check that names
  and comments describe the behavior after the change.

Check the proposed simplification against observable behavior, including failure paths,
wire and storage formats, resource bounds and constant-time handling of secrets. Discard
suggestions that weaken these guarantees or trade clarity for fewer lines. A format or output
shape that the change itself introduces is not one of these guarantees yet. It is a choice
under review.

## Report actionable findings

Limit findings to the requested scope. Omit matters of taste and issues already caught by
the configured lints. Give the file and line, the concrete benefit and the replacement.
For a small edit, show the exact code. For a larger change, identify what to remove and
where its remaining responsibility belongs. When the simpler form changes what a client sees,
report both forms, the simpler first, with what each costs. Say when there are no worthwhile
simplifications.

An author weighs these suggestions in a self-review. In a review bot's review of a PR each is
a finding like any other and blocks merge until its thread is resolved, so report only a
simplification worth holding the PR for. Report actual defects separately under
`reliability-review`.
