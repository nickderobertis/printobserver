# AGENTS

`printobserver` is a thin, provably-correct supervision layer between a 3D
printer and an agent that watches it. One installable artifact — the
`printobserver` command — carries everything: `printobserver server` runs the
supervisor, and the other subcommands are the operator's surface onto a running
one. The clients (Rust, Python, Node) talk to that server.

> `CLAUDE.md` is a symlink to this file (`ln -s AGENTS.md CLAUDE.md`). Edit
> `AGENTS.md` only; the two must never drift.

This repository runs on agents with no human reading every diff, so the suite
and the gate are the only quality loop there is. `repo-policy.toml` holds the
machine-readable half of these rules; `just check-repo` enforces them.

## Two standing goals on every task

The user drives features and their request is the priority — but carry two goals
into *every* task, folding either in when it is the lowest-error path to what
was asked and proposing it otherwise.

1. **Engineer the context for next time.** Realistic end-to-end tests over what
   a consumer observes, scripts that shrink output to signal, and terse notes
   here capturing what the code cannot make obvious.
2. **Engineer the codebase and environment.** Keep it clean, repeatable and
   automatically set up.

## Stack and composition

Composed with the `create-repo` skill's own composer, at
`~/.claude/skills/bootstrap/create-repo`:

```console
uv run --script scripts/compose_repo_plan.py --shape cli \
  --language rust --language python --language typescript --releasing \
  -o REPO_PLAN.md
```

- **Shape:** `cli`. The installable artifact is the `printobserver`
  command-line program. The server is a *subcommand* of it rather than a second
  artifact, which is why the shape is a CLI and not a library or a web app.
- **Languages:** `rust` (the workspace and the artifact), `python` and
  `typescript` (the client distributions and this repository's own tooling).
- **Ships a versioned artifact:** yes — `--releasing`, so `releasing.md`
  composed in. See "Commits, releases, and merging".
- **Auto-composed intersections:** `rust-cli` and `python-cli`.
- **Always applied, with no flag:** `base.md`, `project-graph.md`, `ci.md`.

Every optional piece of guidance the composer offers, with its disposition.
This record is this repository's claim about the create-repo skill as it stood
when the baseline was written; the skill's own baseline checker, run by a person
against the tree, is what reconciles it against a later version of that skill.

[//]: # (BEGIN composition-record)
- `shape:cli` — included: the deliverable is one installed command, so the CLI
  shape's entry-point e2e, output contract and asset-naming rules all apply.
- `shape:library` — excluded: the clients are thin generated surfaces over the
  server's HTTP API, not standalone libraries with their own product shape; the
  library guidance would duplicate the CLI shape's packaging rules with nothing
  added.
- `shape:web-app` — excluded: nothing here serves a browser. The server speaks
  HTTP to programs.
- `shape:react` — excluded: builds on `web-app`, which does not apply.
- `shape:nextjs` — excluded: builds on `react`, which does not apply.
- `shape:asdf-plugin` — excluded: this repository ships no asdf plugin.
- `shape:skills-repo` — excluded: this repository ships one Agent Skill, at `skills/printobserver`, as the CLI's agent-facing documentation surface. It is not a skills repository, so that shape's guidance is out of scope here.
- `language:rust` — included: the workspace, the artifact and every port and
  adapter are Rust.
- `language:python` — included: the Python client distribution, and this
  repository's own deterministic checks and end-to-end tier.
- `language:typescript` — included: the Node client distribution.
- `language:bash` — excluded: as a *product* language. The only shell in the
  tree is session and toolchain setup, plus the install scripts the `sdks` and
  `server` nodes ship. Its gate is `shellcheck` inside `just lint-workflows`
  rather than a project of its own, and the judged tier carries no bash rules.
- `language:terraform` — excluded: this repository provisions no infrastructure.
  The deployment target is one machine beside a printer, reached by the
  end-user install path below.
- `intersection:rust-cli` — included: auto-composed from `cli` + `rust`.
- `intersection:python-cli` — included: auto-composed from `cli` + `python`.
- `cross-cutting:releasing` — included: passed as `--releasing`, because this
  repository publishes versioned artifacts and release automation runs from
  Conventional Commits with no manual step.
- `cross-cutting:project-graph` — included: mandatory, with no flag to pass.
  Every crate, client and tool is a project in the Nx graph.
- `cross-cutting:ci` — included: mandatory, with no flag to pass. GitHub Actions
  proves the artifact on the supported platform matrix and proves the end-user
  install path.
- `cross-cutting:llmlint` — included: `llmlint.yml` and `oneharness.toml` are
  composed rather than hand-rolled, and the judged tier is a step of the
  `lint` job, which runs once, rather than of a per-platform `test` job.
- `optional:asdf` — included: `.tool-versions` pins `just`, Node and `uv` for
  asdf/mise users. The Rust toolchain is pinned by `rust-toolchain.toml`
  instead, because rustup reads that and asdf does not.
- `optional:direnv` — excluded: `just bootstrap` is the one entry point and it
  is explicit; an implicit environment that changes under `cd` would make the
  gate depend on where it was invoked from.
- `optional:src-layout` — included: for Python (`src/`) and Rust (`crates/`).
  The Node client keeps `src/` beside `test/`, which is that ecosystem's own
  layout rather than a departure from this one.
- `optional:pre-commit-framework` — excluded: what verifies a change here is the
  pull request's own required checks. A local framework that re-specifies those
  tools is a second, drifting copy of the gate, run before the one that decides.
- `optional:notignored` — included: a step of `ci.yml`'s `lint` job posts the
  suppressions a change adds. It is a review artifact, deliberately not a
  verdict: it never fails the job it runs in.
- `optional:pr-template` — included: `.github/pull_request_template.md`, whose
  **What**/**Why** becomes the squash body release automation reads.
[//]: # (END composition-record)

Non-negotiable invariants are never on that list: a strict gate, realistic
un-mocked end-to-end coverage of every real journey, and CI that proves the
artifact are not optional and are not excluded with a rationale.

## Command surface

Use the `just` recipes; do not hand-roll equivalents. `just --list` is the
index, and `just check` is the whole gate — at the affected tier by default, and
as the full sweep with `just check all`. "Commits, releases, and merging" says
which tier runs where.

`repo-policy.toml`'s `gate.tiers` declares every tier `just check` must invoke —
`format-check`, `lint`, `typecheck`, `test`, `coverage`, `build`,
`lint-workflows`, `check-repo` and the end-to-end `test-e2e`. `just check-repo`
refuses a `check` recipe that omits one, and refuses a recipe in that set whose
body would run nothing.

The gate is strict in all five senses: formatting, linting, type checking and
tests each fail the build on an issue, coverage is measured on the test run, and
`just coverage` fails the build below the floors `repo-policy.toml` records (95%
lines, per ecosystem). There is no warnings-only mode, and one exemption from the
Rust floor: `windows-aarch64`, whose toolchain cannot read the profiles its own
instrumentation writes ([rust-lang/rust#150123](https://github.com/rust-lang/rust/issues/150123)).

A Python line one platform's hosts never reach — an installer path that platform
refuses before it gets there — carries `# pragma: unreached on <sys.platform> -
<why>`. It is excluded from a report made on that platform alone, and counted
on every other: `just coverage` names the platform it reports on, and
`pyproject.toml`'s coverage configuration reads it. Mark only a line that
platform cannot reach; a line a test there could drive is covered there.

`just lint` lints every crate twice on a Unix host: natively, and once more for
the Windows target `repo-policy.toml`'s `toolchain.windows_lint` names, so a
finding in `cfg(windows)` code — dead code to the native pass — is reported
before a push rather than by a Windows runner at the end of a two-hour round.
Clippy for another target still runs every dependency's build script, and two
of them compile C for it, so the pass hands cargo zig as the cross C compiler
through `repo_checks`'s own `zig-cc.sh` — obtained through `uv` from the `zig` dependency
group, off the default set so the Windows runners, whose native lint is that
pass, never fetch it. `just bootstrap` adds the target's standard library on
every host that is not Windows; where it is absent the pass fails naming the
`rustup target add`, because a lint that ran over none of the Windows code is
not one that passed.

`just build-workspace-tests` builds every test target with no feature named and
runs none: the build the release pull request's maintenance budget makes, which
every crate's own targets, naming their features, never see. The `lint` job runs
it on every pull request, so a support helper only a feature-gated journey calls
carries that journey's `cfg`. `just build-workspace-tests-without-debug-assertions`
is that budget's other configuration, and the job runs it too.

Every Python project's `typecheck` target type-checks for this host and for
each platform `repo-policy.toml`'s `toolchain.python_typecheck` declares, for
the same reason: a type checker reads `sys.platform` to decide which members a
module has, so one host's pass leaves every other platform's defects to that
platform's own runner. `just check-repo` refuses a target carrying fewer.

The judged-lint tier (`just lint-llm-diff`) is deliberately **not** in `just
check`: it is non-deterministic and needs a harness credential, so it is the
last steps of continuous integration's `lint` job, after the deterministic
tiers that job runs.

That tier needs the *harness* as well as its credential, and the two are not the
same thing. `llmlint` and `oneharness` drive a separate agent binary that
neither of them carries, so on a host with none — a runner, where nothing else
installs an agent — oneharness skips every candidate in `oneharness.toml`'s
chain as uninstalled and the tier errors having judged nothing. It reads as a
broken toolchain rather than as a missing agent, and on a push to `main` it
hides completely, because that diff is empty and no rule runs to need one. So
`just setup-llmlint` installs an agent when the host carries none, and asks
`oneharness` which ones would count rather than restating the chain.

Recipes delegate to `nx run-many` rather than looping over packages, so a new
project joins the gate by declaring the target names every other project uses.

Every recipe that reaches Nx runs `just node-modules` — the locked `bun install
--frozen-lockfile` — before it gets there. `bunx nx` fails outright in a clone
whose JavaScript dependencies have never been installed, and every publication
of this repository is made from a clone cut fresh for it, so the gate heals that
state rather than needing a person to run `just bootstrap` in a directory
nothing hands them. Being locked,
the install can neither resolve nor record anything `bun.lock` does not already
describe, and it reinstalls nothing when the tree already matches. Only the
JavaScript side needs this, because `uv run` syncs its own environment on every
invocation. `just check-repo` refuses a recipe that reaches Nx without it.

git hands every hook it runs its own environment, in which `GIT_DIR` names the
repository being operated on and everything that hook starts inherits it.
`repo_checks.shell.run` drops the variables that name a repository, so a
subprocess works on the directory it was given; without that, the suites that
build repositories in temporary directories commit into the ambient one
instead. Both of these are proven by `tests/repo-e2e-gate` driving a committed hook
over a copy carrying neither installed dependencies nor a clean environment —
where they fail, rather than argued about here.

## The agent's and the operator's surface

The `printobserver` command is the whole of both. There is no second surface: the
agent never touches `OctoPrint`, never sees G-code, and asks for nothing this
program does not have a command for — and the operator uses the same commands,
so nothing an agent can do is a path a person cannot audit.

**Nothing in the command-line crate lists what that surface is.** It is folded
out of what the server declares: one **client command** per operation
`printobserver-server`'s `OPERATIONS` serves, and each command's options out of
that operation's own `Operation::request` — whose body, for an action, is read at
run time from the contracts' own `PrintAction` schema — and an operation the
server declares as another's form folds into that one's command
(`crates/printobserver/AGENTS.md`). So a vocabulary that gains
a variant gains a command, a variant that gains a field gains an option, and
growing a declaration beside the parser grows nothing. Four commands sit beside
them, and they are the only ones that are not requests to an already-running
server: the **server command**, which runs the supervisor; the **sign-in
command**, which signs that supervisor's harness in as the user the service runs
as; and the two **credential commands** — `credential issue`, which draws the
operator's credential into their own client configuration and prints the
`api.credential_verifier` line the server's configuration takes, and
`credential verifier`, which prints the verifier of a credential handed to it on
standard input.

<!-- llmlint: ignore[instruction_layer_localized] The task that added the sign-in command requires this section to describe it beside the server command, and this section is the root's one statement of the program's whole surface, which spans the adapter, server and command-line crates; no one crate's subtree owns it. suppressions.toml has the full reason. -->
The sign-in command exists because the service runs as a system user whose unit
hides every home. `printobserver-oneharness`'s `SIGN_INS` is the one table of the
harnesses it can sign in and of the variable selecting where each keeps its
sign-in, and `<state_dir>/harness/<identity>` is the one directory both the
sign-in and every supervision turn use; nothing else in the tree names those
variables. It reads `state_dir` and `supervisor.harness` alone, so it never needs
a reachable printer.

Four options are common to every command and there is no fifth:
`--json`, `--config <path>`, `--help` and `--version`. The configuration file's
path is one of them and the address and credential it carries are not, because
the closure that matters is the closure of the **action** surface: a path to a
file reaches no printer and cannot be composed into an action.

- **Where a server is and what authenticates to it are configuration.** No client
  command takes either as an argument or an option. They are read from
  configuration files and from `PRINTOBSERVER_SERVER` and
  `PRINTOBSERVER_CREDENTIAL`, which win; `crates/printobserver/AGENTS.md`
  records which files, in what order. A credential has one accessor and no
  rendering that shows it.
- **Every request is the identity its credential authenticated**, and
  `crates/printobserver-server/AGENTS.md` records how the server holds that.
- **Five exits, each a different thing to do next**: success, an unreachable
  server, a program nothing configured, an action the policy refused, and an
  image path that names no file on the host the command ran on. That last one
  prints the rest of the answer and a sentence saying why the path is not one it
  can open, rather than a file name that names nothing.
- **Images are a path, never bytes.** The server answers an absolute path on its
  **own** filesystem, and this program transports none.

`crates/printobserver/tests/journeys.rs` is the tier that holds all of it, and
`crates/printobserver/tests/integration.rs` runs the same cross-product against
the scripted `OctoPrint`.

## The agent-facing documentation

The skill is the supervising agent's whole initial context. Keep it short and
put reference material in the documents it links to. `[docs]` in
`repo-policy.toml` declares that surface and its enforced bounds.

<!-- llmlint: ignore[instruction_layer_localized] The task that made the skill an installable Agent Skill requires this root section to state these three constraints; `skills/AGENTS.md` carries the working rules for the subtree. suppressions.toml has the full reason. -->
The skill is an Agent Skill, installed with `gh skill install nickderobertis/printobserver printobserver`; the program carries no copy. Everything it links must be a regular file inside `skills/printobserver/`, and the server runs the agent from the installed skill's directory.

## Supported platforms

This is the one source every one of this repository's continuous-integration
matrices is derived from; `just check-repo` refuses a matrix that names a
platform this list does not, or omits one it does. No matrix can be narrowed
independently of this list.

A matrix belongs to a job whose behaviour depends on the platform, and
`repo-policy.toml`'s `workflows.platform_dependent_kinds` is that set. Jobs of
those kinds are held to this list; `just check-repo` refuses a platform matrix on
any other job, because a second cell over the non-deterministic judged tier would
not be a second platform but a second, independent verdict on one diff — free to
pass and fail the same content while both are required checks.

Each entry states four facts: the runner, the Rust target, the service manager
whose own command pair the install-path section below states, and whether the
end-user install path targets the platform at all. A platform's four other facts
— what the JavaScript registry selects a package by, what the program's own file
is called there, what the release asset is named, and how a wheel's platform tag
is spelled — are nobody's prose, and live in
`tools/repo-checks/src/repo_checks/platforms.py`, which hands a consumer all
eight at once. That module is the source every other copy of one of them derives
from.

[//]: # (BEGIN supported-platforms)
- `linux-x86_64` — runner `ubuntu-24.04`, Rust target `x86_64-unknown-linux-gnu`, service manager `systemd`, per-user manager `systemd-user`, install path: yes
- `linux-aarch64` — runner `ubuntu-24.04-arm`, Rust target `aarch64-unknown-linux-gnu`, service manager `systemd`, per-user manager `systemd-user`, install path: yes
- `macos-aarch64` — runner `macos-15`, Rust target `aarch64-apple-darwin`, service manager `launchd`, per-user manager `launchd-agent`, install path: yes
- `windows-x86_64` — runner `windows-2025`, Rust target `x86_64-pc-windows-msvc`, service manager `windows-service`, per-user manager `windows-scheduled-task`, install path: yes
- `windows-aarch64` — runner `windows-11-arm`, Rust target `aarch64-pc-windows-msvc`, service manager `windows-service`, per-user manager `windows-scheduled-task`, install path: yes
[//]: # (END supported-platforms)

The two Linux entries run under systemd, the macOS entry under launchd and the
two Windows entries under the service control manager, and the installer in
the end-user install path below writes each its own service definition. An
entry may also name a **per-user manager**: the one the recommended per-user
install runs the server under as the person using the machine, with no
elevation. The two Windows entries name Task Scheduler's, `windows-scheduled-task`,
and the install path states its pair beside the service's.
`linux-aarch64` is not optional: the machine beside the printer is
usually a small ARM board, and it is the worst place to discover an
architecture was never built for. Apple silicon is the only macOS platform:
Intel macOS was cut on 2026-09-18 for hosted-runner cost, and
`repo-policy.toml`'s `platforms.retired` is where a platform this list once
named and names no longer is recorded, with its reason — the narrowing checks
refuse a platform that vanished from the list with no such record.

Rust 1.97.1's bundled `llvm-profdata` cannot read the profiles its native
`aarch64-pc-windows-msvc` instrumentation writes: it reports both `malformed
instrumentation profile data: symbol name is empty` and `no profile can be
merged` ([rust-lang/rust#150123](https://github.com/rust-lang/rust/issues/150123)).
That gate still runs every Rust test, build, lint and end-to-end journey
natively; `repo-policy.toml` exempts only its unreadable Rust coverage report,
while the 95% floor remains required everywhere profiles are readable. No code
is compiled only for Windows aarch64. The exemption is removed when that
toolchain produces readable profiles.

What one platform needs that the others do not is recorded beside the code
that answers it rather than in a record of a run: `.gitattributes` for the line
endings a Windows checkout would otherwise convert, the justfile's
`PATH_SEPARATOR` for the search path a Windows interpreter splits on `;`,
`crates/printobserver/tests/support/traced.rs` for how an invocation is
observed on the two platforms that have no `strace`, and `ci.yml` for the
action that puts `just` on the one runner `extractions/setup-just` has no build
for.

### The two levers a platform is brought up in stages by

Growing this list fans out instantly to every matrix derived from it, which on
its own would make adding a platform one impossible change. Two levers make it a
set of reviewable ones instead, and neither can be pulled quietly: both are
visible here and both are refused without a reason.

**`install path: yes|no`** is the first, and it is per platform. A platform
answered `no` is carried by no install-route matrix and by no registry proof of
a route; one answered `yes` is carried by every one of them. A `no` carries its
own reason — `install path: no — <reason>` — because a platform taken out of
every install tier by an unexplained opt-out is one nobody can put back.

**The block below** is the second, and it is per cell: one line per
platform-dependent job that does not run on a platform this list names, with the
reason it does not, in the shape `- \`<platform>\` on \`<job>\` — <reason>`.

[//]: # (BEGIN platform-exclusions)
[//]: # (END platform-exclusions)

An entry is a cell that **does not run yet**, not one nobody intends to run: it
names the bring-up owed and what removes it, and the block is meant to end empty.

The printer integration job is read against this block and against a narrowing
of its own — the "Virtual printer availability" block below, which records where
the virtual printer is unavailable. The two say different things: that block
records a platform the tier cannot run on, and this one a cell whose bring-up is
still owed, so either excuses a cell of that job and a matrix carrying a cell
either records is refused.

### The jobs that carry no platform matrix

These run once per change rather than once per platform, and a matrix would say
nothing about any of them. Each carries the reason it has none — the record is
what makes a job running once a decision rather than an omission.

[//]: # (BEGIN unmatrixed-jobs)
- `lint` — every tier it runs reads the committed tree or runs a suite whose project carries `platform:independent`, which says that suite exercises nothing a platform changes, so a second cell would run the same work again; and the judged-lint tier it ends with reads one text diff, where a second cell would be a second independent verdict on one change rather than a second platform.
- `obico` — the scheduled Obico tier proves an EXTERNAL producer's webhook payload shape: it stands a self-hosted Obico up from that project's own Linux container composition, causes a real failure alert on it over HTTP, and compares the body that stack posts against the committed sample. It is not a printer-host tier, and the hosted macOS and Windows runners do not run Linux containers.
- `skilltest` — the real-print suite proves the agent's judgement over recorded prints through the server, whose supervision does not differ by platform in anything the agent is asked to judge, and each run spends real model quota; a second cell would be a second verdict on one change rather than a second platform.
- `budgets` — it reads the run's own recorded jobs off the forge's API, which answers the same whichever host asks, and builds and tests nothing.
- `test-macos` — it is the `macos-aarch64` cell of the `test` job run as a job of its own, on that platform's runner, which `repo-policy.toml`'s `[[workflows.carried]]` holds to the cell's runner and commands; a matrix of one cell would say nothing a carried record does not, and its own condition is what leaves it off release automation's pull request.
[//]: # (END unmatrixed-jobs)

### The consolidated macOS lanes

The account's few macOS slots are shared with other repositories, so one change
may occupy at most three per workflow run, and at most two runs over its
automatic life: its pull request's `test (macos-aarch64)` job in `ci.yml`, and
the release's macOS `artifacts` cell, which proves what it built before
publishing. Nothing else starts macOS automatically — `warm.yml` has no macOS
leg, so that job compiles cold — and `platform-dispatch.yml` is the one manual
lever, one job per dispatch.

That job is `test-macos`, a job of its own rather than a cell of `test`,
because a job's condition cannot read its matrix: its condition leaves it off
release automation's version/changelog pull request — this repository's own
head branch under the `pr_branch_prefix` `release-plz.toml` names — without
taking a runner, and a job its condition skips reports its context as a
success. `repo-policy.toml`'s `[[workflows.carried]]` records the cell and the
job carrying it, and `.github/budgets.yaml` holds both bounds against the graph
`github-workflows:test` evaluates.

### Pinned files of the forge

A test never fetches from the forge what CI could have kept. A file a test tier
reads at a pinned address and digest is a `verified_download.Pinned` read through
`kept`, and is listed in `release_artifacts.pinned_files`. Every job running those
tiers restores the kept copies under `just pinned-files-key` and saves them on a
miss, which `tools/release-artifacts/tests/test_pinned_files.py` holds.

## The scripted OctoPrint environment

The printer integration tier drives a real OctoPrint, because a fake one would
prove a fake. `tools/octoprint-env/octoprint_env.py` is that environment: one
script, two modes, and no container. The real printer is reached over a USB
serial port, so a containerized OctoPrint would be a second, different
installation beside the one that actually drives the machine — the same script
serves the tier and the board beside the Prusa.

`--mode virtual` drives OctoPrint's own virtual printer, which is what the tier
uses, and `--mode serial` a real USB device, which is what the printer uses. How
the script names a device, provisions OctoPrint, starts it and diagnoses a start
that failed are the script's own rules, in `tools/octoprint-env/AGENTS.md`.

`just octoprint-up` and `just octoprint-down` bracket `just test-integration`,
which is deliberately **not** one of `just check`'s tiers: it installs
OctoPrint, starts it and waits a print out, so in continuous integration's
`test` jobs the bring-up is a step before `just ci-test`, which runs the tier
beside its end-to-end tier because the tier mostly waits on the printer's own
time, and the bring-down is a step after it. The gate also drives
these recipes to prove process cleanup. The `test` job runs it on every pull
request, on every platform the supported-platform list above names except those
excluded below; a push to `main` is the merge of a pull request whose own run
ran it on the merge of its head into `main`. `repo-policy.toml`'s
`[integration]` names the three recipes, and `just check-repo` refuses a job
that runs a recipe the set does not declare, omits the bring-up or bring-down
recipe, runs the tier — as a step, or from the recipe a step runs — anywhere but
between them, omits a platform with no exclusion recorded, or is narrowed below every
pull request — a condition other than the pull-request event, or a
pull-request trigger that leaves out one of GitHub's three default activity
types. It does
not run on `ready_for_review`: a draft has already run every check on its
commit, and the lift changes no commit, so a second run would only repeat the
first while the merge waits on it.

There is **one machine**, and every project's `test-integration` target drives
it: `just test-integration` runs the adapter's tier and this environment's own
suite against the one OctoPrint the bring-up started, and one of them cancels
the print the other asserts is running. So `nx.json` declares `test-integration`
unparallelisable, and a tier that acts on the print puts it back when it is
done, leaving the environment as the bring-up recipe left it. `just check-repo`
refuses a graph that leaves two of the tier's tasks free to run at once. It cost
a publication to learn: the tier that failed was the one that had done nothing
wrong, which is what a shared machine does to a diagnosis.

### Virtual printer availability

Every platform the supported-platform list names for which OctoPrint's virtual
printer is unavailable, with the reason it is. A platform excluded here is one
the integration job does not run on; `just check-repo` refuses an exclusion with
no reason, and refuses a job that skips a platform no exclusion names.

[//]: # (BEGIN virtual-printer-exclusions)
No platform is excluded. OctoPrint's virtual printer is a bundled pure-Python
plugin that needs no hardware, so it is available on every platform the list
above names, and the integration job runs on all of them.
[//]: # (END virtual-printer-exclusions)

## The real-printer smoke test

Everything above this line is proven against a virtual printer, and a virtual
printer cannot tell you that a real Prusa refuses a flow adjustment mid-print or
that a restore lands on a machine that has already moved on.
`tools/printer-smoke/printer_smoke.py` is the one test that says the whole stack
works on the actual machine: it drives the installed `printobserver` command
against a running supervisor, and through it the printer on a named serial port.
It is the one place in this repository where a bug damages hardware, so it
prefers refusing to run over proceeding on a precondition it is unsure of.

**Nothing selects it, and two things together do.** The `--run` flag on its own
recipe, and `PRINTOBSERVER_SMOKE_DEVICE` naming the serial device. One alone
does not select it: absent either, the run says so and which was missing rather
than skipping silently or failing. The ordinary gate does not name it a tier,
`just check` does not invoke it, no graph target reaches it and no workflow runs
it — on a change or on a schedule — because a print is hours of filament and an
unattended test that starts one ruins a print nobody was watching.
`repo-policy.toml`'s `[smoke]` declares the recipe, the flag and the variable,
and `just check-repo`'s `smoke-selection` refuses a tree in which anything else
could reach it.

On Linux and macOS, the device named as that host names one — `/dev/ttyACM0`
here, `/dev/cu.usbmodem1101` on a Mac:

```console
PRINTOBSERVER_SMOKE_DEVICE=/dev/ttyACM0 just test-printer-smoke --run
```

On Windows, the port named as Windows names one, and the variable set the way
PowerShell sets one for the command after it:

```powershell
$env:PRINTOBSERVER_SMOKE_DEVICE='COM3'; just test-printer-smoke --run
```

**What a person does before running it**, on the machine beside the printer, and
in this order: bring the scripted `OctoPrint` up against the real device
(`OCTOPRINT_ENV_MODE=serial OCTOPRINT_ENV_DEVICE=/dev/ttyACM0 just
octoprint-up`, the two variables set the same way on Windows and the device
named `COM3`); upload `tools/printer-smoke/gcode/smoke.gcode` to that instance
under its own name; put the conservative envelope below into the running
supervisor's configuration; and set a manifest for that file on the print the
smoke is to act on, with `printobserver manifest-set`.
<!-- llmlint: ignore[instruction_layer_localized] `repo-policy.toml`'s `smoke.section` names this section of AGENTS.md as where the smoke test is described, and `just check-repo`'s `smoke-selection` reads it here; a nested file is one that check would not read. suppressions.toml has the full reason. -->
`PRINTOBSERVER_SMOKE_CONFIG`
names that configuration file — by default the server's own, wherever the
platform's installer writes it, which `crates/printobserver/src/locations.rs`
chooses and holds the smoke's copies to — and `PRINTOBSERVER_SMOKE_PRINT_ID`
names the print, because a print record is minted by the supervisor rather than
by a caller. The device is named the way the host names one, exactly as the
scripted `OctoPrint` above names it, and every hint the smoke prints about
setting a variable is spelled for that host's own shell.

**Every precondition fails closed, and refusing is a pass.** Each is checked
before anything is asked of the machine, an unmet one stops the run naming it,
and the run exits zero having sent the printer no command at all — because a
smoke test that could not satisfy itself that it was safe to run is not a defect
to investigate. They are, in the order they are checked: the `printobserver`
command is on this host; the named serial device is there and readable; the
scripted `OctoPrint` is connected to *that* device in real-serial mode rather
than to a virtual printer; the supervisor this run will drive is the one
attached to that instance; the print carries a manifest for the smoke's own
file; the printer reports itself operational; no job is running and none is
paused; and the safety envelope in the configuration is the conservative one
this test ships. `tools/printer-smoke/tests/test_preconditions.py` walks all
eight, making each unmet in turn, and fails when the smoke declares one that
walk does not cover.

**The machine checked and the machine driven are one machine.** That is the
fourth precondition above and it is the one an opt-in naming a device cannot
give you by itself: a valid instance record for the printer on `/dev/ttyACM0`
and a `PRINTOBSERVER_SERVER` naming a second supervisor satisfy every other
precondition independently, and the actions then land on a machine nothing here
verified. So two links are required and the run is refused unless both hold.
The configuration this smoke reads is the **supervisor's own**, so the
`OctoPrint` it names under `octoprint.url` has to be the instance whose serial
connection was just checked; and every place that names where a supervisor is —
that file's `listen`, its `[client]` table, and `PRINTOBSERVER_SERVER`, which
wins over both — has to name one address. Two of them naming different
supervisors is refused before anything is driven rather than resolved in favour
of whichever the client would have used.

**The conservative envelope is bounded by this document rather than by the
test.** A test that shipped a permissive envelope and then faithfully required
it would satisfy its own precondition while missing the point of having one, so
no range `CONSERVATIVE_ENVELOPE` declares may be wider than: feedrate factor 0.5
to 1.2, flowrate factor 0.9 to 1.1, any tool target 0 to 230 °C, bed target 0 to
70 °C, fan 0 to 100 percent. Those bounds accommodate PLA comfortably and
exclude by construction every material needing temperatures nobody has reviewed,
so a smoke run cannot be pointed at a filament this ceiling was not written for.
`tools/printer-smoke/tests/test_envelope.py` holds the shipped envelope to
exactly that ceiling.

**What it verifies**, in this order, reading the printer's own answer back at
every point and failing the run naming the point where that answer was not what
was required: the context read reports the printer, the print's state and effective bounds <!-- llmlint: ignore[instruction_layer_localized, agents_md_durable_and_terse] This change only keeps this phrase of a pre-existing paragraph true of the trimmed context. suppressions.toml has the full reasons. -->
no wider than the configuration allows; the smoke print starts; each adjustable
is set just inside its bound and read back from the machine; each is then asked
for just outside its bound, and the rejection is confirmed to have changed
nothing on the machine; a bounded intervention with a short duration puts the
prior value back at expiry; a pause and a resume are each taken; the print is
cancelled; and the history afterwards accounts for every action, decision and
outcome the run produced.

**It cleans up on every exit path it has**, restoring what it changed before it
cancels the print, and a run that could not put everything back fails: every
value still carrying this run's own is printed as `LEFT CHANGED`, and a machine
the last look could not read as `UNVERIFIED`. The rules that cleanup is held to
are the script's own, in `tools/printer-smoke/AGENTS.md`.

**What to watch while it runs.** Stay next to the machine — this is not a test
to start and walk away from. Watch the first layer go down after the print
starts; watch the nozzle and bed temperatures as the two heater adjustments are
made and again when they are put back; and keep a hand near the printer's own
power switch while the pause, the resume and the cancel are driven, because
those are the three moments the machine changes what it is doing on somebody
else's instruction. The run says what it is verifying before each step, so what
is about to happen is on the screen before it happens.

### The payload it prints

`tools/printer-smoke/gcode/smoke.gcode` is this repository's own: a 20 mm square
with two perimeters over five layers. Two properties of it are mechanical rather
than promised, and `just check-repo`'s `smoke-payload` is what makes them so.

It contains only commands drawn from a closed set — `G21`, `G90`, `G91`, `G92`,
`G28`, `G0`, `G1`, `M82`, `M83`, `M104`, `M109`, `M140`, `M190`, `M106`, `M107`
and `M84`: units, positioning and extrusion mode, homing, motion, the four heater
commands, the two fan commands, and disabling the steppers. Everything else is
outside it by construction, which is how the firmware writes (`M500`, `M502`),
the calibration routines (`M303`, `G29`) and the emergency stop (`M112`) stay
out — each is excluded because it is not in the set rather than because it is on
a list of its own. And it is no longer than **200 lines**: short enough that a
person reads the whole payload before it reaches a machine, and long enough for
an object with real perimeters rather than a purge line and two moves.
`repo-policy.toml`'s `smoke.safe_commands` and `smoke.max_lines` are the
machine-readable copy of both, and `tools/repo-checks/tests/test_smoke_payload.py`
holds the check to them.

The check refuses a payload carrying anything outside that set, one exceeding
that length, one carrying no command that moves the machine, and one that
neither is heat-free nor declares at its head the temperatures it needs and for
how long — and where it does declare them, one naming a temperature no command
in the file sets, or carrying a heating command the declaration does not account
for. The motion rule is there because an inert payload is otherwise
indistinguishable from a correct one: an empty file satisfies every safety
condition by containing nothing.

## The scheduled Obico tier

The vision port reads Obico's webhook notifications, and the fast tier replays a
recorded one. A recording is only as good as the last time somebody held it
against the thing being recorded — and Obico is an external project on its own
release cadence, so the day its payload gains or renames a field, every replayed
test goes on passing and the running system stops seeing failures. This tier is
the only thing here that notices.

**What it proves.** `tools/obico-env/obico_env.py` brings up a self-hosted Obico
in containers from that project's own development composition, pinned to a
revision; `tools/obico-env/obico_tier.py` then walks one path and reports one
verdict:

1. it listens on the address the stack's webhook notification plugin was
   configured to post to,
2. it causes a real failure alert on that stack — the snapshot goes in through
   Obico's own printer API and the alert is raised through Obico's own
   `alert_if_needed`, the function its detection pipeline calls the moment a
   frame scores as a failure, so everything downstream of the score is Obico's:
   its models, its queue, its worker and its own webhook plugin,
3. it captures the body that stack posts,
4. it fetches the image *that captured body* points at and reads its bytes,
5. it compares *that captured body* against the sample committed at
   `crates/printobserver-obico/samples/obico/failure-alert.json`,
6. and it reports a verdict naming every field that moved.

What is compared is the *shape* of the body that stack posted — the set of
fields and the JSON type of each — and a field the producer added, renamed,
removed or retyped fails the tier naming it. The rules the capture and the
trigger are held to are the tier's own, in `tools/obico-env/AGENTS.md`.

A divergence found here is a **finding to report** rather than a defect of this
repository: the sample is the `contracts` node's file, and moving it is a
deliberate change to a checked-in contract.

**Why it is not in every run.** The tier builds Obico's images from Obico's own
sources — one of them carries a machine-learning model — starts four containers,
and then waits a real failure alert out. That is tens of minutes on a cold
runner. `repo-policy.toml`'s `gate.tiers` does not name it, `just check` does not
invoke it, and `just check-repo` refuses a tree in which either changes. Leaving
it out silently is what this repository forbids; running it on a schedule and
saying so here is what it asks for instead.

**The schedule it runs on.** `.github/workflows/obico.yml` declares this and a
manual `workflow_dispatch`, and no trigger that fires on a change at all. The
cron below and the workflow's own are checked against each other, so this
paragraph cannot drift from what actually fires.

[//]: # (BEGIN obico-tier-schedule)
- cron: `17 4 * * 1`
[//]: # (END obico-tier-schedule)

**How to run it by hand.** Three recipes, in order. Docker and its Compose plugin
are the one prerequisite `just bootstrap` does not install, because this is the
only thing here that needs them; a host without them is told so by name with the
next action rather than by a failure to start. `just obico-up` says what it is
about to start — naming each of the four services — and roughly how long that
takes, before it starts anything.

```console
just obico-up
just test-obico
just obico-down
```

`just obico-down` stops every container the bring-up created and is worth running
even after a failure: the bring-up stops what it started when it fails, but a
tier interrupted between the two leaves a stack up. It also hands the state
directory back to the user who ran it before stopping anything — Obico's own
composition bind-mounts its sources into containers that run as root, so without
that a developer needs `sudo` to delete `.obico-env` after their own bring-down.

## The Obico ingress answer bound

The vision port's ingress is an HTTP endpoint `Obico`'s webhook notification
plugin posts to, and that plugin posts **best-effort**: it calls `requests.post`
with a short timeout, raises on the answer, and **does not retry**. An alert it
gives up on is an alert this system never sees. So the server answers that
endpoint **before** its handling completes, and inside a bound this repository
declares in its own configuration with a stated default.

The timeout that bound has to stay below is Obico's rather than this
repository's, so it is written down here as a claim about an external producer,
with the release it was read from — and the scheduled tier above is what
reconciles that claim against a live Obico.

[//]: # (BEGIN obico-posting-timeout)
- posting timeout: `5000` ms
- source: `backend/notifications/plugins/webhook/__init__.py`, whose `execute_webhook` takes `timeout: float = 5.0`
- release: Obico at revision `49c0bc7001a3fd8d56297fc3032ba287bfe1d50b`, the one `tools/obico-env/obico_env.py` stands up
- retries: none. The plugin calls `raise_for_status` and the exception is logged; nothing posts that body a second time.
[//]: # (END obico-posting-timeout)

The default this repository ships is **1000 ms**, a fifth of that, and
`crates/printobserver-server/src/config.rs`'s `DEFAULT_INGRESS_ANSWER_BOUND_MS`
is where it is written. The margin is the whole point of the number rather than
caution about it: the supported host is a small ARM board beside the printer, and
a bound set just under the producer's is one the first slow moment on that board
exceeds — after which the alert is gone, because nothing posts it again. A
configured bound at or above the recorded timeout is refused where it is
configured, naming the field, and `just check-repo`'s `ingress-answer-bound`
holds the shipped default and the server's own copy of that timeout to the block
above.

## The end-user install path

This section is the authoritative source of the end-user install path. Every
other statement of it in this repository — the README, the continuous-
integration jobs that exercise it — is derived from here, and `just check-repo`
refuses any that differs.

The path is **one program obtained by any one of three alternative routes, and
then two commands in order**, with the agent's skill installed, and the agent's
harness installed and signed in as the service's own user, between those two
commands.

<!-- llmlint: ignore-block[instruction_layer_localized, agents_md_durable_and_terse] Unix per-user layout contract: This task requires the root install-path section to be the authoritative cross-platform contract. The README and check-repo derive these commands and constraints from it; moving them elsewhere would break that required single source. -->
On Linux and macOS the recommended pair is also per-user: `systemd-user` and
`launchd-agent`. Supervision turns run as the user, with the same policy trade-off
as Windows. Linux enables lingering with `loginctl enable-linger "$USER"` so it
runs without a login; if policy refuses, installation completes and prints that
command, explaining that supervision then requires a login. macOS runs only while
the user is logged in; auto-login covers a dedicated machine.
<!-- llmlint: ignore-end[instruction_layer_localized, agents_md_durable_and_terse] -->

<!-- llmlint: ignore-block[instruction_layer_localized, agents_md_durable_and_terse] Unix Linux layout: Required authoritative install contract; README and check-repo derive it here. -->
Linux keeps the program at `$HOME/.local/bin/printobserver`, config at
`${XDG_CONFIG_HOME:-$HOME/.config}/printobserver/config.toml`, state at
`${XDG_STATE_HOME:-$HOME/.local/state}/printobserver`, and the unit at
`${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/printobserver.service`.
Config is `0600`, state `0700`, owned by the user. The unit runs the program with
`server --config <config>`, uses the state as WorkingDirectory, Restart=on-failure,
RestartSec=5 and WantedBy=default.target; installation enables and starts it with
`systemctl --user enable --now printobserver.service`.
<!-- llmlint: ignore-end[instruction_layer_localized, agents_md_durable_and_terse] -->

<!-- llmlint: ignore-block[instruction_layer_localized, agents_md_durable_and_terse] Unix macOS layout: Required authoritative install contract; README and check-repo derive it here. -->
macOS keeps the program at `$HOME/.local/bin/printobserver`, config at
`$HOME/Library/Application Support/printobserver/config.toml`, state at
`$HOME/Library/Application Support/printobserver/state`, and the LaunchAgent at
`$HOME/Library/LaunchAgents/io.github.nickderobertis.printobserver.plist`.
Its RunAtLoad, KeepAlive {SuccessfulExit = false} and ThrottleInterval 5 match the
LaunchDaemon; installation loads it with `launchctl bootstrap gui/$(id -u)`.
`printobserver.log` is in the state directory. Both Unix installs write
`supervisor.skill_path` as `<state>/skills/printobserver/SKILL.md`.
<!-- llmlint: ignore-end[instruction_layer_localized, agents_md_durable_and_terse] -->

<!-- llmlint: ignore-block[instruction_layer_localized, agents_md_durable_and_terse] Unix installer lifecycle: Required authoritative install contract; README and check-repo derive it here. -->
`scripts/install.sh` with no option verifies the program, writes the service
installer's configuration template only when none exists, creates the private
state and installs and starts the user's manager. Repeating it stops that manager,
replaces the program, keeps config and state and starts it again. `--client-only`
retains program-only installation; `--observation-interval-seconds` matches the
service installer. With a system unit or LaunchDaemon present, it refuses before
changing anything and names `scripts/migrate-service-to-per-user.sh`.
<!-- llmlint: ignore-end[instruction_layer_localized, agents_md_durable_and_terse] -->

On Windows the recommended pair is the **per-user** one, `windows-scheduled-task`:
the server runs as the person using the machine, from their own profile, and no
step from the first install through an upgrade, a sign-in or a configuration
change needs an elevated PowerShell. The service pair, `windows-service`, stays
exactly as supported as before, as the **isolated** option for a host that wants
an operating-system boundary between the agent and the person. The per-user
install runs only while its user is logged on, and its supervision turns run as
that user — so the agent could read the operator's own client configuration, and
the per-actor policy becomes a guard rail rather than a hard boundary.

The three routes are three ways of *obtaining* the program, so a reader takes
one of them whatever platform they are on rather than one per platform. What is
per platform is the pair of commands after them: each service manager the
supported-platform list names states its own installer command and its own start
command, in that order, and a platform's pair is the one its own service-manager
column names. Route 3 goes one level further down, because a shell script is not
a route a Windows machine can take: it states one fetch command per install
script behind it, and every platform this list answers `install path: yes` for is
reached by exactly one of those scripts.

### The three routes

These three routes are alternatives reaching the same program: take one of them,
not all three. Which package manager the machine in front of you already has is
not something this repository gets to assume, and the third route needs neither
of them. Every route puts a program **already built for the platform** on your
path, so none of them needs a Rust toolchain on the target host and none of them
compiles anything there — the target host is the small machine beside the
printer, which is the worst place to compile a Rust workspace. (`cargo install
printobserver` is a developer path and is deliberately not one of these three.)

#### Route 1 — the Python package registry

An ordinary install of this repository's CLI-capable distribution
`printobserver-cli`: a wheel carrying the `printobserver` program already built
for the platform. Made executable by the `sdks` node.

```console
pip install printobserver-cli
```

#### Route 2 — the JavaScript package registry

An ordinary global install of the CLI-capable distribution of that registry —
the same distribution name and the same command — with the platform-specific
program carried in a per-platform artifact the package manager selects for the
caller's operating system and processor. Made executable by the `sdks` node.

```console
npm install -g printobserver-cli
```

#### Route 3 — the bundled install script

<!-- llmlint: ignore[instruction_layer_localized, agents_md_durable_and_terse] This section is the authoritative source of the install path: `just check-repo` reads route 3's scripts, the platforms each reaches and their fetch commands out of it, and the README is derived from it. suppressions.toml has the full reasons. -->
One route, with one committed script per family of platform behind it: the
shell script for Linux and macOS, and the PowerShell script for Windows, each
fetched by the one-line command its own platform runs. Both do the same thing
against the same artifact and the same checksum file: work out the caller's
platform, refuse one the release publishes nothing for rather than guess,
download the prebuilt release artifact for it **and** the release's checksum
file, verify the digest before anything reaches a path, unpack into a directory
of their own, put the program where the caller asked, and say what to do next.
This is the route for a machine that has neither package manager.

`scripts/install.sh` is the shell form, for every Linux and macOS platform the
list names:

```console
curl -fsSL https://raw.githubusercontent.com/nickderobertis/printobserver/main/scripts/install.sh | sh
```

It defaults to the newest release and a default directory, and also accepts a
pinned release and an install directory:

```console
curl -fsSL https://raw.githubusercontent.com/nickderobertis/printobserver/main/scripts/install.sh | sh -s -- --version v0.1.0 --to ~/.local/bin
```

<!-- llmlint: ignore[instruction_layer_localized, agents_md_durable_and_terse] This section is the authoritative source of the install path: `just check-repo` reads route 3's fetch commands out of it, and the README is derived from it and held to it. suppressions.toml has the full reasons. -->
`scripts/install.ps1` is the PowerShell form, for every Windows platform the
list names, fetched the way PowerShell — Windows PowerShell or a newer one —
fetches and runs a script:

```powershell
irm https://raw.githubusercontent.com/nickderobertis/printobserver/main/scripts/install.ps1 | iex
```

It takes the same two options, passed the way PowerShell passes options to a
fetched script:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/nickderobertis/printobserver/main/scripts/install.ps1))) -Version v0.1.0 -To C:\Tools\printobserver
```

### Then, check what you installed

Whichever route you took, run the program. It prints the version it is, and
that is the one thing the three commands above cannot tell you: a package
manager that unpacked a program nobody can run exits zero, and so does an
install script that put a file on your path. This is where an install that
worked stops looking like one that did not.

```console
printobserver --version
```

### Then, in order — two commands

A service pair runs with the host's administrative privilege — as root on Linux
and macOS, in an elevated PowerShell on Windows — and which pair you run is your
platform's own: the supported-platform list's service-manager column names it,
and its per-user column names the per-user pair, which runs with none. The first
of a service pair puts the service in place and the second starts it, and one
subsection below states one pair, headed by the manager it belongs to. Every service
manager that list names a platform the install path targets under has a pair
here, and no manager it does not name has one. A manager whose platforms all
answer `install path: no` may have one too: a pair is owed once the routes reach
a platform of that manager and permitted before they do, because a service is
proven on its platform before that platform's routes are, and the pair is the
same either way.

**Enabling and starting is a command of its own rather than something the
installer does, and the reason is that this service commands a 3D printer.**
Installing a package must not, as a side effect, start a process that can move a
machine, so starting the supervisor stays a decision somebody takes rather than
something that happens while they are installing. Do not fold these two steps
back together, in any service pair.

**The per-user pair is the one exception, and it is one by design.** Its
installer is the person's own install of a server for themselves, so running it
is the decision to supervise: it registers the task and starts it, and its second
command restarts the server once the steps between the two have been taken. The
rule above stays for every service manager — no service installer starts a
service or registers it to start by itself.

`just check-repo`'s `service-install` reads this section beside the tree and
refuses one in which the service's name or the installer's path differs from
what is written below, or in which that installer runs anything its manager's
rules forbid.
What it reads for a platform is that platform's own service-manager column, so
each service manager here is read against its own pair and its own rules —
`repo-policy.toml`'s `service.managers.<manager>` — rather than against
systemd's.

What makes the three routes executable is the `sdks` node, and what makes the two
commands executable is the `server` node — each held to this section.

#### systemd

The first is the installer the `server` node ships, committed at
`scripts/install-service.sh`: it puts the binary, the state directory, the
configuration and the systemd unit in place. The second enables and starts the
unit, whose name is `printobserver.service`. Made executable by the `server`
node.

```console
curl -fsSL https://raw.githubusercontent.com/nickderobertis/printobserver/main/scripts/install-service.sh | sudo sh
```

```console
sudo systemctl enable --now printobserver.service
```

#### launchd

The first is the same installer, which on macOS puts the binary, the state
directory, the configuration and a launchd property list in place, and loads
none of them. The second loads the property list into the system domain, which
starts the service and has launchd start it at every boot after; its label is
`io.github.nickderobertis.printobserver`. Made executable by the `server` node.

```console
curl -fsSL https://raw.githubusercontent.com/nickderobertis/printobserver/main/scripts/install-service.sh | sudo sh
```

```console
sudo launchctl bootstrap system /Library/LaunchDaemons/io.github.nickderobertis.printobserver.plist
```

#### systemd-user

<!-- llmlint: ignore-block[instruction_layer_localized, agents_md_durable_and_terse] Linux recommended manager pair: This task requires the root install-path section to be the authoritative cross-platform contract. The README and check-repo derive these commands and constraints from it; moving them elsewhere would break that required single source. -->
The recommended Linux pair, as yourself. Made executable by the `server` node.

```console
curl -fsSL https://raw.githubusercontent.com/nickderobertis/printobserver/main/scripts/install.sh | sh
```

```console
systemctl --user restart printobserver.service
```
<!-- llmlint: ignore-end[instruction_layer_localized, agents_md_durable_and_terse] -->

#### launchd-agent

<!-- llmlint: ignore-block[instruction_layer_localized, agents_md_durable_and_terse] macOS recommended manager pair: This task requires the root install-path section to be the authoritative cross-platform contract. The README and check-repo derive these commands and constraints from it; moving them elsewhere would break that required single source. -->
The recommended macOS pair, as yourself. Made executable by the `server` node.

```console
curl -fsSL https://raw.githubusercontent.com/nickderobertis/printobserver/main/scripts/install.sh | sh
```

```console
launchctl kickstart -k "gui/$(id -u)/io.github.nickderobertis.printobserver"
```
<!-- llmlint: ignore-end[instruction_layer_localized, agents_md_durable_and_terse] -->

#### windows-scheduled-task

<!-- llmlint: ignore[instruction_layer_localized, agents_md_durable_and_terse] This section is the authoritative source of the install path, which `just check-repo` reads out of the root file for every manager and holds the README and CI jobs to; the per-user pair is stated here beside the others. suppressions.toml has the full reasons. -->
The recommended pair on Windows; neither command is elevated. The first, the third route's script with no switch, installs and starts the server as you under a Scheduled Task named `printobserver`, upgrades in place when run again, and refuses a host the service is on; the second restarts it. `Disable-ScheduledTask -TaskName printobserver` stops supervising, and `-ClientOnly` installs the program alone. Made executable by the `windows-scheduled-task` node.

```powershell
irm https://raw.githubusercontent.com/nickderobertis/printobserver/main/scripts/install.ps1 | iex
```

```powershell
Stop-ScheduledTask -TaskName printobserver; Start-ScheduledTask -TaskName printobserver
```

#### windows-service

The isolated option on Windows, for a host that wants the agent kept out of the
person's account.

<!-- llmlint: ignore[instruction_layer_localized] This section is the authoritative statement of the end-user install path, which `just check-repo` reads out of the root file for every service manager and derives the README and CI jobs from; the task requires the Windows pair here, in the per-platform shape, beside the systemd one. suppressions.toml has the full reason. -->
Both run in an elevated PowerShell — Windows PowerShell or a newer one. The first
is the Windows form of the same installer, committed at
`scripts/install-service.ps1`: it puts the program under `Program Files`, the
state directory and the configuration under `ProgramData`, and the service's
registration with the service control manager in place — registered to start
**on demand**, as its own virtual account `NT SERVICE\printobserver`, and to be
brought back by the manager five seconds after its process ends abruptly. The
second sets the service, whose name is `printobserver`, to start automatically
and starts it; it is the one command that enables anything, because the service
control manager has no way to declare an automatic start without taking it, and a
registration the installer wrote as automatic would start the supervisor at the
next reboot whether or not anybody ran this command. Made executable by the
`windows-service` node.

```powershell
irm https://raw.githubusercontent.com/nickderobertis/printobserver/main/scripts/install-service.ps1 | iex
```

```powershell
Set-Service -Name printobserver -StartupType Automatic -Status Running
```

### Between the two commands, install the agent's skill

<!-- llmlint: ignore[instruction_layer_localized, agents_md_durable_and_terse] This section is the authoritative source of the install path: `just check-repo` reads this step's commands out of it and holds the README to them. suppressions.toml has the full reasons. -->
The supervising agent's skill is not part of the program: the service reads the installed skill `supervisor.skill_path` names, which the installer's configuration puts at `skills/printobserver/SKILL.md` under the state directory — a home the systemd unit hides could not be read — and a configuration naming no readable skill, one written before this step existed included, refuses to start until this step is taken and that line is there. So after the installer and before the command that starts the service, install it there as the host's administrator: as root on Linux and macOS, in the elevated PowerShell on Windows. Its one prerequisite is GitHub CLI 2.100.0 or later, the first release with `gh skill`; no GitHub sign-in is needed, because the repository is public and `gh skill install` reads it unauthenticated.

On Linux and macOS:

```console
sudo gh skill install nickderobertis/printobserver printobserver --dir /var/lib/printobserver/skills
```

On Windows:

```powershell
gh skill install nickderobertis/printobserver printobserver --dir C:\ProgramData\printobserver\state\skills
```

<!-- llmlint: ignore[instruction_layer_localized, agents_md_durable_and_terse] This section is the authoritative source of the install path, which `just check-repo` reads out of the root file and holds the README and CI jobs to. suppressions.toml has the full reasons. -->
For the per-user install, as yourself, under its own state directory:

```powershell
gh skill install nickderobertis/printobserver printobserver --dir $env:LOCALAPPDATA\printobserver\state\skills
```

<!-- llmlint: ignore-block[instruction_layer_localized, agents_md_durable_and_terse] Unix per-user skill destinations: This task requires the root install-path section to be the authoritative cross-platform contract. The README and check-repo derive these commands and constraints from it; moving them elsewhere would break that required single source. -->
For the per-user install on Linux:

```console
gh skill install nickderobertis/printobserver printobserver --dir "${XDG_STATE_HOME:-$HOME/.local/state}/printobserver/skills"
```

On macOS:

```console
gh skill install nickderobertis/printobserver printobserver --dir "$HOME/Library/Application Support/printobserver/state/skills"
```
<!-- llmlint: ignore-end[instruction_layer_localized, agents_md_durable_and_terse] -->

### Between the two commands, issue the operator's credential

<!-- llmlint: ignore[instruction_layer_localized, agents_md_durable_and_terse] This section is the authoritative source of the install path: `just check-repo` reads this step's commands out of it and holds the README to them. suppressions.toml has the full reasons. -->
The service keeps no credential an operator could authenticate with — only its
verifier, so that nothing a supervision turn can read authenticates as the
operator. So after the installer and before the command that starts the service,
issue yourself a credential as yourself, unprivileged: this writes it into your
own client configuration, readable by you alone, and prints one
`api.credential_verifier` line. Put that line in the server's configuration,
above its first table. Until it is there, the service supervises and refuses
every operator request.

On Linux and macOS:

```console
printobserver credential issue
```

On Windows, from a PowerShell that is not elevated:

```powershell
& 'C:\Program Files\printobserver\printobserver.exe' credential issue
```

<!-- llmlint: ignore[instruction_layer_localized, agents_md_durable_and_terse] This section is the authoritative source of the install path, which `just check-repo` reads out of the root file and holds the README and CI jobs to. suppressions.toml has the full reasons. -->
For the per-user install, the Linux and macOS command, as yourself; it names the per-user configuration its line goes into.

### Between the two commands, sign in the agent's harness

On every event the service runs the harness `supervisor.harness` names, as its
own user, whose unit hides every home. So after the installer and before the
command that enables the service, install that harness's program where the
service user's path finds it — as root, one of these two — and sign it in once
as that user with `printobserver sign-in`, which keeps the sign-in under the
state directory, where every supervision turn reads it. It reads `state_dir` and
`supervisor.harness` alone, starts nothing and reaches no printer. Made
executable by the `printobserver` command's own `sign-in`.

```console
sudo npm install -g @anthropic-ai/claude-code
```

```console
sudo npm install -g @openai/codex
```

```console
sudo -u printobserver /usr/local/lib/printobserver/printobserver sign-in
```

<!-- llmlint: ignore[instruction_layer_localized] The Windows form of the sign-in step belongs to the same authoritative install-path section, between the same two commands, as the Unix form above it. suppressions.toml has the full reason. -->
On Windows the service's virtual account cannot be signed in to, and does not
need to be: the sign-in is kept under the state directory, which the installer
made the service account's to read, so it is taken from the same elevated
PowerShell the two commands run in — the harness installed for every account
with `npm install -g`, as above and without `sudo`, and then:

```powershell
& 'C:\Program Files\printobserver\printobserver.exe' sign-in
```

<!-- llmlint: ignore[instruction_layer_localized, agents_md_durable_and_terse] This section is the authoritative source of the install path, which `just check-repo` reads out of the root file and holds the README and CI jobs to. suppressions.toml has the full reasons. -->
For the per-user install, the harness is installed and signed in as you; with no `--config`, `sign-in` reads the per-user configuration:

```powershell
printobserver sign-in
```

<!-- llmlint: ignore-block[instruction_layer_localized, agents_md_durable_and_terse] Per-user harness installation commands: This task requires the root install-path section to be the authoritative cross-platform contract. The README and check-repo derive these commands and constraints from it; moving them elsewhere would break that required single source. -->
Once the service is started, `printobserver check-harness` asks it whether
this harness can run a turn as the service runs one, signed in in that same
directory; its `next_step` is `printobserver sign-in` when a sign-in would fix
it.

For every per-user install, install the harness as yourself:

```console
npm install -g @anthropic-ai/claude-code
```

Or:

```console
npm install -g @openai/codex
```
<!-- llmlint: ignore-end[instruction_layer_localized, agents_md_durable_and_terse] -->

### Moving a Unix service install to the per-user one

<!-- llmlint: ignore-block[instruction_layer_localized, agents_md_durable_and_terse] Unix migration contract: This task requires the root install-path section to be the authoritative cross-platform contract. The README and check-repo derive these commands and constraints from it; moving them elsewhere would break that required single source. -->
Run the one privileged step for SUDO_USER, on Linux or macOS:
The command forwards each Linux XDG directory only when you have set it, because
sudo otherwise strips those variables. Unset directories keep their defaults.

```console
curl -fsSL https://raw.githubusercontent.com/nickderobertis/printobserver/main/scripts/migrate-service-to-per-user.sh | sudo env ${XDG_CONFIG_HOME+"XDG_CONFIG_HOME=$XDG_CONFIG_HOME"} ${XDG_STATE_HOME+"XDG_STATE_HOME=$XDG_STATE_HOME"} sh
```
<!-- llmlint: ignore-end[instruction_layer_localized, agents_md_durable_and_terse] -->

<!-- llmlint: ignore-block[instruction_layer_localized, agents_md_durable_and_terse] Configured state migration source: The root install-path section is the authoritative migration source-choice contract. It must state that configured absolute state directories are copied, matching Windows, and README and journeys derive that behavior here. -->
The source record is the absolute `state_dir` named in the service configuration,
including a nondefault location; the installed default is `/var/lib/printobserver`.
A config with no `state_dir` is refused without inserting a field, as on Windows.
With `--root`, that source and the per-user destinations are staged below the root.
<!-- llmlint: ignore-end[instruction_layer_localized, agents_md_durable_and_terse] -->

<!-- llmlint: ignore-block[instruction_layer_localized, agents_md_durable_and_terse] External skill rewrite contract: The authoritative install-path section must state the accepted external-skill case and its reinstall step, matching Windows; README and installer consumers derive this behavior from the root contract. -->
A plain-string `supervisor.skill_path` outside the service layout is accepted and
rewritten too, as on Windows; the installer's next steps reinstall the skill
under the user state directory.
<!-- llmlint: ignore-end[instruction_layer_localized, agents_md_durable_and_terse] -->

<!-- llmlint: ignore-block[instruction_layer_localized, agents_md_durable_and_terse] Unix migration safety contract: Required authoritative install contract; README and check-repo derive it here. -->
It refuses without sudo, without an invoking user, without the system registration,
config or state, with an existing per-user config or state, with overlapping paths,
or with a configuration whose state_dir and supervisor.skill_path are not plain
strings in their required tables. It stops the system service before copying the
configuration and all configured state, including database WAL/SHM, images,
session and harness directories, skills, assets and verifier. Only state_dir and
supervisor.skill_path change. Copies belong to the invoking user and are verified
by SHA-256 before disabling and removing the system registration; verification
failure removes the copies and leaves the stopped system registration and original
files in place. It retains /etc/printobserver, /var/lib/printobserver,
/usr/local/lib/printobserver and the service account, printing removal instructions
and the unprivileged install and sign-in steps. `--root` stages the service layout
and destination home below a throwaway root for journeys.

The Unix migration accepts only the factory config's tables: `[octoprint]`,
`[supervisor]`, `[ingress]`, `[safety]`, `[safety.allowed]`, `[safety.actions]`,
optional `[camera]`, `[obico]`, `[spools]`, and the credential's `[api]` form.
Each may be declared once, including a parent after its children. Spaces around
names/dots and trailing comments are allowed. Unknown, malformed, duplicate,
quoted, escaped or array-of-tables headers refuse before stopping the service.
At the root, only `state_dir`, `listen` and the factory's exact dotted
`api.credential_verifier` key are accepted. That dotted form cannot be combined
with `[api]`. Inside a table, keys must be bare, except the factory's double-quoted
`"tool_target:<nonnegative integer>"` keys under `[safety.allowed]`. Every other
quoted key, dotted key and duplicate key is refused. Values may be strings
(including multiline strings), booleans, signed 64-bit integers, floats, arrays,
or inline tables with bare keys; inline tables must keep their separators on one
line. Dates, times and nesting deeper than 64 containers are unsupported. Every
non-comment line must belong to one of these forms. Unsupported or malformed
headers, keys and values refuse with a line number before any service or
destination change. Edit the source into that generated form or migrate by hand.
<!-- llmlint: ignore-end[instruction_layer_localized, agents_md_durable_and_terse] -->

### Moving a Windows service install to the per-user one

<!-- llmlint: ignore[instruction_layer_localized, agents_md_durable_and_terse] This section is the authoritative source of the install path: `just check-repo` reads the migration's commands out of it and holds the README to them. suppressions.toml has the full reasons. -->
One elevated step, `scripts/migrate-service-to-per-user.ps1`, moves a service install's configuration and record to a user's per-user install and deletes the service once the copy verifies; `-LocalAppData` and `-User` name that user.

```powershell
irm https://raw.githubusercontent.com/nickderobertis/printobserver/main/scripts/migrate-service-to-per-user.ps1 | iex
```

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/nickderobertis/printobserver/main/scripts/migrate-service-to-per-user.ps1))) -LocalAppData C:\Users\operator\AppData\Local -User PRINTPC\operator
```

<!-- llmlint: ignore[instruction_layer_localized, agents_md_durable_and_terse] This section is the authoritative source of the install path, which `just check-repo` reads out of the root file and holds the README and CI jobs to. suppressions.toml has the full reasons. -->
Then, as that user, the per-user pair's first command, which keeps the copied configuration, and `printobserver sign-in`.

## The registry install-path proof

The one thing that says this repository is installable: each of the three
routes above taken from its own registry, and what it installed run — and,
beside them, each of the three clients taken from the registry a dependent
takes it from, with its own smoke check run against the supervisor the same
release's asset carries.

```console
just test-install-proof
```

`PRINTOBSERVER_PROOF_VERSION` names the version under test — never the number in
this tree, because what a user gets is whatever the registry is serving.

**It is not one of `just check`'s tiers** and `just check` does not invoke it: it
reads the real registries, so over a change it could only report what was
published before that change. It runs after a release — for the version that
release cut, read off the tag at the run's commit, and after a dispatched
publish too, for the version that dispatch published, read off the record the
dispatched run uploads — on a manual invocation, and on this schedule:

[//]: # (BEGIN install-proof-schedule)
- cron: `0 6 * * 1`
[//]: # (END install-proof-schedule)

**No job proves a shipped artifact over a build of the working tree.** A
change's own proof of what it built — `just prove-client-*` and `just
prove-route-*`, which build from the committed tree and install into an
environment holding no copy of these sources — is the end-to-end tier's, inside
the gate, and `just check-repo`'s `artifact-jobs` refuses a workflow job running
one: on a pull request such a job reports on a build nobody installs, and starts
one runner per supported platform to do it, which on the hosted macOS runners is
a cost no change should pay. The six proofs a job runs are the registry's, in
`install-path.yml`, on the triggers above.

**One cell at a time, by hand.** `.github/workflows/platform-dispatch.yml` runs
exactly one job of `ci.yml` or of `install-path.yml` on exactly one supported
platform, named as the two inputs of a manual dispatch, and no other job — one
hosted macOS runner rather than every job's, on a branch, without pushing to it.
What runs where is decided by the committed script `repo_checks.dispatching`
(`just dispatch-resolve`, `just dispatch-run`) rather than by the workflow's own
expressions, so `tests/repo-e2e-independent` drives the selection on a host that is not a
runner; the forge dispatches a workflow only from the default branch, so the
workflow's own first run exists only after it merges. `just check-repo`'s
`platform-dispatch` holds the workflow to that shape: `workflow_dispatch` alone,
the two inputs, the platform input to the supported-platform list, and the job
input to the platform-matrixed jobs of those two workflows.

## Commits, releases, and merging

**Merge model.** A change reaches `main` through a pull request, squash-merged,
with auto-merge on and head branches deleted. **`main` takes no direct push.**
The pull request title becomes the squash subject, which is the commit release
automation reads, so it is linted against Conventional Commits by a step of the
required `lint` job.

The status contexts required to be green before a pull request can merge. These
are **check-run names, not job keys**: a branch-protection rule names a check by
the name GitHub reports it under, and a matrixed job reports one check run per
cell. That is why `test` appears once per platform, and every cell of a required
job is required, because a job required on one platform and not the other is a
merge path the other never blocked — and why `lint`, which runs once, appears
with no platform in its name at all.

**One pull-request push runs eight jobs, none of them sharded**, all of
`ci.yml`: `lint` once, one `test (<platform>)` per supported platform,
`skilltest` and `budgets`. `just ci-lint` and `just ci-test` split `just check`'s
work by the `platform:independent` tag, so together they run every tier, each
project's once, and a test drives both through the real recipes to hold that.
Only `budgets` waits on another job. `lint`'s last step, the supply chain,
reports and gates nothing, because an advisory published upstream is no defect
of the change it lands on.

**The Python coverage floor is ruled on by the required `budgets` context.** A
Python source and the tests measuring it can sit on the two sides of the
`platform:independent` tag — `repo-checks`' sources are measured by
`repo-checks-host` too, and `release-artifacts`' by `release-artifacts-independent`
— so neither half's report is the code the whole gate measured. Each half keeps
its Python data and uploads it, and `budgets` combines `lint`'s with each
platform's and holds every platform to the 95% floor, leaving out that platform's
own `pragma: unreached` lines (`just coverage-combine`). The Rust floor stays
with each `test` job, whose half carries every crate's tests.

The `test` matrix interpolates the cell's platform id into its own `name`, so
GitHub takes that name verbatim and the contexts are `test (<platform>)`. A
`name` interpolating nothing would have GitHub qualify it instead, appending the
cell's whole matrix entry — which puts the runner in the context beside the
platform, so moving a platform to a newer runner image would rename a required
check and block every pull request until somebody edited the protection. Do not
unqualify that name: that is a rename, and it strands the contexts the record
below names for that job. What matters is that the record spells each context
the way the job actually reports it, because a context named here that nothing
reports blocks every pull request forever.

**Every budget's history is read from one system's upload.**
`.github/budget-results.yaml` lists, for each budgets file, the command that
checks it, the report that saves, the job, its one system — Linux x86_64 for
all of them — and the one `budget-check-results-*` artifact the history reads;
every other leg uploads under `budget-check-other-*`, which nothing reads. A
new budgets file, budget or measuring job lands with its entry, and
`github-workflows:test` refuses one without. `nx.json`'s target defaults save
every `budgets` target's report under `budget-reports/`. `budgets` ends by
collecting those reports with `onebudgetspec-github-action`, which runs no
budget and cannot fail that required job; on a push to `main` it takes the
merged pull request's figures, so each push has a concurrency group of its own.

**Every job of a pull-request run is held to one hour, and the run to eight
jobs.** The root `budgets.yaml` registers `ci-check-time` — the run's longest
job, from its start to its end, over every job but `budgets` — and
`ci-job-count` — the jobs that took a runner across every run the push started —
and is the one place either threshold is written. The `budgets` job measures
both off the run's recorded jobs once every other job has ended, whatever each
concluded, and fails over either on a pull request; every job's own
`timeout-minutes` is 60, and the `budgets` job's 10, so the one job the line
leaves out is bounded too. A job queued for a runner is GitHub's capacity rather
than this repository's work, so every queue is reported and none is charged. A
job over the line is brought under by making its work faster, never by sharding
it, dropping a platform or leaving a suite out of a job, and never by loosening
the budget.

The record names the contexts the committed workflows report, which is not
always what the live protection requires: a person applies that. A change that
renames a required context lands with its protection swap still pending — the
protection goes on requiring the old names, which nothing reports any more — so
the swap and the merge of that change belong to one window.

[//]: # (BEGIN required-checks)
- `lint`
- `test (linux-x86_64)`
- `test (linux-aarch64)`
- `test (macos-aarch64)`
- `test (windows-x86_64)`
- `test (windows-aarch64)`
- `budgets`
- `skilltest`
[//]: # (END required-checks)

`just check-repo` derives those contexts from the committed workflows and refuses
a record that disagrees with them. Applying the settings themselves to the
repository is a person's action through GitHub.

**The gate's two tiers, and where each runs.** The tier is a parameter of the
same recipes, never a second gate: `just check` runs the **affected tier** —
the projects a change reaches from an explicitly derived base, never Nx's
implicit one — and `just check all` the **broader tier**, every project. Both
run the graph targets `format-check`, `lint`, `typecheck`, `test`, `build` and
`test-e2e`; no target is promoted out of the affected tier. The affected tier fails closed to the whole graph rather than to nothing: with no
base to derive, or over a file no project owns, which the graph cannot trace to
the suites that read it. Coverage holds the same 95% floors at both. The Rust
floor is always over every crate: an affected run reaching any crate runs every
project that measures one, because a crate under the floor alone is carried by
the rest, and a subset would fail over a change that lowered nothing. The Python
floor is over the sources of the projects reached. The
repository-level steps — the Windows-target lint, `lint-workflows` and
`check-repo` — run whole at either tier.

The release model decides where the sweep runs, and it is not continuous
integration. release-plz opens a release pull request and updates it on every
push to `main`, so one release can carry several merges: the commit that ships is
not one any merge's run swept. That pull request runs the affected tier like any
other — `ci.yml` has no tier of its own for it — and the full sweep is `just
check all`, run by hand where a release wants one. A push to `main` runs
`budgets` alone, because the pull request that landed it ran every other job on
the merge of its head into `main`; `warm.yml` then compiles each platform's
`test` work into the caches the next pull requests restore. `just gate-tier`
still tells the release pull request apart, by its `release-plz-` head branch,
for the one measurement only it pays for (`just budgets-release-pr`). The
required check names are the same at either tier.

Outside both tiers: the integration tier runs in every `test` job, the
real-print suite where its own first step says it is owed, the Obico tier and
the registry install-path proof on their schedules, and the real-printer smoke
only by hand.

**Which subjects release.** `repo-policy.toml`'s `commits.release_types` is the
source: **`feat`, `fix` and `perf`** cut a release (and `!` / `BREAKING CHANGE`
raises the bump); `docs`, `test`, `chore`, `ci`, `refactor`, `build`, `style`
and `revert` are valid subjects that release nothing. `release-plz.toml`'s
`release_commits` regex and the committed `commit-msg` hook are held to that
same list by `just check-repo`. Pre-1.0 Cargo rules apply: `feat`/`fix`/`perf`
bump the patch, `!`/`BREAKING CHANGE` bumps the minor.

That rule is over subjects a *person* writes. Publishing a branch merges the base
into it first, and git writes that merge commit's subject itself — `Merge
remote-tracking branch 'origin/main' into <branch>`. The hook admits that commit
by its **state** rather than by its wording: `MERGE_HEAD` is in the git directory
exactly while git is completing a merge, and absent for an ordinary commit
whatever its subject says. Do not read the subject instead — `Merge branch 'main'`
typed by a person is textually identical to what git writes, so a rule matching
the wording hands anybody a bypass of the whole convention by typing one word. A
subject somebody types is held to the type list exactly as before, that wording
included. The exemption is the hook's alone: `just check-pr-title` has none,
because a title is always typed and no merge commit reaches `main` under
squash-merge. Without it no branch of this repository could be published once
`main` had moved under it, which is a failure that arrives after the work is
finished.

**How a release happens.** `.github/workflows/release-plz.yml` fires on every
push to `main`. `release-plz release-pr` opens the release pull request under
`RELEASE_PLZ_TOKEN` — the workflow's built-in token is deliberately not used,
because a pull request opened by it does not trigger the workflows that gate
it. On the push that pull request's merge makes, `release-plz release` tags,
cuts the GitHub Release and publishes
every crate under `CARGO_REGISTRY_TOKEN`. Nobody hand-edits a version,
hand-tags, or runs a publish with their own credentials. The same workflow
dispatched by hand on `main` for an existing release tag is not that hand-run:
it builds the tag's own tree's artifacts and publishes them with the publisher
at the dispatched ref, through the same jobs, the same publisher and the same
secrets read in CI, with an operator's credentials nowhere — and it runs the
release program not at all, so a dispatch can finish a release and never cut
one.

**Publishing never waits on drafting, and the artifacts follow only a cut
release.** Drafting the next release's pull request compares each package
against the registry and can die doing it; that must not stop a publication
that is ready. And the publishing step exits zero having released nothing —
every ordinary push — while the Python and JavaScript registries refuse a
version they already serve, so the artifact build and publish are gated on what
that step *answered* it released, never on its exit status. `just check-repo`'s
`release-gating` reads the workflow for both, and
`tests/repo-e2e-independent/tests/test_release_workflow_journey.py` runs the committed
workflow under the forge's scheduling rules to prove them.

**Every release is a release of all thirteen crates, at one version.** They
inherit one `[workspace.package] version`, so `release-plz.toml` puts every
crate in one `version_group`, and every requirement one crate makes of another
is inherited from its `[workspace.dependencies]` entry rather than written in
the crate's own manifest. Without both, a change touching some crates drafts a
version every crate moves to while the others' requirements stay behind, and
`cargo update` refuses the draft.
`tests/repo-e2e-independent/tests/test_release_path_journey.py` drafts a release of one
crate in the required gate to hold this.

**When nothing is releasing, read the open `release-broken` issue first.** The
release workflow keeps it open, naming every failing run, while drafting or
publishing fails on `main`.

**A publish that stopped partway has two recoveries, and neither is a
hand-run.** A failed `publish` job of a release published under the resumable
publisher is re-run — GitHub's own re-run, with nothing cleaned up and nothing
moved first. A release cut before that publisher existed, or one whose re-run
cannot reach the fixed publisher because the run checked out a commit that
predates it, is finished by dispatching the workflow for its tag, which builds
the tag's own tree and publishes with the publisher at `main`. Both are safe
because `just publish-artifacts` decides per artifact rather than per run — one
its registry already serves is skipped and reported, every artifact is
attempted whatever an earlier one answered, and the job fails at the end naming
each refusal in the registry's own words — and because a dispatch is held, at
`release`, to a run on `main` and a tag that exists whose tree is the release
it names. **The
forge upload is exercised only against the stand-in** in
`tools/release-artifacts/src/release_artifacts/standin.py`, because nothing in
this repository may write to the real forge; the install-path workflow that
runs after a release publishes is where it is first proven against GitHub.
`just check-repo`'s `release-gating` and `release-dispatch` hold the workflows
to both shapes.

**`release-targets.toml` is the producer declaration `onevcs` reads**, in the
schema onevcs's `docs/contract.md` fixes, and that reader refuses any key the
schema does not declare. So add no key of this repository's own there: a fact
only this repository's tooling reads goes in `repo-policy.toml`'s
`[release.targets]`, keyed by the target's `id`, beside each target's `route`
and `built_by`. A target's `name` is what consumers and a host's release rules
call it by — `github-release` above all, which a consumer installing from the
forge waits on — so renaming one is a change to every consumer naming it.

<!-- llmlint: ignore-block[instruction_layer_localized, agents_md_durable_and_terse] The task adding the probe requires the root to say what it answers per registry, its three outcomes and the recipe that runs it; `tools/repo-checks/AGENTS.md` keeps only why. suppressions.toml has the full reason. -->
**The declaration's `probe` is `tools/repo-checks/src/repo_checks/release-probe.sh`.**
`onevcs` runs it with one target's `id` as its argument, from the repository
root with `PATH` and `HOME` alone. Its three outcomes: **released**, one version
line and exit 0; **no release**, nothing and exit 0; **not answered**, a
non-zero exit with the reason on stderr. No release is crates.io's null
`max_stable_version`, a 404 from PyPI or from npm, or github.com redirecting
`releases/latest` to the bare releases page. Released is that field, PyPI's
`info.version`, npm's `latest` dist-tag — scoped names included — or the tag
that redirect names, without its `v`, once that release carries `SHA256SUMS`.
A server error, an unreadable body, a release still lacking `SHA256SUMS` and an
`id` no `[[target]]` declares are not answered.

`just probe-registries` runs it over every declared target against the real
registries and fails on any not answered. `just prove-registry-script` calls
it, so it runs with the scheduled registry install-path proof, `just
test-install-proof`, and nowhere in the gate.
<!-- llmlint: ignore-end[instruction_layer_localized, agents_md_durable_and_terse] -->

`repo-policy.toml`'s `manifests.automation_owned` is the only set of manifests
permitted to carry a version field, and `just check-repo` enforces it: a version
anywhere else is one a person would have to hand-maintain.

<!-- llmlint: ignore[agents_md_durable_and_terse] Required content rather than history: the release-path repair had to record, beside the rule it departs from, why the workspace version was moved by hand, that it is one closed exception, and that every version after it is release automation's; the durable instruction — do not repeat this, fix the state instead — is unreadable without the exception it refuses to repeat. suppressions.toml has the full reason. -->
**The rule above has one recorded exception, and it is closed.** `0.1.0` →
`0.2.0` was written by hand on 2026-09-10, because `release-plz release-pr`
cannot draft while a tag names a version some publishable crate never published
— the state the first run left, with two scaffold crates at `0.1.0` and eleven
absent. Every version after it is release automation's. Do not repeat this to
unstick a run: `tests/repo-e2e-independent/tests/test_release_path_journey.py` drives the
drafting tool against a stand-in registry and refuses a tree at a tagged
version, which is the state to fix instead.

**Where a release's tag and GitHub Release come from.** One of each per
workspace version, both named `v<version>`, and both created by the
`printobserver` package after its own `cargo publish` — which release ordering
places after every other publishable crate's, because that crate depends on all
of them. One package rather than thirteen because release-plz tags and releases
*per package*, in release order, and under the one name every package renders
the second to publish dies creating a ref the first already created, leaving the
rest unpublished. So `release-plz.toml` turns creation off under `[workspace]`
and on for `printobserver` alone, which alone names its tag `v<version>`.

Every other package renders release-plz's default `<package>-v<version>` and
creates nothing under it. That name must stay its own: `release-pr` reads a
package whose rendered tag exists as one the registry already serves, and
stops the whole draft when it does not. Under a shared `v<version>`, every
crate added after a release did exactly that, and `printobserver-panels` held
up every release after `v0.13.1`. `just release-answer` folds each entry's
name into the one `v<version>`, and `[changelog] body` links each
section between `v<version>` tags rather than those names. A `v<version>` tag left standing on the forge
over an unpublished `printobserver` is the quieter failure: release-plz skips a
package whose tag exists *before* it asks the registry, so the program and its
tag's release never follow. The repair is to delete the tag and the GitHub
Release, never to move the version.
`tests/repo-e2e-independent/tests/test_release_tag_journey.py` holds the configuration to
this, and `tests/release-drafting` drafts a crate added after a release, over a
fixture workspace behind an edge of its own.

**Secrets.** `gh-secrets.json` is the authoritative list of the Actions secrets
this repository holds. A workflow may reference no secret outside it, spelled as
that manifest spells it, and `just check-repo` enforces that too.

## The dependency rule

The rule is an edge table, not a set of layers. `repo-policy.toml`'s
`crates.may_depend_on` is the source (`crates.may_depend_on_in_tests` for the
edges a crate's tests alone may add), and `just check-repo` holds every manifest
to it. The step that draws an edge
is the step that admits it in the table. Do not bring `printobserver-store-api`
back, yank it or republish it: it is no crate of this workspace and stays on
crates.io at `0.2.0`.

The same rule holds one level down, over vocabulary rather than over edges:
`printobserver-octoprint` is the only crate that may construct an `OctoPrint`
request, and `just check-repo` refuses one built anywhere else. Its own
`AGENTS.md` states the rule and why it is drawn there.

## Tests are the only QA loop

Never mock the layer under test. Drive the real artifact across real boundaries
the way a user does: the compiled binary as a subprocess, the real recipes, the
real checks. "Done" means every user-facing journey, happy path **and**
failure/recovery — not one smoke test. Coverage is a floor, not the target.

The end-to-end tier lives in `tests/repo-e2e*`. It drives bootstrap in a fresh
copy carrying no build products, dependency installation, hooks, repository
checks, release tooling, the opt-in smoke interface and the real OctoPrint
recipes. Its journeys are split into projects by what each exercises — the
gate, its tier selection, the clients, the printer recipes, the install
scripts, the installed service, the release's artifacts and registries, the
server — each edged only to what its journeys drive, so the affected tier runs
the ones a change can break; `tests/repo-e2e` holds their shared harness. A
journey that runs the real program edges on it; one that only carries it, as
an install script does, does not. A journey whose subject behaves the same on
every platform belongs to `tests/repo-e2e-independent`, tagged
`platform:independent` so CI may run it once; every other runs on every
platform, and the ones a run selects run as one pytest session
(`repo_checks.e2e_session`). `test_end_to_end_projects.py` is the record of
which file is whose, and refuses a journey no project collects. A journey
over a fixture of its own rather than a copy of this tree takes a project of its
own instead, edged to what it reads: `tests/release-drafting`. A gate that stops gating is not a silent failure: the next defective
change exposes it, so we do not run whole gates over defect copies to test that
the gate gates. Structural wiring has one deterministic proof instead:
`repo_checks.checks_repo.recipe_set`, reached by `just check-repo`, requires
`check` to invoke every tier in `repo-policy.toml` and refuses empty tiers.

<!-- llmlint: ignore[instruction_layer_localized] This is a repository-wide gate and merge-protection statement spanning the e2e project and CI workflows; neither project subtree alone owns which required job runs the OctoPrint tier. -->
**The OctoPrint tier runs in the required `test` jobs, beside their end-to-end
tier.** Every `test (<platform>)` context is a required check, and each runs
`just octoprint-up`, then `just ci-test`, whose `just ci-integration` runs `just
test-integration`, then `just octoprint-down`, on every pull request. The gate's
`test_octoprint_tier.py` keeps only what those steps do
not assert: from a clean copy of the tree, the process the bring-up started is
running, and the bring-down leaves it gone. It runs no second copy of the tier.

### The one journey, in three clients

The nine steps all three clients drive are declared once, in
`repo_checks.checks_journeys`, and each journey marks its own in its own
language's comments — `journey step 4: start`. `just check-repo`'s
`journey-completeness` holds every marker to the code beside it, so a step
deleted, renamed, or left with nothing under its marker is refused in whichever
client lost it.

**Only the orderings that are load-bearing are asked for**, and `ORDERINGS` is
the whole of them: the manifest is written before the print is started so the
print runs under it, both adjustments come after it has started and before
history is read so history has them to account for, and the print is cancelled
last. Everything else is the journey author's to arrange — which of the two
reads comes first, and where the call the client refuses to make is written,
prove the same thing in any order, and a check demanding one arrangement would
be a check over layout rather than over the walk.

**A call the client refuses to make is proven by a recording proxy in front of
the real supervisor**, and by nothing else. The seventh step is that a mutating
call with an empty reason reaches no server at all, and neither unchanged
history nor a client pointed at an address nothing listens on says that: a
request the server took and recorded nowhere leaves history unchanged, and a
client that can reach nothing reaches nothing whatever it is asked. What the
step asserts is that the proxy — which the same call *did* go through, one read
earlier — saw nothing.

## The real-print suite

<!-- llmlint: ignore-block[instruction_layer_localized] The task that made this suite required asks the root to say when it runs and that a flaky test is fixed at its cause; its own rules are in tests/skilltest/AGENTS.md. -->
`just skilltest` replays each real print with a `replay` through the real server
and harness, and every decision point must pass. A change to
anything `repo-policy.toml`'s `[skilltest] owed_paths` names, or an install
template's `[supervisor]` table, an `oneharness` package's release or the Claude
Code release in that table, runs the whole suite before it lands with every test
passing, and the `skilltest` job runs it on the same list. A flaky test is fixed
at its cause, never retried, excluded or tolerated. A change adding a module the
agent's context is built from adds it to that list.
<!-- llmlint: ignore-end[instruction_layer_localized] -->

`tests/skilltest/AGENTS.md` holds that suite's own rules.

## The real-print cases in Git LFS

The cases' G-code and frames under `tests/real-prints/` are Git LFS objects,
about 140 MB that only the paid suite reads, and no checkout downloads them:
`.lfsconfig` excludes them, because a checkout that pulled them would spend the
account's 10 GiB of monthly LFS bandwidth for nothing.

<!-- llmlint: ignore[instruction_layer_localized, agents_md_durable_and_terse] The task that moved the cases into Git LFS requires the root AGENTS.md to state how the suite and CI fetch them; the project's own rules are in tests/real-prints-lfs/AGENTS.md. suppressions.toml has the full reasons. -->
- **Only the suite fetches them.** Locally that is `just skilltest`, through `just real-prints-fetch`; in CI, the suite's job, through `tests/real-prints-lfs/ci-steps.yml` and its cache. Never make a gate test read a case's bytes — give it a plain copy of its own, as the Rust journeys have.
- **A host's `lfs.storage` is reused** by every clone on that host. Setting it
  is the host's provisioning, never this repository's.
<!-- llmlint: ignore[agents_md_durable_and_terse] The task that moved the cases into Git LFS requires AGENTS.md to name the git-lfs release bootstrap installs, and a test holds it to repo-policy.toml. suppressions.toml has the full reason. -->
- **git-lfs is part of the toolchain:** `just bootstrap` installs Git LFS 3.8.1 where a host has none. Never add a frame or a G-code on a host without it.

`tests/real-prints-lfs/AGENTS.md` holds that project's own rules.

## Suppressions

`suppressions.toml` is the only way to suppress a diagnostic here. Every
directive needs an entry naming the rule, the file, the site and a non-empty
reason, added in the same change. Nothing in the check asks whether a reason is
a *good* reason — that is for whoever reviews the change.

**Silencing a rule for a whole file is refused**, not allowlisted — in a
*configuration* file (a blanket `ignore`, a per-file glob, a crate lint set to
`allow`, a linter rule set to `off`) and by a file-level directive inside the
file itself (ruff's `noqa` file form, flake8's, mypy's `ignore-errors`,
`biome-ignore-all`, `eslint-disable` — each spelled here without its comment
marker so this document carries none). Both cover every line, including lines
written long after the reason was true, and neither names a site. Choosing which
rules run is not suppression and is left alone.

**One narrow exception, enumerated and enforced.** Every deterministic linter
and type checker here attributes each finding to a line, so a whole-file
directive from one of them is always broader than the finding it answers and is
refused with no exception at all. llmlint is the one tool with rules that are
about a file as a whole — whether a script's output is signal, whether its
inputs are validated — and for those a whole-file `ignore-file` directive is the
only shape that fits. `repo-policy.toml`'s `suppressions.whole_file_rules` names
exactly which rules that reaches; `just check-repo` refuses one naming any other
rule, refuses the same form from any other tool, and still requires the
directive's own allowlist entry and reason. Two such directives stand in the
tree today, both in `scripts/`, and both are listed in `suppressions.toml`.

Every other suppression is a single line answering a single finding. Where even
that is avoidable, avoid it: every subprocess goes through
`repo_checks.shell.run`, which resolves the executable against PATH, so `S607`
is fixed by construction and `S603` has one site rather than thirty-four. The
suites are written in the `repo_checks.expect` vocabulary rather than the
`assert` statement, so `S101` is enabled with nothing suppressing it anywhere.

## Keeping the allowlist current

The agent command allowlist is `.claude/settings.json`. `just check-repo`
derives the set of programs this repository's own recipes and graph targets
invoke and requires the allowlist to name exactly that set: no command missing,
and none beyond it. When a recipe starts calling a new program, the allowlist
entry lands in the same change.
