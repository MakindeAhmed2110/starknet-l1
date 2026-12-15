"""Tests of pr_commits.py. Run with `python3 -m unittest discover -s .github/scripts -p 'pr_commits_test.py'`."""

import json
import subprocess
import sys
import unittest
from pathlib import Path

import pr_commits

SCRIPT = Path(__file__).with_name("pr_commits.py")

TRAILER = "Co-Authored-By: Claude Fable 5.2 <noreply@anthropic.com>"
SIGNED = {"sha": "a1" * 20, "message": f"feat: x\n\nbody\n\n{TRAILER}"}
CLEAN = {"sha": "b2" * 20, "message": "docs: y\n\nCo-authored-by: Ada <ada@example.org>"}


class FindingsTest(unittest.TestCase):
    def test_a_trailer_is_found_with_its_commit_and_line(self):
        self.assertEqual(pr_commits.findings([CLEAN, SIGNED]), [(SIGNED["sha"], 5, TRAILER)])

    def test_commits_without_attribution_pass(self):
        self.assertEqual(pr_commits.findings([CLEAN]), [])


class MainTest(unittest.TestCase):
    def run_script(self, commits, *arguments):
        lines = "".join(json.dumps(commit) + "\n" for commit in commits)
        return subprocess.run([sys.executable, str(SCRIPT), *arguments], input=lines, capture_output=True, text=True)

    def test_main_exits_1_and_names_the_commit(self):
        result = self.run_script([CLEAN, SIGNED], "--count", "2", "--label", "PR #7")
        self.assertEqual(result.returncode, 1)
        self.assertEqual(
            result.stdout.splitlines(),
            [f"::error::PR #7: commit a1a1a1a1 holds `{TRAILER}` on line 5 of its message, "
             "an agent's attribution, which the squash commit would copy; reword the commit"],
        )

    def test_main_exits_0_on_clean_commits(self):
        result = self.run_script([CLEAN], "--count", "1")
        self.assertEqual((result.returncode, result.stdout), (0, ""))

    def test_main_exits_2_when_it_reads_no_commit(self):
        for count in ["0", "1"]:
            with self.subTest(count=count):
                result = self.run_script([], "--count", count, "--label", "PR #7")
                self.assertEqual((result.returncode, result.stdout),
                                 (2, f"::error::PR #7: 0 of its {count} commits were read, so it is not checked\n"))

    def test_main_exits_2_on_a_listing_shorter_than_the_pr_s_commits(self):
        # The listing stops at 250 commits: a clean part of a longer PR is no pass.
        result = self.run_script([CLEAN] * 250, "--count", "251", "--label", "PR #7")
        self.assertEqual((result.returncode, result.stdout),
                         (2, "::error::PR #7: 250 of its 251 commits were read, so it is not checked\n"))

    def test_main_refuses_to_run_without_the_count(self):
        result = self.run_script([CLEAN])
        self.assertEqual((result.returncode, result.stdout), (2, ""))


if __name__ == "__main__":
    unittest.main()
