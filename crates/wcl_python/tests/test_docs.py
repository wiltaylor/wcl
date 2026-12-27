"""The example in the reference chapter and the one in the README run."""

import re
import subprocess
import sys
from pathlib import Path

import wcl

REPO = Path(__file__).parents[3]
PAGE = REPO / "docs/reference/pages/language/lang_python.wcl"


def test_reference_example(tmp_path: Path) -> None:
    (page,) = wcl.Document.from_file(PAGE).blocks()
    files = []
    transcripts = []
    for code in (b for b in page.blocks() if b.kind == "code"):
        source = code.get("source")
        if name := code.get("filename"):
            (tmp_path / name).write_text(source)
            files.append(name)
        elif source.startswith("$ python "):
            transcripts.append(source)
    assert "read.py" in files and "edit.py" in files
    assert len(transcripts) == 2
    for transcript in transcripts:
        command, _, expected = transcript.partition("\n")
        script = command.removeprefix("$ python ")
        done = subprocess.run(
            [sys.executable, script], cwd=tmp_path, capture_output=True, text=True
        )
        assert done.returncode == 0, done.stderr
        assert done.stdout == expected


def test_readme_example() -> None:
    text = (REPO / "crates/wcl_python/README.md").read_text()
    (example,) = re.findall(r"```python\n(.*?)```", text, re.DOTALL)
    exec(example, {})
