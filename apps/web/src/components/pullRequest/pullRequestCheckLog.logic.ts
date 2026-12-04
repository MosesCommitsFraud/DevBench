import type { PullRequestCheck } from "@devbench/contracts";

const ANSI_ESCAPE = /\u001b\[[0-9;?]*[A-Za-z]/g;
const ACTIONS_TIMESTAMP = /^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?Z ?/;
const STEP_START = /^##\[group\]/;
const ERROR_COMMAND = /^##\[error\]/;
const EXIT_CODE = /^##\[error\]Process completed with exit code \d+\.?$/;
const FAILURE =
  /##\[error\]|\b(?:errors?|failed|failures?|failing|panic(?:ked)?|exception|traceback|assertion(?:error)?|fatal)\b|\bFAIL\b|^\s*(?:✗|✕|×)/i;
const NOT_A_FAILURE =
  /\b(?:0|no|zero) (?:errors?|failed|failures?)\b|\berrors?: 0\b|\bfailed: 0\b/i;

/** A check log as people read it: no colour codes, no per-line timestamps, no trailing blank. */
export function checkLogLines(log: string): ReadonlyArray<string> {
  const lines = log
    .replace(/\r\n?/g, "\n")
    .split("\n")
    .map((line) => line.replace(ANSI_ESCAPE, "").replace(ACTIONS_TIMESTAMP, ""));
  while (lines.length > 0 && lines.at(-1)?.trim() === "") lines.pop();
  return lines;
}

export function isCheckLogFailureLine(line: string): boolean {
  return FAILURE.test(line) && !NOT_A_FAILURE.test(line);
}

/** Half-open, 0-based. */
export interface CheckLogRange {
  readonly start: number;
  readonly end: number;
}

/**
 * The failing step of a GitHub Actions log: from the group that opened it to the error that closed
 * it. Other hosts write no such markers, so their whole log is the step.
 */
function failingStep(lines: ReadonlyArray<string>): CheckLogRange {
  let end = -1;
  for (let index = lines.length - 1; index >= 0; index -= 1) {
    if (ERROR_COMMAND.test(lines[index] ?? "")) {
      end = index;
      break;
    }
  }
  if (end === -1) return { start: 0, end: lines.length };
  let start = 0;
  for (let index = end; index >= 0; index -= 1) {
    if (STEP_START.test(lines[index] ?? "")) {
      start = index;
      break;
    }
  }
  return { start, end: end + 1 };
}

/**
 * The lines to show first: the failing step when it is short, otherwise the lines around each
 * failure in it, earliest first, within `maxLines`. A step that names no failure shows its end.
 */
export function checkLogExcerptRanges(
  lines: ReadonlyArray<string>,
  { maxLines = 60, context = 3 }: { readonly maxLines?: number; readonly context?: number } = {},
): ReadonlyArray<CheckLogRange> {
  if (lines.length === 0) return [];
  const step = failingStep(lines);
  if (step.end - step.start <= maxLines) return [step];
  const failures: Array<number> = [];
  for (let index = step.start; index < step.end; index += 1) {
    const line = lines[index] ?? "";
    if (isCheckLogFailureLine(line) && !EXIT_CODE.test(line)) failures.push(index);
  }
  if (failures.length === 0) return [{ start: step.end - maxLines, end: step.end }];
  const ranges: Array<{ start: number; end: number }> = [];
  let budget = maxLines;
  for (const index of failures) {
    const start = Math.max(step.start, index - context);
    const end = Math.min(step.end, index + context + 1);
    const last = ranges.at(-1);
    if (last !== undefined && start <= last.end) {
      const grown = Math.min(end, last.end + budget);
      budget -= grown - last.end;
      last.end = grown;
    } else {
      const taken = Math.min(end - start, budget);
      if (taken <= 0) break;
      ranges.push({ start, end: start + taken });
      budget -= taken;
    }
    if (budget <= 0) break;
  }
  return ranges;
}

/** The name of the GitHub Actions step that failed, as its group header writes it. */
export function checkLogFailingStep(lines: ReadonlyArray<string>): string | null {
  const step = failingStep(lines);
  const header = lines[step.start] ?? "";
  if (!STEP_START.test(header)) return null;
  return header.replace(STEP_START, "").trim() || null;
}

export interface CheckLogLocation {
  readonly path: string;
  readonly line: number | null;
}

// `path:line[:col]` and `path(line,col)`; a path may start at the root or a drive letter.
const LOCATION =
  /(?:^|[\s'"`(<[=])((?:[A-Za-z]:[\\/]|\/)?(?:[\w.@+-]+[\\/])*[\w@+-][\w.@+-]*\.[A-Za-z][\w]{0,9})(?::(\d+)(?::\d+)?|\((\d+)(?:,\d+)?\))/g;
// Where hosted runners check a repository out: `<root>/<repo>/<repo>/`.
const RUNNER_CHECKOUT =
  /^(?:\/home\/runner\/work|\/Users\/runner\/work|\/__w|[A-Za-z]:\/a)\/[^/]+\/[^/]+\//;
const NOT_SOURCE = /^(?:com|org|net|io|dev|app|local)$/i;

function repositoryPath(raw: string): string | null {
  const path = raw.replaceAll("\\", "/").replace(RUNNER_CHECKOUT, "").replace(/^\.\//, "");
  if (path.startsWith("/") || /^[A-Za-z]:\//.test(path)) return null;
  if (path.split("/").some((part) => part === ".." || part === "node_modules")) return null;
  if (NOT_SOURCE.test(path.slice(path.lastIndexOf(".") + 1))) return null;
  return path;
}

/**
 * The repository files and lines the failing lines of an excerpt point at, in order, without
 * repeats. Paths outside the checkout and dependencies are left out.
 */
export function checkLogLocations(
  lines: ReadonlyArray<string>,
  ranges: ReadonlyArray<CheckLogRange>,
  limit = 20,
): ReadonlyArray<CheckLogLocation> {
  const found = new Map<string, CheckLogLocation>();
  for (const range of ranges) {
    for (let index = range.start; index < range.end; index += 1) {
      const line = lines[index] ?? "";
      if (!isCheckLogFailureLine(line)) continue;
      for (const match of line.matchAll(LOCATION)) {
        const path = repositoryPath(match[1] ?? "");
        if (path === null) continue;
        const number = Number(match[2] ?? match[3]);
        const location = { path, line: Number.isSafeInteger(number) && number > 0 ? number : null };
        const key = `${location.path}:${location.line ?? ""}`;
        if (!found.has(key)) found.set(key, location);
        if (found.size >= limit) return [...found.values()];
      }
    }
  }
  return [...found.values()];
}

/** The excerpt as plain text, with the gaps between its ranges marked, for an agent's prompt. */
export function checkLogExcerptText(
  lines: ReadonlyArray<string>,
  ranges: ReadonlyArray<CheckLogRange>,
): string {
  const parts: Array<string> = [];
  let previousEnd = 0;
  for (const range of ranges) {
    if (range.start > previousEnd) parts.push("…");
    parts.push(...lines.slice(range.start, range.end));
    previousEnd = range.end;
  }
  if (previousEnd < lines.length) parts.push("…");
  return parts.join("\n");
}

/** Checks that need attention first, then running ones, then the settled. */
export function orderPullRequestChecks<T extends { readonly status: PullRequestCheck["status"] }>(
  checks: ReadonlyArray<T>,
): ReadonlyArray<T> {
  const rank = (check: T) =>
    check.status === "failure" || check.status === "cancelled"
      ? 0
      : check.status === "action-required"
        ? 1
        : check.status === "pending"
          ? 2
          : 3;
  return checks.toSorted((a, b) => rank(a) - rank(b));
}

/** The check a reader asked for, or else the first failing one; none when nothing failed. */
export function selectPullRequestCheck<
  T extends { readonly name: string; readonly status: PullRequestCheck["status"] },
>(ordered: ReadonlyArray<T>, requested: string | null): T | null {
  return (
    (requested === null ? undefined : ordered.find((check) => check.name === requested)) ??
    ordered.find((check) => check.status === "failure" || check.status === "cancelled") ??
    null
  );
}

/** Whether the host may hold a log for the check yet. */
export function pullRequestCheckHasLog(
  check: Pick<PullRequestCheck, "status" | "url" | "placeholder">,
): boolean {
  return (
    check.url !== null &&
    check.placeholder !== true &&
    (check.status === "failure" ||
      check.status === "cancelled" ||
      check.status === "success" ||
      check.status === "neutral")
  );
}

/** The host's page that lists a change request's checks; also a link the panel opens on its Checks tab. */
export function pullRequestChecksUrl(url: string): string {
  try {
    const parsed = new URL(url);
    parsed.hash = "";
    parsed.search = "";
    const path = parsed.pathname.replace(/\/+$/u, "");
    // GitLab lists a merge request's pipelines where other hosts list checks.
    const tab = /\/-\/merge_requests\/\d+$/u.test(path) ? "pipelines" : "checks";
    parsed.pathname = `${path}/${tab}`;
    return parsed.toString();
  } catch {
    return url;
  }
}
