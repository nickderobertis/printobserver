// What holds `.github/budget-results.yaml` to this repository: every way the
// list, the budgets files, the workflows, the recipes and the Nx targets
// disagree about where a budget is measured, saved, uploaded and read from.
//
// The Nx targets are Nx's own answer, target defaults applied, and the recipes
// `just`'s own dump, so neither is a second reading of its configuration.

import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { parse } from "yaml";
import { condition, loadWorkflows, plan, template } from "../../lib/graph.mjs";
import { isObject } from "../../lib/util.mjs";
import { cleanEnvironment, GITHUB, ROOT } from "./histories.mjs";
import { pullRequestPayload } from "./lifecycle.mjs";

/** The action that collects what every job saved. */
export const COLLECTOR = "nickderobertis/onebudgetspec-github-action@v1";
const REPORTS = "budget-reports/";
const SAVED = "budget-check-";
/** The start of every upload no history reads. */
const OTHER = "budget-check-other-";
/** Directories whose budgets files that action never reads as a repository's own. */
const FIXTURES = new Set(["fixture", "fixtures", "__fixtures__", "testdata", "conformance"]);

/** @typedef {import("../../lib/graph.mjs").Workflow} Workflow */
/**
 * @typedef {object} Tree
 * @property {Record<string, any>} listed the list, as it parses
 * @property {Map<string, string[]>} budgets each budgets file's budget ids
 * @property {Map<string, Workflow>} workflows
 * @property {Record<string, any>} projects each Nx project's resolved configuration
 * @property {Map<string, string>} recipes each `just` recipe's body
 * @property {{id: string, runner: string}[]} platforms
 */

/** @returns {Map<string, string[]>} */
function budgetsFiles() {
  const files = execFileSync(
    "git",
    ["ls-files", "--cached", "--others", "--exclude-standard", "*budgets.yaml"],
    { cwd: ROOT, encoding: "utf8", env: cleanEnvironment() },
  )
    .split("\n")
    .filter((file) => basename(file) === "budgets.yaml")
    .filter((file) => !file.split("/").some((part) => FIXTURES.has(part)));
  return new Map(
    files.map((file) => [
      file,
      parse(readFileSync(join(ROOT, file), "utf8")).budgets.map((budget) => budget.id),
    ]),
  );
}

/** @returns {Record<string, any>} */
function nxProjects() {
  const directory = mkdtempSync(join(tmpdir(), "nx-graph-"));
  try {
    const file = join(directory, "graph.json");
    execFileSync("bunx", ["nx", "graph", `--file=${file}`], {
      cwd: ROOT,
      env: cleanEnvironment({ NX_DAEMON: "false", NX_ISOLATE_PLUGINS: "false" }),
      stdio: "pipe",
    });
    const { nodes } = JSON.parse(readFileSync(file, "utf8")).graph;
    return Object.fromEntries(Object.entries(nodes).map(([name, node]) => [name, node.data]));
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
}

/** @returns {Map<string, string>} */
function justRecipes() {
  const dumped = execFileSync("just", ["--dump", "--dump-format", "json"], {
    cwd: ROOT,
    encoding: "utf8",
    env: cleanEnvironment(),
  });
  // A line is its literal text and its interpolations; an interpolation is kept as `{{}}`.
  const text = (line) => line.map((part) => (typeof part === "string" ? part : "{{}}")).join("");
  return new Map(
    Object.entries(JSON.parse(dumped).recipes).map(([name, recipe]) => [
      name,
      recipe.body.map(text).join("\n"),
    ]),
  );
}

/**
 * This repository, as the findings read it.
 *
 * @param {{id: string, runner: string}[]} platforms
 * @returns {Tree}
 */
export function committedTree(platforms) {
  return {
    listed: parse(readFileSync(join(GITHUB, "budget-results.yaml"), "utf8")),
    budgets: budgetsFiles(),
    workflows: loadWorkflows(join(GITHUB, "workflows")),
    projects: nxProjects(),
    recipes: justRecipes(),
    platforms,
  };
}

/** The recipes a shell text calls by name. */
function called(text) {
  return [...String(text).matchAll(/\bjust ([a-z][a-z0-9-]*)/g)].map(([, name]) => name);
}

/** Every recipe that checks a budget: itself, through the graph or through another recipe. */
function measuring(recipes) {
  const direct = /onebudgetspec check|\bci_budgets\b|\bcrate_package_budget\b|:budgets\b/;
  // The gate's tiers name their targets last, and a dispatch runs any `test` cell.
  const indirect = /gate_tier run .*\bbudgets\b|repo_checks\.dispatching run/;
  const found = new Set(
    [...recipes].filter(([, body]) => direct.test(body) || indirect.test(body)).map(([n]) => n),
  );
  for (let before = -1; before !== found.size; ) {
    before = found.size;
    for (const [name, body] of recipes) {
      if (called(body).some((one) => found.has(one))) {
        found.add(name);
      }
    }
  }
  return found;
}

/** The bodies of the recipe a command runs and of every recipe that one calls, in turn. */
function reached(recipes, command) {
  const names = new Set(called(command));
  for (const name of names) {
    for (const one of called(recipes.get(name) ?? "")) {
      names.add(one);
    }
  }
  return [...names].map((name) => recipes.get(name) ?? "").join("\n");
}

/** Whether a name matches an artifact pattern, whose one wildcard here is `*`. */
function matches(pattern, name) {
  const [head, ...rest] = String(pattern).split("*");
  return rest.length === 0 ? head === name : rest.join("*") === "" && name.startsWith(head);
}

/** The one value a flag is given in a command line. */
function flag(command, name) {
  return new RegExp(`${name}[ =](\\S+)`).exec(command)?.[1];
}

/** The steps of a job uploading a budget report, each with where it stands. */
function uploadsOf(job) {
  return (job.steps ?? [])
    .map((step, at) => ({ step, at }))
    .filter(
      ({ step }) =>
        /^actions\/upload-artifact@/.test(step.uses ?? "") &&
        String(step.with?.name).includes(SAVED),
    );
}

/** The contexts a step's own expressions are read under, on one event. */
function contexts(event, cell) {
  return {
    github: { event_name: event },
    inputs: null,
    needs: {},
    vars: {},
    steps: {},
    matrix: cell ?? {},
  };
}

/** Whether a step runs both when every step before it passed and when one failed. */
function runsWhatever(step, event, where) {
  return ["success", "failure"].every((result) =>
    condition(step.if, contexts(event, null), [result], where),
  );
}

/** Every check the list holds, with the file its budgets are in. */
function checksOf(listed) {
  return Object.entries(listed).flatMap(([file, checks]) =>
    (Array.isArray(checks) ? checks : []).map((check) => ({ file, ...check })),
  );
}

/** The list against the budgets files: each budget once, each with one system or a reason. */
function listFindings({ listed, budgets, platforms }) {
  const found = [];
  for (const file of budgets.keys()) {
    if (!(file in listed)) {
      found.push(`${file} is a budgets file the list has no entry for`);
    }
  }
  for (const file of Object.keys(listed)) {
    if (!budgets.has(file)) {
      found.push(`the list has an entry for ${file}, which is no budgets file here`);
    }
  }
  const checks = checksOf(listed);
  for (const [file, ids] of budgets) {
    const named = checks.filter((check) => check.file === file).flatMap((check) => check.budgets);
    for (const id of ids) {
      const times = named.filter((one) => one === id).length;
      if (times !== 1) {
        found.push(`${file}: ${id} is in ${times} checks of the list, not one`);
      }
    }
    for (const id of named.filter((one) => !ids.includes(one))) {
      found.push(`${file}: the list names ${id}, which that file does not hold`);
    }
  }
  for (const { file, budgets: ids, not_measured: reason, ...rest } of checks) {
    const where = `${file}: ${ids}`;
    if (reason !== undefined) {
      if (typeof reason !== "string" || !reason.trim() || Object.keys(rest).length) {
        found.push(`${where} is not measured, which takes a reason and nothing beside it`);
      }
    } else if (!platforms.some(({ id }) => id === rest.system)) {
      found.push(`${where} names ${JSON.stringify(rest.system)} as its system, not one platform`);
    }
  }
  return found;
}

/** Each measured check against the command it names: that it runs, and saves its report. */
function savingFindings({ listed, projects, recipes }) {
  const found = [];
  const checks = checksOf(listed).filter((check) => check.not_measured === undefined);
  for (const { file, budgets: ids, command, target, report } of checks) {
    const where = `${file}: ${ids}`;
    let line = recipes.get(called(command)[0]) ?? "";
    if (target !== undefined) {
      const [project, name] = String(target).split(":");
      const resolved = projects[project]?.targets?.[name];
      line = [resolved?.options?.command, resolved?.options?.args].filter(Boolean).join(" ");
      if (flag(line, "onebudgetspec check") !== file) {
        found.push(`${where}: ${target} does not check that file: \`${line}\``);
      }
      const outputs = (resolved?.outputs ?? []).map((one) =>
        one
          .replaceAll("{workspaceRoot}/", "")
          .replaceAll("{projectRoot}", projects[project].root)
          .replaceAll("{projectName}", project),
      );
      if (resolved?.cache && !outputs.includes(report)) {
        found.push(`${where}: Nx caches ${target}, whose outputs do not name ${report}`);
      }
      // The gate's halves split the `budgets` targets by this tag; any other
      // target is named by the recipe that runs it.
      const half = projects[project]?.tags?.includes("platform:independent")
        ? "just ci-lint"
        : "just ci-test";
      if (name === "budgets" ? command !== half : !reached(recipes, command).includes(target)) {
        found.push(`${where}: ${command} does not run ${target}`);
      }
    }
    if (flag(line, "--save-results") !== report) {
      found.push(`${where}: its command does not save ${report}: \`${line}\``);
    }
  }
  for (const [project, { targets }] of Object.entries(projects)) {
    for (const [name, one] of Object.entries(targets)) {
      const target = `${project}:${name}`;
      if (
        /onebudgetspec check/.test(one.options?.command ?? "") &&
        !checks.some((check) => check.target === target)
      ) {
        found.push(`${target} checks budgets, and no check of the list names it`);
      }
    }
  }
  return found;
}

/** Every job of any workflow that checks a budget, against the upload it owes. */
function uploadFindings({ workflows, recipes }) {
  const found = [];
  const names = measuring(recipes);
  for (const [file, workflow] of workflows) {
    for (const [key, job] of Object.entries(workflow.jobs)) {
      const last = (job.steps ?? []).findLastIndex((step) =>
        called(step.run ?? "").some((name) => names.has(name)),
      );
      const uploads = uploadsOf(job);
      if (last < 0) {
        found.push(...uploads.map(() => `${file}:${key} uploads a report and checks no budget`));
        continue;
      }
      const upload = uploads.find(({ at }) => at > last);
      if (!upload || uploads.length !== 1 || upload.step.with.path !== REPORTS) {
        found.push(`${file}:${key} does not upload ${REPORTS} once, after its last budget check`);
      } else if (!runsWhatever(upload.step, "pull_request", `${file}:${key}`)) {
        found.push(`${file}:${key} skips its report upload after a failure`);
      }
      if (file !== "ci.yml" && !uploads.every(({ step }) => step.with.name.startsWith(OTHER))) {
        found.push(`${file}:${key} uploads under a name other than ${OTHER}*`);
      }
    }
  }
  return found;
}

/** The step of the `budgets` job that collects, and the pattern it reads. */
export function collector(workflows) {
  const steps = workflows.get("ci.yml").jobs.budgets?.steps ?? [];
  const step = steps.find((one) => one.uses === COLLECTOR);
  return { steps, step, pattern: step?.with?.["saved-results-artifacts"] ?? "" };
}

/** The one upload each measured budget's history is read from, against the ones it would be. */
function historyFindings({ listed, workflows, platforms }) {
  const found = [];
  const { pattern } = collector(workflows);
  const payload = pullRequestPayload("opened", "ordinary", "same-repository", {
    base: "a".repeat(40),
    head: "b".repeat(40),
  });
  const event = { name: "pull_request", action: "opened", payload };
  const instances = plan(workflows, "ci.yml", { event }).jobs.flatMap(({ job, runner, cell }) => {
    const declared = workflows.get("ci.yml").jobs[job];
    const system = platforms.find((platform) => platform.runner === runner[0])?.id;
    return uploadsOf(declared).map(({ step }) => ({
      job,
      system,
      name: String(template(step.with.name, contexts("pull_request", cell), `ci.yml:${job}`)),
      runs: (declared.steps ?? []).map((one) => String(one.run ?? "").trim()),
    }));
  });
  for (const { name, job, system } of instances) {
    if (!matches(pattern, name) && !name.startsWith(OTHER)) {
      found.push(`ci.yml:${job} on ${system} uploads ${name}, neither read nor ${OTHER}*`);
    }
  }
  for (const check of checksOf(listed).filter((one) => one.not_measured === undefined)) {
    const read = instances
      .filter(({ runs, name }) => runs.includes(check.command) && matches(pattern, name))
      .map(({ job, system, name }) => `${name} from ${job} on ${system}`);
    const wanted = `${check.upload} from ${check.job} on ${check.system}`;
    if (read.length !== 1 || read[0] !== wanted) {
      found.push(
        `${check.file}: ${check.budgets}: the history reads ${read.join(" and ") || "nothing"}, not ${wanted}`,
      );
    }
  }
  return found;
}

/**
 * The collecting steps: last in `budgets`, on either event, whatever ran before
 * them, unable to fail the job or outlast it, with the access they need and no more.
 *
 * @param {Map<string, Workflow>} workflows
 * @returns {string[]}
 */
export function collectingFindings(workflows) {
  const found = [];
  const job = workflows.get("ci.yml").jobs.budgets;
  const { steps, step } = collector(workflows);
  if (!step || steps.at(-1) !== step || uploadsOf(job).at(-1)?.at !== steps.length - 2) {
    return ["ci.yml:budgets does not end with its report upload and then the collecting step"];
  }
  for (const one of steps.slice(-2)) {
    for (const event of ["pull_request", "push"]) {
      if (!runsWhatever(one, event, "ci.yml:budgets")) {
        found.push(`ci.yml:budgets does not run ${one.uses} on a ${event} whatever came before`);
      }
    }
    if (one["continue-on-error"] !== true) {
      found.push(`ci.yml:budgets can fail on ${one.uses}`);
    }
    // A step over its own limit fails alone; one the job's limit stops fails the job.
    if (!(one["timeout-minutes"] <= 3)) {
      found.push(`ci.yml:budgets does not bound ${one.uses} to 3 minutes`);
    }
  }
  if (step.with["collect-only"] !== true) {
    found.push("ci.yml:budgets' collecting step would run the budgets itself");
  }
  const granted = { contents: "read", actions: "read", "pull-requests": "write" };
  if (!isObject(job.permissions) || !sameEntries(job.permissions, granted)) {
    found.push(`ci.yml:budgets is granted ${JSON.stringify(job.permissions)}`);
  }
  return found;
}

function sameEntries(one, other) {
  const sorted = (value) => JSON.stringify(Object.entries(value).sort());
  return sorted(one) === sorted(other);
}

/**
 * Every way the list and this repository disagree.
 *
 * @param {Tree} tree
 * @returns {string[]}
 */
export function resultFindings(tree) {
  return [
    ...listFindings(tree),
    ...savingFindings(tree),
    ...uploadFindings(tree),
    ...historyFindings(tree),
    ...collectingFindings(tree.workflows),
  ];
}
