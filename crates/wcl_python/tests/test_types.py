"""The type hints agree with the module, and a type checker sees them."""

import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).parent


def python(*args: object, cwd: Path) -> subprocess.CompletedProcess[str]:
    command = [sys.executable, *map(str, args)]
    return subprocess.run(command, cwd=cwd, capture_output=True, text=True)


def test_stub_matches_the_module(tmp_path: Path) -> None:
    done = python("-m", "mypy.stubtest", "wcl", cwd=tmp_path)
    assert done.returncode == 0, done.stdout + done.stderr


def test_typed_program_passes_mypy_and_runs(tmp_path: Path) -> None:
    sample = HERE / "typing_sample.py"
    done = python("-m", "mypy", "--strict", sample, cwd=tmp_path)
    assert done.returncode == 0, done.stdout + done.stderr
    done = python(sample, cwd=tmp_path)
    assert done.returncode == 0, done.stderr


def test_mypy_refuses_a_wrong_program(tmp_path: Path) -> None:
    wrong = tmp_path / "wrong.py"
    wrong.write_text("import wcl\nwcl.Document.from_string(1).nothing()\n")
    done = python("-m", "mypy", "--strict", wrong, cwd=tmp_path)
    assert done.returncode == 1
    assert "arg-type" in done.stdout and "attr-defined" in done.stdout
