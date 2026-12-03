"""This project's own worker share; everything else comes from the suite it is nested in.

The fixtures, the stand-in program and the coverage hooks are
`tools/release-artifacts/tests/conftest.py`'s, which pytest applies to this
directory too. Only `-n auto` is this project's own, because it is a suite of
its own that `repo_checks.workers` shares the host with the others.
"""

from __future__ import annotations

from pathlib import Path

import pytest
from repo_checks import workers

REPO_ROOT = Path(__file__).resolve().parents[4]


@pytest.hookimpl(tryfirst=True, optionalhook=True)
def pytest_xdist_auto_num_workers(config: pytest.Config) -> int:
    """What `-n auto` means for this suite on this host, said once before it starts."""
    del config
    return workers.chosen(workers.Suite("release-artifacts-program", "test"), REPO_ROOT)
