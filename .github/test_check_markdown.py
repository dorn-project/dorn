import importlib.util
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

ROOT = Path(__file__).parent
SPEC = importlib.util.spec_from_file_location("check_markdown", ROOT / "check-markdown.py")
checker = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(checker)


class MarkdownTest(unittest.TestCase):
    def setUp(self):
        self.text = checker.markdown(ROOT / "fixtures" / "markdown-check.md")

    def test_links(self):
        self.assertEqual(list(checker.links(self.text)), [
            "https://example.test/title",
            "https://example.test/path",
            "https://example.test/single",
            "https://example.test/parenthetic",
            "https://example.test/path with spaces",
            "https://example.test/with_(balanced_(parentheses))",
            "https://example.test/escaped(paren)",
            "https://example.test/reference path",
            "https://example.test/reference_(balanced)",
            "/README.md",
            "https://example.test/badge.svg",
            "/README.md",
        ])

    def test_heading_anchors(self):
        self.assertEqual(checker.anchors(self.text), {
            "visible-title", "reference-heading", "setext-with-markup", "setext-lower-level",
            "repeat", "repeat-1", "repeat-1-1", "repeat-2", "inline-code_name-text--punctuation",
        })
        self.assertIn((1, "Setext with _markup_"), list(checker.headings(self.text)))
        self.assertIn((2, "Setext lower level"), list(checker.headings(self.text)))

    def test_leading_horizontal_rule_preserves_body(self):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "page.md"
            path.write_text("---\n\n# Heading\n[broken](missing.md)\n---\n", encoding="utf-8")
            body = checker.markdown(path)
        self.assertEqual(list(checker.links(body)), ["missing.md"])
        self.assertIn("heading", checker.anchors(body))


if __name__ == "__main__":
    unittest.main()
