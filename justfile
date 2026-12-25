# printobserver — one command surface. `just --list` is the index.
#
# `just check` is the whole gate: it invokes every tier `repo-policy.toml`
# declares, the end-to-end tier included. Nothing here is a placeholder.

set shell := ["bash", "-euo", "pipefail", "-c"]

# `repo_checks` is a plain package rather than a distribution, so that no
# hand-maintained version string enters the tree. This is how the recipes and
# the graph targets reach it.
#
# `TOOL_PACKAGES` is the one list, written with `:`; the export joins it with
# the separator the interpreter on this host reads. A Windows interpreter splits
# a search path on `;` and reads a `:`-joined one as a single entry that names
# nothing, so without this every recipe reaching `repo_checks` fails there
# before doing anything. The separator is exported too, for a recipe that puts
# one more entry in front of the path.
TOOL_PACKAGES := "tools/repo-checks/src:tools/contract-codegen/src:tools/release-artifacts/src"
export PATH_SEPARATOR := if os_family() == "windows" { ";" } else { ":" }
export PYTHONPATH := replace(TOOL_PACKAGES, ":", PATH_SEPARATOR)

# Nx loads its plugins in the process that runs it rather than in one worker
# process each. A worker exits when ten seconds pass between connecting and
# being sent its plugin to load, and a daemonless Nx host sends that from a main
# thread it first blocks on its native process-metrics collector, whose
# constructor reads every process on the machine. On a busy Windows runner that
# read outlasts the ten seconds, and the tier fails before running anything.
# This workspace declares no plugin of its own, so there is nothing for a
# worker to isolate; every Nx a recipe starts, and every one those start,
# inherits this.
export NX_ISOLATE_PLUGINS := "false"

PRUNE_SUPERSEDED_VERSION := "0.1.1"

# Show the command surface.
default:
    @just --list

# Bring a clean clone to a state in which the gate runs.
bootstrap:
    uv run -q python -m repo_checks check-justfile
    rustup show active-toolchain
    cargo fetch --locked
    just install-pool-maintenance
    uv sync
    just node-modules
    uv run -q python -m repo_checks install-tools
    uv run -q python -m repo_checks install-hooks

# Set the Windows jobs' temp before bootstrap, and clean only its scratch: on
# x86 a directory of the runner's scratch drive, and on ARM, whose runner has
# none, one on a trusted Dev Drive the script mounts there first.
# Validate before Git's Windows bash can discard carriage returns.
runner-temp action="setup" drive="D:\\" fallback="":
    @: {{assert(drive == replace(replace(drive, "\r", ""), "\n", ""), "Paths must contain no line breaks. Supply a single-line path.")}}{{assert(fallback == replace(replace(fallback, "\r", ""), "\n", ""), "Paths must contain no line breaks. Supply a single-line path.")}}; \
    if [ "${PRINTOBSERVER_PLATFORM:-}" != "windows-x86_64" ] && \
    [ "${PRINTOBSERVER_PLATFORM:-}" != "windows-aarch64" ]; then exit 0; fi; \
    if ! command -v pwsh >/dev/null 2>&1; then \
    echo 'pwsh is not on PATH; install PowerShell Core or restore pwsh to PATH, then retry just runner-temp.' >&2; exit 1; \
    fi; \
    pwsh -NoProfile -File scripts/runner-temp.ps1 -Action {{quote(action)}} -DriveRoot {{quote(drive)}} {{if fallback == "" { "" } else { "-Fallback " + quote(fallback) }}}

# Install the tools `repo-policy.toml` declares, skipping any already on PATH
# at the release it holds them at, and replacing any at another. A tool it
# declares `bootstrap = false` is installed only when named: `just install-tools
# gh`.
install-tools *TOOL:
    uv run -q python -m repo_checks install-tools {{TOOL}}

# Install GitHub CLI at VERSION from that release's own archive, verified against
# the checksums file the release publishes, into ~/.local/bin. The job that runs
# `test-skill-install` passes the release `just tool-version gh` reads.
install-gh VERSION:
    uv run -q python -m repo_checks install-gh {{quote(VERSION)}}

# The release `repo-policy.toml` holds TOOL at, as `version=<release>`.
#
# What a workflow installing TOOL prebuilt through a step of its own rather than
# through `install-tools` appends to `GITHUB_OUTPUT` and installs, so that
# release is written in one place and a bump is one edit.
tool-version TOOL:
    @uv run -q python -m repo_checks tool-version {{quote(TOOL)}}

# The full gate: every tier `repo-policy.toml` declares, end-to-end included,
# at one tier. `affected`, the default, runs each graph tier over the projects
# this change can reach, against an explicitly derived base commit; `all` is the
# full sweep over every project. `repo_checks.gate_tier` decides which projects
# a tier reaches and says why before it runs. The repository-level steps — the
# coverage floors, the Windows-target lint, the workflow lint and the repository
# checks — run whichever tier it is.
#
# Off Windows the end-to-end tier starts beside the test tier rather than after
# every other one: what it reads of this tree's build, its graph target builds
# first, so the gate's two longest tiers overlap. Both are waited out whatever
# either answers, so a run reports every failure of both, and fails if either
# failed. On Windows it runs last, as the other tiers do in turn: beside each
# other on a 4-processor Windows runner they only slow both down, and load
# Nx's plugin workers past the time they are given to start. Continuous
# integration runs this same work in two halves, `just ci-lint` once and `just
# ci-test` on every platform.
check tier="affected":
    just format-check {{quote(tier)}}
    just lint {{quote(tier)}}
    just typecheck {{quote(tier)}}
    status=0; if {{E2E_BESIDE_TESTS}}; then \
    just test-e2e {{quote(tier)}} & e2e=$!; \
    fi; \
    just test {{quote(tier)}} && \
    just coverage {{quote(tier)}} && \
    just build {{quote(tier)}} && \
    just lint-workflows && \
    just check-repo || status=$?; \
    if {{E2E_BESIDE_TESTS}}; then wait "$e2e" || status=$?; \
    elif [ "$status" = 0 ]; then \
    just test-e2e {{quote(tier)}} || status=$?; \
    fi; \
    exit "$status"

# Whether `just check` starts the end-to-end tier beside the test tier: `true`
# everywhere but Windows, for the reason the recipe above gives.
E2E_BESIDE_TESTS := if os_family() == "windows" { "false" } else { "true" }

# Whether `just ci-measured` starts the end-to-end tier beside the test tier: as
# `E2E_BESIDE_TESTS`, and only on a host of four processors or more. On the
# 3-processor macOS runner the two tiers beside each other load it past what the
# per-project timing budgets the test tier checks can be measured under.
CI_E2E_BESIDE_TESTS := if num_cpus() =~ '^[0-3]$' { "false" } else { E2E_BESIDE_TESTS }

# The project tag `repo-policy.toml`'s `[gate] platform_independent_tag`
# declares, spelled as `just check-repo`'s `project-tags` holds it.
PLATFORM_INDEPENDENT := "platform:independent"
# The other side of that tag: every project carrying none of it.
PLATFORM_DEPENDENT := "!" + PLATFORM_INDEPENDENT

# The `lint` job's half of the gate, run once, on Linux: the formatters, the
# linters and the type checkers over the tier's projects, the Windows-target
# lint, the workflow lint and the repository checks, and the measured tiers
# (`ci-measured`) over the tier's projects tagged `platform:independent`, whose
# suites exercise nothing a platform changes. With `just ci-test` it runs every
# tier `just check` does, each project's once.
ci-lint tier="affected":
    just format-check {{quote(tier)}}
    just lint {{quote(tier)}}
    just typecheck {{quote(tier)}}
    just ci-measured {{quote(PLATFORM_INDEPENDENT)}} lint {{quote(tier)}}
    just lint-workflows
    just check-repo

# One platform's `test` job's half of the gate: the measured tiers
# (`ci-measured`) over the tier's projects not tagged `platform:independent`,
# and the printer integration tier beside its end-to-end tier, against the
# OctoPrint the job's `octoprint-up` step started.
ci-test tier="affected":
    just ci-measured {{quote(PLATFORM_DEPENDENT)}} "${PRINTOBSERVER_PLATFORM:-host}" {{quote(tier)}} true

# The project tag every project measuring a timing budget carries: the side of
# a tier `just ci-measured` measures alone, before it starts anything else.
TIMED := "type:budget"

# The `test` tier with its coverage, the `build` tier and the end-to-end tier
# over one side of a project tag (`gate_tier`'s `PRINTOBSERVER_GATE_PROJECTS`):
# SIDE is the tag, or the tag with `!` in front for the projects carrying none
# of it. The end-to-end tier starts beside the test tier where
# `CI_E2E_BESIDE_TESTS` says so, and both are waited out whatever either
# answers. The side's `TIMED` projects are tested first, alone, because a
# wall-time budget their tests record beside other work is a figure of that
# work's load rather than of the code: `gcode-index-seconds` read 3.0 to 5.3 s
# beside the end-to-end tier on Linux, and 5.1 s beside the other crates' tests
# on Windows, against 1.2 to 1.9 s alone, over a 5 s line.
# The Rust floor is ruled on here; the Python data is kept under
# `coverage-data/<KEEP>`, because a source and the tests measuring it can sit
# on the two sides, and the `budgets` job rules on the floor over each
# platform's combined halves (`coverage-combine`).
# With INTEGRATION `true`, `ci-integration` starts once the test tier and the
# build are done, beside what remains of the end-to-end tier, and is waited out
# with it: the integration tier mostly waits on the virtual printer's own time,
# and run after the end-to-end tier it was 726 of windows-aarch64's 3608 s.
ci-measured side keep tier="affected" integration="false":
    status=0; export PRINTOBSERVER_GATE_PROJECTS={{quote(side)}}; \
    export PRINTOBSERVER_COVERAGE_KEEP="coverage-data/"{{quote(keep)}}; \
    PRINTOBSERVER_GATE_PROJECTS="$PRINTOBSERVER_GATE_PROJECTS,"{{quote(TIMED)}} \
    just test {{quote(tier)}} || status=$?; \
    tested="$PRINTOBSERVER_GATE_PROJECTS,!"{{quote(TIMED)}}; \
    if {{CI_E2E_BESIDE_TESTS}}; then \
    just test-e2e {{quote(tier)}} & e2e=$!; \
    fi; \
    PRINTOBSERVER_GATE_PROJECTS="$tested" just test {{quote(tier)}} && \
    just coverage {{quote(tier)}} && \
    just build {{quote(tier)}} || status=$?; \
    if [ {{quote(integration)}} = true ]; then just ci-integration & integrated=$!; fi; \
    if {{CI_E2E_BESIDE_TESTS}}; then wait "$e2e" || status=$?; \
    elif [ "$status" = 0 ]; then \
    just test-e2e {{quote(tier)}} || status=$?; \
    fi; \
    if [ {{quote(integration)}} = true ]; then wait "$integrated" || status=$?; fi; \
    exit "$status"

# The printer integration tier as a `test` job runs it, from `ci-measured`:
# every project's tier but the clients', then the release program the clients'
# worlds carry, then theirs. The end-to-end tier's install journeys build that
# same program meanwhile, under the cargo lock the preparation then waits on, so
# the projects needing none no longer wait the build out: on windows-x86_64 the
# tier started 12 minutes into the end-to-end tier for it (run 44982385451).
# Every part runs whichever failed before it, as one Nx run runs every task.
ci-integration:
    status=0; \
    just test-integration --exclude={{CLIENT_WORLDS}} || status=$?; \
    just release-program && just test-integration --projects={{CLIENT_WORLDS}} || status=$?; \
    exit "$status"

# The integration projects whose journeys stand a supervisor up over the release
# program, through `release_artifacts world`: the three clients.
CLIENT_WORLDS := "printobserver-sdk,printobserver-sdk-python-integration,printobserver-sdk-node-integration"

# Every test target of the workspace, built as the release pull request's
# maintenance budget builds them, and none of it run: every crate at once and
# with no feature named, instrumented, a warning failing the build. Each crate's
# own `test` and `lint` targets name the features its tests need, so this is the
# one build of a pull request that sees what those features hide, such as a
# support helper only a feature-gated journey calls. `pool-maintenance/measure.py`
# builds through this recipe and the next, so the `lint` job's steps and that
# budget cannot come to build different things. The flags are the ones CI's
# toolchain action exports, spelled alike so both share one build of the
# dependencies.
build-workspace-tests $RUSTFLAGS="-D warnings":
    cargo llvm-cov nextest --workspace --locked --no-report --no-tests=pass -E 'none()'

# The same build in the budget's other configuration, whose test targets compile
# with `cfg(debug_assertions)` off and so can fail where the first build passes.
build-workspace-tests-without-debug-assertions:
    CARGO_PROFILE_DEV_DEBUG_ASSERTIONS=false just build-workspace-tests

# What one `warm.yml` leg compiles into the cache its platform's `test` job
# restores: every project's tests not tagged `platform:independent` and its
# build, the test binaries of every Rust project's printer integration tier —
# its `compile-integration` target, the tier's own build with `--no-run`, so no
# printer is needed and no test runs — the release build of the program the
# end-to-end tier's install journeys make, and on `linux-x86_64` the lints and
# the workspace test builds the `lint` job runs, which restores that platform's
# cache too.
ci-warm:
    PRINTOBSERVER_GATE_PROJECTS={{quote(PLATFORM_DEPENDENT)}} just test all
    PRINTOBSERVER_GATE_PROJECTS={{quote(PLATFORM_DEPENDENT)}} just build all
    just node-modules
    bunx nx run-many -t compile-integration --output-style=stream
    cargo build --release --locked -p printobserver
    if [ "${PRINTOBSERVER_PLATFORM:-}" = linux-x86_64 ]; then \
    just lint all && just build-workspace-tests && \
    just build-workspace-tests-without-debug-assertions; fi

# The Python floor over each platform's whole gate, from the halves the `lint`
# and `test` jobs kept: under DIRECTORY, `lint`'s data and each platform's, which
# the `budgets` job downloads. Each platform's data is combined with `lint`'s and
# reported at `repo-policy.toml`'s floor, leaving out the lines its hosts never
# reach, as that platform's own report of every project's tests would.
coverage-combine directory:
    uv run -q python -m repo_checks coverage-combine {{quote(directory)}}

# The `budgets` job: the onebudgetspec check of this run's `ci-check-time` and
# `ci-job-count`, the root `budgets.yaml`'s two lines over a pull-request run,
# read off the run's recorded jobs. Over either it fails, on a pull request. The
# report is saved whatever the verdict, for the job to upload.
ci-budgets:
    uv run -q python -m repo_checks ci_budgets --save-results budget-reports/ci-run.json

# The `budgets` job's other line: the root `budgets.yaml`'s `crate-package-bytes`,
# every publishable crate packaged and the largest held under crates.io's upload
# limit. Over it fails on every event, because the registry refuses the release.
# The report is saved whatever the verdict, for the job to upload.
crate-package-budget:
    uv run -q python -m repo_checks crate_package_budget --save-results budget-reports/crate-package.json

# `all` on the release pull request, `affected` on any other pull request and
# on a push to the base branch, off the event the forge started the run with:
# what `just budgets-release-pr` tells the release pull request apart by.
gate-tier:
    @uv run -q python -m repo_checks.gate_tier select

# Install the workspace's JavaScript dependencies, exactly as `bun.lock` describes.
#
# Every recipe that reaches Nx runs this first, because `bunx nx` fails outright
# in a clone that has never been bootstrapped — and every publication of this
# repository is made from a clone cut fresh for it, which no one runs `just
# bootstrap` in. So a tier installs what it needs rather than requiring a person
# to run it in a directory nothing hands them.
#
# The install is the locked one: it can neither resolve nor record anything
# `bun.lock` does not already describe, and it reports `no changes` without
# reinstalling when the tree already matches. Only the JavaScript side needs
# this, because `uv run` syncs its own environment on every invocation.
node-modules:
    bun install --frozen-lockfile

# Rewrite every project's sources in its language's canonical format.
format:
    just node-modules
    bunx nx run-many -t format --output-style=stream

# Refuse a source file that is not in its language's canonical format.
format-check tier="affected":
    just node-modules
    uv run -q python -m repo_checks.gate_tier run {{quote(tier)}} format-check

# Lint every project with its language's linter, failing on any finding — and
# every crate once more for the Windows target on a Unix host, so a finding in
# `cfg(windows)` code is reported here rather than by a Windows runner.
lint tier="affected":
    just node-modules
    uv run -q python -m repo_checks.gate_tier run {{quote(tier)}} lint
    uv run -q python -m repo_checks lint-windows-target

# Type-check every project with its language's type checker — every Python
# project for this host and for each platform `repo-policy.toml` declares, so a
# defect `sys.platform` hides from this host is reported here rather than by a
# runner of that platform.
typecheck tier="affected":
    just node-modules
    uv run -q python -m repo_checks.gate_tier run {{quote(tier)}} typecheck

# Run the tier's projects' tests, recording coverage as they run, and the
# budgets those tests record the figures of: `github-workflows`' two macOS
# scheduling bounds, read off the telemetry its own test target writes, so they
# run wherever a change reaches the workflows or their policy and nowhere else.
# A change reaching any crate runs every project that measures one, because the
# Rust floor `just coverage` holds the run to is over every crate.
test tier="affected":
    just node-modules
    cargo llvm-cov clean --workspace
    uv run -q coverage erase
    uv run -q python -m repo_checks.gate_tier run {{quote(tier)}} test budgets

# Fail the build below the coverage floors `repo-policy.toml` records: over every
# project for `all`, and for `affected`, at the same floors, over every crate
# where the change reaches one and the Python sources of the projects it reaches.
coverage tier="affected":
    just node-modules
    uv run -q python -m repo_checks coverage --tier {{quote(tier)}}

# Build the tier's projects that produce an artifact.
build tier="affected":
    just node-modules
    uv run -q python -m repo_checks.gate_tier run {{quote(tier)}} build

# Regenerate the three clients from the checked-in contract schemas.
#
# The generator writes in place, so running this over a tree already carrying
# what the schemas write changes nothing. `just check-repo` refuses a tree in
# which a generated client differs from what it writes, which is what makes
# three copies of one contract safe to have.
generate-clients:
    just node-modules
    uv run -q python -m contract_codegen write

# Build every artifact this repository publishes, into `dist/`.
#
# The three clients a dependent takes as a dependency, and the three
# alternative routes an end user gets the `printobserver` program by. Every one
# carries the version release automation wrote into the workspace, because no
# manifest in this tree carries one.
build-artifacts:
    uv run -q python -m release_artifacts build-all

# Publish every built artifact to the registry its own consumers install from.
#
# Run by release automation after `just build-artifacts`, never by hand. Each
# registry is authenticated by an API token carried in a repository secret,
# which `gh-secrets.json` is the authoritative list of.
publish-artifacts:
    uv run -q python -m release_artifacts publish

# Take each shipped artifact the way its own consumer takes it, and prove it.
#
# One recipe per artifact, because the six are separable and a reader chasing a
# failure wants the one that failed. Each builds from the committed tree,
# installs into a throwaway environment holding no copy of these sources, and
# then proves what it installed: a client by its own committed smoke check
# against a real supervisor, a route by the program it put on a path reporting
# its own version. The three routes are installed with a PATH holding no Rust
# toolchain at all, which is the whole reason they carry a program already
# built for the platform.
#
# These are a change's own proof of what it built, and the end-to-end tier is
# what runs them. No continuous-integration job runs one: a job proving a
# shipped artifact takes it from its registry, with the `prove-registry-*`
# recipes below, and `just check-repo` refuses a job running one of these.
prove-client-rust:
    uv run -q python -m release_artifacts prove --target crate:printobserver-sdk --into dist/proof/client-rust

prove-client-python:
    uv run -q python -m release_artifacts prove --target pypi:printobserver-sdk --into dist/proof/client-python

prove-client-node:
    uv run -q python -m release_artifacts prove --target npm:@printobserver/sdk --into dist/proof/client-node

prove-route-pypi:
    uv run -q python -m release_artifacts prove --target pypi:printobserver-cli --into dist/proof/route-pypi

prove-route-npm:
    uv run -q python -m release_artifacts prove --target npm:printobserver-cli --into dist/proof/route-npm

prove-route-script:
    uv run -q python -m release_artifacts prove --target release:printobserver --into dist/proof/route-script

# Prove what `just build-artifacts` left in `dist/` — and the release program it
# built, which this never builds again — before release automation
# publishes it: those files rather than a rebuild of them. `dist/` is held to
# the release contract — every artifact this platform owes, at the workspace's
# version, tagged for this platform, each route carrying the one program the
# build produced, whose own header names this platform's processor — and then
# each route and client is installed from its file and run, a client by its own
# smoke check against that program. The release workflow's macOS cell runs it;
# what it installs goes under `.just-tmp`, never into the `dist/` it uploads.
prove-built-artifacts:
    @uv run -q python -m release_artifacts prove-built --dist dist --into .just-tmp/built-proof

# Install the built program as the launchd service with the committed installer,
# load it with the activation command AGENTS.md states, read it back from
# launchd and unload it. A launchd host's alone, through a password-free `sudo`.
prove-built-service:
    @uv run -q python -m release_artifacts prove-service

# Prove one shipped artifact against what its own registry actually serves.
#
# One recipe per artifact, because the three routes are alternatives, the three
# clients are separable, and a reader chasing a failure wants the one that
# failed. PRINTOBSERVER_PROOF_VERSION names the version to prove and
# PRINTOBSERVER_PROOF_REGISTRIES points every registry somewhere other than the
# real ones; each exits zero only on a pass. A client is taken from its
# registry and its own smoke check runs against the supervisor the same
# release's asset carries, so nothing a proof here reaches is a build of this
# tree — which is why these, and not the `prove-client-*` and `prove-route-*`
# recipes above, are what a continuous-integration job runs.
#
# `@` because a proof that passed is ONE line — which version was proven, where
# it came from, what installed it and what the program said — and the echoed
# command line beside it is the only other thing such a run would print. A
# failing proof still prints its whole report, and `just` still names the recipe
# that failed, so nothing a reader chasing a failure needs is behind the echo.
prove-registry-pypi:
    @uv run -q python -m release_artifacts prove --registry --target pypi:printobserver-cli --into dist/proof/registry-pypi

prove-registry-npm:
    @uv run -q python -m release_artifacts prove --registry --target npm:printobserver-cli --into dist/proof/registry-npm

prove-registry-script:
    @just probe-registries
    @uv run -q python -m release_artifacts prove --registry --target release:printobserver --into dist/proof/registry-script

# Every target `release-targets.toml` declares, asked of its real registry
# through the committed probe, failing on any it cannot answer for — each must
# answer a version or no release, never not answered: the reconciliation of the
# probe's reading of crates.io, PyPI, npm and GitHub against the producers
# themselves. `prove-registry-script` calls it, so it runs
# wherever the registry install-path proof runs and nowhere in the gate.
probe-registries:
    @uv run -q python -m repo_checks probe-registries

prove-registry-client-rust:
    @uv run -q python -m release_artifacts prove --registry --target crate:printobserver-sdk --into dist/proof/registry-client-rust

prove-registry-client-python:
    @uv run -q python -m release_artifacts prove --registry --target pypi:printobserver-sdk --into dist/proof/registry-client-python

prove-registry-client-node:
    @uv run -q python -m release_artifacts prove --registry --target npm:@printobserver/sdk --into dist/proof/registry-client-node

# Which release the release-time run at COMMIT cut, as `version=<version>`.
#
# The one line the release-time job publishes its output from, so that the one
# concrete version reaches all three route proofs rather than each of them
# resolving "the newest" for itself. A run that cut no release — every push
# finding nothing unreleased — answers an empty field, and that is what those
# jobs are gated on. Needs a checkout carrying the commit and its tags.
release-version COMMIT ROOT:
    @uv run -q python -m release_artifacts released --commit {{quote(COMMIT)}} --root {{quote(ROOT)}}

# What the publishing job released, as `released=<tag>...`, read off ANSWER.
#
# ANSWER is the file `release-plz release --output json` wrote: the version and
# tag of every package it released, and `{"releases":[]}` where it released
# none — which is every ordinary push under `release_always`, and the program
# exits zero either way. The artifact build and the artifact publish are gated
# on this field being non-empty rather than on that exit status, because the
# Python and JavaScript registries refuse a version they already serve, and a
# publish on a push that cut nothing turns `main` red. An answer that is not
# that program's is refused rather than read as "none": a publish skipped over
# an unreadable answer is a release nobody can install and nothing reported.
release-answer ANSWER:
    @uv run -q python -m release_artifacts answered --answer {{quote(ANSWER)}}

# Arm auto-merge on the release pull request named in ANSWER, and nothing else.
#
# ANSWER is the file `release-plz release-pr --output json` wrote: the pull
# request it just opened or refreshed, or none. That pull request is armed to
# squash-merge through `gh`, under whatever token `GH_TOKEN` carries, so the
# forge merges it once its required checks pass and the release follows with no
# person acting. It cannot loop: the `chore(...): release` commit that merge
# leaves is not a type `release-plz.toml`'s `release_commits` releases on. A
# refusal fails naming the pull request, rather than leaving it blocked in
# silence.
release-pr-arm ANSWER:
    @uv run -q python -m release_artifacts arm-release-pr --answer {{quote(ANSWER)}}

# Say on the forge that the release path on `main` is broken, naming RUN.
#
# JOBS are the release workflow's jobs as `<job>=<result>`, as the forge
# reports each. The first failing run opens one issue labelled `release-broken`;
# every failing run after it comments on that issue, naming the run and the
# jobs that failed. Speaks GitHub's API at `GITHUB_API_URL`, for
# `GITHUB_REPOSITORY`, under `GITHUB_TOKEN` — what the forge hands every step.
release-broken RUN +JOBS:
    @uv run -q python -m release_artifacts release-broken --run-url {{quote(RUN)}} {{prepend("--job ", JOBS)}}

# Close the open `release-broken` issue, naming RUN as the run that succeeded.
#
# Nothing is asked of the forge but the read where no such issue is open.
release-mended RUN:
    @uv run -q python -m release_artifacts release-mended --run-url {{quote(RUN)}}

# Which release a hand-dispatched run publishes, as `released=<tag>`, off TAG.
#
# The same line `release-answer` prints for a cut release, so the artifact
# build and the artifact publish are gated on one field whichever way the run
# was started. TAG is an existing release tag, `v<version>`; ROOT is a checkout
# carrying it — the whole history and its tags, which `fetch-depth: 0` gives
# and a shallow checkout does not; RECORD is where the one `version=<version>`
# line `release-version` prints is written, for the install-path proof to read
# after the run; and REF is the ref the run was started on, which must be the
# base branch `repo-policy.toml` declares, because that is where the publisher
# and the secrets it runs with are the ones a release trusts. A run on any
# other ref, a tag that is not release automation's, one the checkout cannot
# see, or one whose tree's workspace version is not the one it names is
# refused naming why, and nothing is printed or written: the job fails, and
# the jobs after it are skipped.
release-dispatched TAG ROOT RECORD REF:
    @uv run -q python -m release_artifacts dispatched --tag {{quote(TAG)}} --root {{quote(ROOT)}} --record {{quote(RECORD)}} --ref {{quote(REF)}}

# Which version a dispatched run recorded, as `version=<version>`, off RECORD.
#
# What the install-path proof's resolving job answers after a dispatched run,
# in place of reading a tag off the run's commit — a dispatch runs at `main`
# and publishes a tag elsewhere in the history. A record that is not there or
# holds anything but that one line is refused rather than read as an empty
# field, because the route proofs skip on that field and a proof skipped over
# an unreadable record is a publish nobody checked.
release-version-dispatched RECORD:
    @uv run -q python -m release_artifacts recorded --record {{quote(RECORD)}}

# The registry install-path proof: all three routes and all three clients,
# which is how a person runs this tier by hand. `AGENTS.md`'s "The registry
# install-path proof" is what it is, why it is not one of `just check`'s tiers,
# and when it runs.
# llmlint: ignore[tool_output_is_signal] suppressions.toml has the reason.
test-install-proof:
    @just prove-registry-pypi
    @just prove-registry-npm
    @just prove-registry-script
    @just prove-registry-client-rust
    @just prove-registry-client-python
    @just prove-registry-client-node

# Where one job of `ci.yml` or of `install-path.yml` runs for one supported
# platform, as `runner=<label>` and `source=<workflow>`: what the platform-
# dispatch workflow's `select` job appends to its outputs. JOB is a platform-
# matrixed job of either workflow and PLATFORM an identifier from `AGENTS.md`'s
# supported-platform list; a pair naming neither is refused, exit 2, before
# anything runs.
dispatch-resolve JOB PLATFORM:
    @uv run -q python -m repo_checks.dispatching resolve --job {{quote(JOB)}} --platform {{quote(PLATFORM)}}

# Run that job's own `run:` steps here, off the committed source workflow, as the
# platform-dispatch workflow's `run` job does on the runner `dispatch-resolve`
# answered: each step's command under bash, its condition and its waiver read
# off the source, and the exit the first unwaived failure's.
dispatch-run JOB PLATFORM:
    uv run -q python -m repo_checks.dispatching run --job {{quote(JOB)}} --platform {{quote(PLATFORM)}}

# The Rust supply-chain gate: `cargo deny` holds the dependency graph to the
# advisory, licence, ban and source policy `deny.toml` declares, and `cargo
# machete` refuses a dependency no crate's code uses. The graph is the
# lockfile's, the same on every platform, so it runs once — the `supply-chain`
# job's, on Linux — rather than on every gate cell. Both tools are installed at
# the releases `repo-policy.toml` holds them at, by name, because neither is
# bootstrapped.
supply-chain:
    uv run -q python -m repo_checks install-tools cargo-deny
    uv run -q python -m repo_checks install-tools cargo-machete
    cargo deny --log-level warn check --hide-inclusion-graph
    cargo machete

# Validate the committed workflows: parse, pinned actions, allowlisted commands.
lint-workflows:
    uv run -q actionlint
    uv run -q shellcheck --severity=style scripts/*.sh tools/repo-checks/src/repo_checks/*.sh
    uv run -q python -m repo_checks workflows

# Run this repository's own deterministic checks over the committed tree.
check-repo:
    uv run -q python -m repo_checks all

# The end-to-end tier: journeys that drive the real gate, checks and bootstrap,
# over the tier's projects — the `repo-e2e*` projects and `release-drafting`,
# the projects carrying the target, which Nx runs one after the other —
# wherever their edges or a file no project owns reach them. The journey
# projects a run selects run as one pytest session, led by the first of their
# tasks (`repo_checks.e2e_session`).
#
# release-plz first, by name: `repo-policy.toml` declares it `bootstrap = false`
# — only this tier, `release-dry-run` and the release workflow run it — and the
# four journeys that drive it skip where it is absent. Installing it here is what keeps those four
# from going silently skipped on a host, or a gate cell, that bootstrapped and
# nothing more. The install downloads one verified prebuilt archive, and skips
# even that where the held release is already on PATH.
test-e2e tier="affected":
    uv run -q python -m repo_checks install-tools release-plz  # llmlint: ignore[external_service_suite_stays_out_of_the_affected_tier] suppressions.toml has the reason.
    just node-modules
    uv run -q python -m repo_checks.gate_tier run {{quote(tier)}} test-e2e

# A real `gh skill install` of this repository's Agent Skill, from a copy of this
# tree and with no GitHub credentials, and `gh skill publish --dry-run` over it.
#
# Deliberately not one of `just check`'s tiers: it needs GitHub CLI at the
# release `repo-policy.toml` holds, which the gate's runners are not given, so
# it is the `skill-install` job of its own. Without that gh it refuses, naming
# what is missing, rather than skipping.
test-skill-install:
    just node-modules
    bunx nx run-many -t test-skill-install --output-style=stream

# Each real print with a `replay` under `tests/real-prints`, fed in order through
# the real server and the shipped harness as one continued conversation, and
# judged by that case's own `assertions`. Extra arguments go to pytest, so `just
# skilltest -k fan-cut-bridge` runs one test. The cases' frames and G-code are Git
# LFS objects, fetched first.
#
# Deliberately not one of `just check`'s tiers: every turn spends real model
# quota, so `skilltest` is a target name no gate tier fans out over. Its
# deterministic half is the `skilltest-wiring` project's `test` target. A change
# to anything `repo-policy.toml`'s `[skilltest] owed_paths` names runs this before
# it lands, and the `skilltest` job runs it again.
#
# Replay every real print through the real server and harness.
[positional-arguments]
skilltest *ARGS:
    just real-prints-fetch
    just node-modules
    bunx nx run skilltest:skilltest --output-style=stream "$@"

# Run the suite and write its record to `tests/skilltest/results/latest.json`.
#
# Given the directory of a finished run, folds that instead of running anything.
[positional-arguments]
skilltest-record *ARGS:
    uv run -q python tests/skilltest/record.py "$@"

# Refuse a run of the suite in CI with no credential, before it costs anything.
skilltest-credential:
    @: "${CLAUDE_CODE_OAUTH_TOKEN:?the repository secret CLAUDE_CODE_OAUTH_TOKEN is not set: configure it, as gh-secrets.json names it}"

# Install the Claude Code release the `skilltest` job runs on, `repo-policy.toml`'s
# `[skilltest] claude_code`.
skilltest-install-harness:
    uv run -q python tests/skilltest/classify.py --install-harness

# Whether a diff owes the real-print suite, as the lines a workflow step appends
# to `GITHUB_OUTPUT`. BASE and HEAD are the two commits it is diffed between.
skilltest-classify BASE HEAD:
    @uv run -q python tests/skilltest/classify.py {{quote(BASE)}} {{quote(HEAD)}}

# Download the real-print cases' Git LFS objects and write them into the tree.
#
# `.lfsconfig` leaves `tests/real-prints/`'s frames and G-code as pointers in
# every clone, checkout, pull and worktree; this is the one recipe that
# downloads them, and `just skilltest` is the one that runs it. Objects land in
# the clone's LFS store, which every worktree of the clone shares, and a host
# whose git configuration sets `lfs.storage` shares one store across clones, so
# an object already there is never downloaded again.
real-prints-fetch:
    git lfs pull --include 'tests/real-prints/**' --exclude ''

# Write the real-print cases out of the clone's LFS store, downloading nothing.
#
# The continuous-integration steps' cache hit: the store is restored from the
# cache, so `real-prints-fetch` would have nothing to download.
real-prints-checkout:
    git lfs checkout tests/real-prints

# The cache key of the real-print cases' LFS objects, as the line a workflow
# step appends to `GITHUB_OUTPUT`: a digest of the distinct object ids the
# pointers name (`git lfs ls-files --long`), read without downloading anything,
# so it moves when one object does and not when any other file does. It keys the
# repository in the directory `just` runs its recipes in.
real-prints-cache-key:
    @bash "{{justfile_directory()}}/tools/repo-checks/src/repo_checks/real-prints-cache-key.sh"

# Prepare the release program every client's world carries, and print where.
#
# Reused from `.release-program` while its key — the source, the toolchain and
# the profile it was built from — still holds, and built and kept there when it
# does not, so the integration tier's first world does not compile it.
release-program:
    uv run -q python -m release_artifacts release-program

# The key that program is kept under, as the line a workflow step appends to
# `GITHUB_OUTPUT`: the integration job caches its directory under that key.
release-program-key:
    @uv run -q python -m release_artifacts release-program-key

# Keep a verified copy of every pinned file of the forge the test tiers read —
# `release_artifacts.pinned_files` lists them — downloading only what
# `.just-tmp/pinned-files` does not already hold. Each continuous-integration job
# that runs those tiers restores that directory from its cache first.
pinned-files:
    uv run -q python -m release_artifacts pinned-files

# The key those copies are cached under, as the line a workflow step appends to
# `GITHUB_OUTPUT`: a digest of every pinned address and SHA-256.
pinned-files-key:
    @uv run -q python -m release_artifacts pinned-files-key

# Bring up the scripted OctoPrint environment the integration tier drives.
#
# The virtual printer, a port OctoPrint binds itself and the hold print, under
# `.octoprint-env`.
# `OCTOPRINT_ENV_MODE=serial OCTOPRINT_ENV_DEVICE=/dev/ttyACM0` is the same
# environment against the machine beside the printer, the device named the
# way that host names one; a refusal says what that is.
octoprint-up:
    uv run -q python tools/octoprint-env/octoprint_env.py up

# Stop it, leaving no process behind.
octoprint-down:
    uv run -q python tools/octoprint-env/octoprint_env.py down

# Keep the scripted OctoPrint's own logs — what the server said, OctoPrint's
# log and the serial log — under `.octoprint-diagnostics`, with a record naming
# the instance and every one of them it never wrote.
octoprint-retain:
    uv run -q python tools/octoprint-env/octoprint_env.py retain

# The printer integration tier, against the environment `octoprint-up` started.
#
# Deliberately not one of `just check`'s tiers: it installs OctoPrint, starts
# it, and waits a print out, so it is a continuous-integration job of its own
# rather than something every gate run pays for. A tier that fails keeps the
# instance's logs before anything can tear it down, so the first failing run is
# the one that is diagnosed.
#
# Extra arguments go to Nx, so `just ci-integration` can run the projects that
# need no release program before the ones that do.
test-integration *nx:
    just node-modules
    if ! bunx nx run-many -t test-integration {{nx}} --output-style=stream; then just octoprint-retain; exit 1; fi

# Rewrite every generated documentation artifact from what the tree declares.
#
# Three generators, and no artifact any of them writes is edited by hand: the
# command surface out of this program's own `surface()`, the schema document out
# of the schema tree the contracts' generation target writes, and every worked
# example out of what that command actually printed against a real supervisor.
# `just check-repo` refuses a tree in which any of the three has drifted, so this
# is what a change to the surface, the contracts or an example runs afterwards.
# llmlint: ignore[changed_behavior_has_e2e] Proving this composite repairs an incomplete generated documentation set requires the tree surgery this dispatch forbids. Its components retain the real schema-writing CLI test, runtime surface comparison, and every documented example executed against a real server.
docs-generate:
    just node-modules
    bunx nx run printobserver:docs-surface --output-style=stream
    uv run -q python -m repo_checks docs-schemas-write
    RUSTFLAGS=-Dwarnings PRINTOBSERVER_DOCS=write cargo test --locked -p printobserver --features test-fixtures --test journeys every_documented_example

# The real-printer smoke test, which nothing runs by accident.
#
# Two things together select it and one alone does not: the `--run` flag here,
# and PRINTOBSERVER_SMOKE_DEVICE naming the serial device the printer is on.
# Absent either, it says so and which was missing rather than skipping silently.
# Deliberately not a tier of `just check`, not a job of continuous integration
# and not on any schedule: a print is hours of filament, and an unattended test
# that starts one ruins a print nobody was watching.
#
#     PRINTOBSERVER_SMOKE_DEVICE=/dev/ttyACM0 just test-printer-smoke --run
#
# `AGENTS.md`'s "The real-printer smoke test" says what it requires, how to set
# a host up for it, and what to watch while it runs. Stay next to the machine.
test-printer-smoke *flags:
    PYTHONPATH="tools/octoprint-env$PATH_SEPARATOR$PYTHONPATH" uv run -q python tools/printer-smoke/printer_smoke.py {{flags}}

# Refuse a pull-request title that is not a Conventional Commit subject.
check-pr-title:
    uv run -q python -m repo_checks pr-title

# Update every lockfile, then re-run the gate on the upgraded versions — as the
# full sweep, because an upgrade can reach any project.
upgrade:
    cargo update
    uv lock --upgrade
    bun update
    just check all

# Install llmlint and the harness it judges through.
setup-llmlint:
    ./scripts/setup-llmlint.sh

# The judged-lint tier's deterministic half: config, plugins and suppressions.
lint-llm-validate:
    llmlint validate

# The judged-lint tier over this change's merge-base diff.
lint-llm-diff:
    llmlint --diff --diff-base "origin/main"

# The judged-lint tier over the whole tree.
lint-llm:
    llmlint

# Prove release-plz accepts this tree's release configuration, publishing nothing.
release-dry-run:
    uv run -q python -m repo_checks install-tools release-plz
    release-plz release --dry-run

# Bring up the self-hosted Obico stack the scheduled reconciliation tier drives.
#
# Four containers under `.obico-env`, built from Obico's own sources at a pinned
# revision. It says on stderr what it is about to start and roughly how long that
# takes before it starts anything: about 25 minutes the first time and about 3
# once the images are built. `OBICO_ENV_WEBHOOK_URL` names the address the
# notification plugin is configured to post to; `auto` leaves the port to the
# tier, which binds one of its own and points the plugin at it.
obico-up:
    uv run -q python tools/obico-env/obico_env.py up

# Stop it, leaving no container of it running.
obico-down:
    uv run -q python tools/obico-env/obico_env.py down

# The scheduled Obico tier, against the stack `obico-up` started.
#
# Deliberately NOT one of `just check`'s tiers, and `just check-repo` refuses a
# tree in which it is: it builds Obico's own images, starts four containers and
# waits a real failure alert out. It is a scheduled workflow of its own —
# `.github/workflows/obico.yml` — rather than something every gate run pays for.
test-obico:
    just node-modules
    bunx nx run-many -t test-obico --output-style=stream

# Hold the released pruner at one version, without reinstalling a matching PATH tool.
install-pool-maintenance:
    @if [ "$(cargo-prune-superseded --version 2>/dev/null)" != "cargo-prune-superseded {{PRUNE_SUPERSEDED_VERSION}}" ]; then \
    cargo install --locked cargo-prune-superseded --version {{PRUNE_SUPERSEDED_VERSION}}; \
    fi

# `.cargo/config.toml` resolves every workspace's build output to root `target/`.
pool-maintenance:
    cargo-prune-superseded --keep-within 2d target

# One required macOS context's verdict, carried on Linux from `NEEDS`, the
# `toJSON(needs)` the forge hands the carrier job: LANE is `gate` or
# `integration`.
macos-carry LANE:
    @node .github/macos-policy.mjs carry --lane {{quote(LANE)}}

# Expensive host measurements, selected explicitly and after the release-PR gate.
budgets:
    just node-modules
    bunx nx run pool-maintenance:budgets-host --output-style=stream

# The release-PR path alone measures maintenance, after its gate has passed.
budgets-release-pr:
    @if [ "${GITHUB_EVENT_NAME:-}" = pull_request ] && \
    [ "${PRINTOBSERVER_PLATFORM:-}" = linux-x86_64 ] && \
    [ "$(just gate-tier)" = all ]; then \
    just budgets; \
    fi
