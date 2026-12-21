---
name: reliability-review
description: "Use when reviewing a pull request, branch or diff of this repository (Starknet L1). Gives the repository's own review checks, each chosen by what the diff touches, such as transaction and header encodings, validity and execution rules, exact arithmetic on amounts and gas, stored records, undo of blocks, secret-holding types, parsing of untrusted bytes, peer messages, code style, the bridge's contracts and signer, changes to gates and instruction files, and anything private that must not be published."
---

# Reviewing a change to this repository

A change to this repository merges once the automated gates pass, so the reviewers and the tests
are the defence.
Apply the checks below on top of your usual review; they do not replace it.

1. Read `docs/agents/RELIABILITY_CHECKLIST.md`. For every row whose trigger matches the diff, check
   what the row asks. Report a check the change does not meet as a finding, and name the row.
   Rows whose trigger does not match are not findings.
2. `docs/agents/WORKING_DESIGN.md` is the protocol as the code implements it. A rule, formula,
   field, encoding or message that differs from it is a defect unless the same change updates
   it. Cite the item or section.
3. Tests follow `.claude/rules/testing.md`, which is the authority where this summary and it
   differ. Report a test that cannot fail, a test that was skipped, weakened or deleted without
   a stated reason, a test that retries until it passes, and a test that sleeps for a fixed time
   and then asserts that something happened. A fixed wait that shows something has not
   happened, with a comment saying so, is allowed.
4. Code follows `.claude/rules/code-style.md`, every section of it: naming, layout, simplicity
   and reuse, ownership, API design, types and errors, documentation, and the rest. Report a
   departure from a rule written there as a finding, whether or not it can cause a defect, and
   quote or name the rule. Look only at lines the change adds or modifies, except where the
   rule itself reaches further (a rename applied in one place and not another). A preference
   the file does not state is not a finding. Give one finding per rule and file, listing the
   lines, not one per line. Where the fix is a few lines, give it as a `suggestion` block.
5. The repository is published read-only, and each merged PR's title and description become its
   commit message. Report anything private in the diff, the title or the description, as row 11
   of the checklist lists.
6. A change under `bridge/` (Cairo contracts, a TypeScript signer) is held to the checklist's rows
   for the bridge and to `docs/agents/BRIDGE_DESIGN.md`. A call, record, state or field that the
   change adds or alters and that differs from the design item it implements is a defect unless
   the same change updates the item. Cite the item. Items 3 and 4 apply to it as the checklist's
   section on the bridge says.

Every finding, including one from your usual review, names what it rests on: a rule of this
repository (its file and section), a checklist row, an item of `docs/agents/WORKING_DESIGN.md`,
or another guide by name. A defect that no document states, such as a wrong result, a crash or a
race, says what goes wrong instead.

Read these files at the base of the change, not at its head. A change to any of them, to
`AGENTS.md`, to a CI workflow, to a gate script or to `deny.toml` is itself review material:
check that it does not make a check weaker for the code in the same change.
