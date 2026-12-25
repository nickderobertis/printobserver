"""The builds the `lint` job makes of every test target fail on code only they compile.

A test support helper only a feature-gated test calls is dead code in every
other test binary compiling that support module, and only a build naming no
feature sees it. The real recipes are driven here, through the committed
`justfile`, over a workspace of that shape: each refuses the helper, and
passes once the helper carries the feature its caller does.
"""

import os
import shutil
import sys
from pathlib import Path

import pytest
from measure import ROOT
from repo_checks import expect
from repo_checks.parsing import jobs_of, load_workflow, steps_of
from repo_checks.shell import run

# The recipes that build every test target in the release budget's two
# configurations, each of which the `lint` job runs as a step of its own.
RECIPES = ("build-workspace-tests", "build-workspace-tests-without-debug-assertions")
GATE = '    #[cfg(feature = "responder")]\n'
HELPER = "    pub fn taken(self) -> u8 {\n        self.0\n    }\n"
# A crate whose one support module two test binaries compile, and whose helper
# only the feature-gated one calls: the shape that broke the release.
WORKSPACE = {
    "Cargo.toml": '[workspace]\nmembers = ["server"]\nresolver = "2"\n',
    "server/Cargo.toml": (
        '[package]\nname = "server"\nversion = "0.1.0"\nedition = "2021"\n\n'
        "[features]\nresponder = []\n\n"
        '[[test]]\nname = "journeys"\nrequired-features = ["responder"]\n'
    ),
    "server/src/lib.rs": "",
    "server/tests/api.rs": (
        "mod support;\n\n#[test]\nfn answers() {\n"
        "    assert_eq!(support::Scripted::new(1).status(), 1);\n}\n"
    ),
    "server/tests/journeys.rs": (
        "mod support;\n\n#[test]\nfn looks() {\n"
        "    let scripted = support::Scripted::new(1);\n"
        "    assert_eq!(scripted.status(), scripted.taken());\n}\n"
    ),
    "server/tests/support/mod.rs": (
        "#[derive(Clone, Copy)]\npub struct Scripted(u8);\n\nimpl Scripted {\n"
        "    pub fn new(status: u8) -> Self {\n        Self(status)\n    }\n\n"
        "    pub fn status(self) -> u8 {\n        self.0\n    }\n\n" + HELPER + "}\n"
    ),
}
# Variables that would build the workspace somewhere else, or refuse a warning
# the recipe itself let pass.
FOREIGN = ("CARGO_", "RUSTFLAGS", "RUSTUP_TOOLCHAIN", "LLVM_PROFILE_FILE")
KEPT = ("CARGO_HOME",)


@pytest.fixture
def workspace(tmp_path: Path) -> Path:
    """The workspace, carrying the committed `justfile` and toolchain pin."""
    root = tmp_path.resolve()
    for name, text in WORKSPACE.items():
        (root / name).parent.mkdir(parents=True, exist_ok=True)
        (root / name).write_text(text, encoding="utf-8")
    for name in ("justfile", "rust-toolchain.toml"):
        shutil.copy2(ROOT / name, root / name)
    return root


def environment() -> dict[str, str]:
    """This host's, with nothing in it that decides what a build does."""
    return {
        name: value
        for name, value in os.environ.items()
        if name in KEPT or not name.startswith(FOREIGN)
    }


def lint_job_builds() -> list[str]:
    """The workspace builds the committed `lint` job runs on every pull request."""
    lint = jobs_of(load_workflow(ROOT / ".github" / "workflows" / "ci.yml"))["lint"]
    return [
        command.removeprefix("just ")
        for step in steps_of(lint)
        if (command := str(step.get("run", "")).strip()).startswith("just build-workspace-tests")
        and "if" not in step
        and not step.get("continue-on-error")
    ]


def test_the_lint_job_runs_both_builds_on_every_pull_request() -> None:
    """Neither is conditional, and neither may fail without failing the job."""
    expect.equal(lint_job_builds(), list(RECIPES))


@pytest.mark.skipif(
    sys.platform != "linux", reason="the `lint` job, on Linux, is the one caller of these recipes"
)
@pytest.mark.parametrize("recipe", RECIPES)
def test_a_helper_only_a_feature_gated_test_calls_fails_the_build(
    recipe: str, workspace: Path
) -> None:
    """Refused as it stands, though its own feature's build passes; accepted once gated."""
    under = environment()
    expect.passing(run(["cargo", "generate-lockfile", "--offline"], cwd=workspace, env=under))
    expect.passing(
        run(
            ["cargo", "test", "--no-run", "--locked", "--features=responder", "--test=journeys"],
            cwd=workspace,
            env={**under, "RUSTFLAGS": "-D warnings"},
        ),
        describing="the build naming the feature, which is why nothing else sees the helper",
    )

    expect.failing(
        run(["just", recipe], cwd=workspace, env=under), naming="method `taken` is never used"
    )

    support = workspace / "server" / "tests" / "support" / "mod.rs"
    support.write_text(
        support.read_text(encoding="utf-8").replace(HELPER, GATE + HELPER), encoding="utf-8"
    )
    expect.passing(
        run(["just", recipe], cwd=workspace, env=under),
        describing=f"`just {recipe}` over the helper gated as its caller is",
    )
