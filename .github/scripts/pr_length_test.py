"""Tests of pr_length.py. Run with `python3 -m unittest discover -s .github/scripts -p 'pr_length_test.py'`."""

import subprocess
import sys
import unittest
from pathlib import Path

import pr_length

SCRIPT = Path(__file__).with_name("pr_length.py")


def words(count):
    return " ".join(["word"] * count)


class FindingsTest(unittest.TestCase):
    def test_a_title_at_the_limit_passes_and_one_word_more_fails(self):
        self.assertEqual(pr_length.findings(words(pr_length.MAX_TITLE_WORDS)), [])
        self.assertEqual(pr_length.findings(words(pr_length.MAX_TITLE_WORDS + 1)), [("title", 21, 20)])

    def test_a_description_at_the_limit_passes_and_one_word_more_fails(self):
        self.assertEqual(pr_length.findings("ci: x\n\n" + words(pr_length.MAX_DESCRIPTION_WORDS)), [])
        self.assertEqual(
            pr_length.findings("ci: x\n\n" + words(pr_length.MAX_DESCRIPTION_WORDS + 1)),
            [("description", 101, 100)],
        )

    def test_both_parts_over_are_both_found_title_first(self):
        text = words(21) + "\n\n" + words(101)
        self.assertEqual(pr_length.findings(text), [("title", 21, 20), ("description", 101, 100)])

    def test_the_description_s_words_do_not_count_toward_the_title(self):
        text = words(20) + "\r\n\r\n" + "\n".join(["a b c"] * 13)
        self.assertEqual(pr_length.findings(text), [])

    def test_a_link_markup_and_a_conventional_prefix_count_as_one_word_each(self):
        self.assertEqual(pr_length.word_count("feat(p2p): see [this](https://github.com/sigp/discv5)\t `x`"), 4)

    def test_empty_text_passes(self):
        self.assertEqual(pr_length.findings(""), [])


class MainTest(unittest.TestCase):
    def run_script(self, text, *arguments):
        return subprocess.run([sys.executable, str(SCRIPT), *arguments], input=text, capture_output=True, text=True)

    def test_main_exits_1_and_names_each_part_over(self):
        result = self.run_script(words(22) + "\n\n" + words(150) + "\n", "--label", "PR #7")
        self.assertEqual(result.returncode, 1)
        self.assertEqual(
            result.stdout.splitlines(),
            [
                "::error::PR #7: the title has 22 words; the limit is 20, since it becomes the squash commit's message",
                "::error::PR #7: the description has 150 words; the limit is 100, since it becomes the squash commit's message",
            ],
        )

    def test_main_exits_0_within_the_limits(self):
        result = self.run_script("ci: x\n\na short description\n")
        self.assertEqual((result.returncode, result.stdout), (0, ""))


if __name__ == "__main__":
    unittest.main()
