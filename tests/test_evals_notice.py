"""NOTICE carries the licence texts that the committed documents require."""

from __future__ import annotations

from evals import notice


def _manifest(licence: str) -> dict:
    return {
        "repos": {"o/r": {"copyright": "Copyright (c) 2020 Example"}},
        "documents": [
            {
                "committed": True,
                "license": licence,
                "genre": "vendor-docs",
                "source": {"repo": "o/r", "commit": "a" * 40},
            }
        ],
    }


def test_an_mit_repository_gets_its_copyright_line_and_the_permission_notice():
    text = notice.render(_manifest("MIT"))
    assert "Copyright (c) 2020 Example" in text
    assert (
        "The above copyright notice and this permission notice shall be included"
        in text
    )


def test_every_term_of_a_licence_expression_gets_its_text():
    text = notice.render(_manifest("CC-BY-4.0 AND Apache-2.0"))
    assert "Licence:   CC-BY-4.0 AND Apache-2.0" in text
    assert "Apache-2.0 terms" in text
    assert "https://creativecommons.org/licenses/by/4.0/legalcode" in text
    assert "MIT terms" not in text


def test_a_licence_that_needs_no_notice_adds_no_section():
    assert "terms\n" not in notice.render(_manifest("MIT-0"))
