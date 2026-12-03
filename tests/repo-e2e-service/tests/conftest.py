"""Fixtures that hand a journey a real copy of the committed tree.

The hooks and fixtures are `journey_session`'s, which every project of the
end-to-end tier takes; this file makes them this project's.
"""

from __future__ import annotations

from journey_session import (
    gate_copy as gate_copy,
)
from journey_session import (
    host_service_manager as host_service_manager,
)
from journey_session import (
    no_ambient_gate_base as no_ambient_gate_base,
)
from journey_session import (
    no_ambient_host_independence as no_ambient_host_independence,
)
from journey_session import (
    pytest_cmdline_main as pytest_cmdline_main,
)
from journey_session import (
    pytest_collectreport as pytest_collectreport,
)
from journey_session import (
    pytest_runtest_logreport as pytest_runtest_logreport,
)
from journey_session import (
    pytest_sessionfinish as pytest_sessionfinish,
)
from journey_session import (
    pytest_terminal_summary as pytest_terminal_summary,
)
from journey_session import (
    shared_venv as shared_venv,
)
from journey_session import (
    worker_count,
)

pytest_xdist_auto_num_workers = worker_count("repo-e2e-service")
