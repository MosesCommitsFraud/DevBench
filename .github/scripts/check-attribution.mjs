// Fails when a commit of the pull request, its title or its text names an AI agent as an
// author: co-author trailers for agents, "Generated with …" lines, session trailers and
// links. Commits and pull requests name only the person who made them.
//
// In CI: BASE and HEAD (commit range), PR_TITLE and PR_BODY come from the workflow.
// By hand: node .github/scripts/check-attribution.mjs [<base>] [<head>]
//          (defaults: origin/master and HEAD; title and text are then not checked)
import { execFileSync } from "node:child_process";

const AGENTS = "claude|anthropic|copilot|openai|chatgpt|codex|cursor|gemini|aider|devin|windsurf|codeium|tabnine";

const RULES = [
  { name: "co-author trailer for an AI agent", re: new RegExp(`^\\s*co-authored-by:.*(${AGENTS})`, "im") },
  { name: '"Generated with/by" line', re: /generated (with|by)\b.*\b(claude|copilot|chatgpt|codex|cursor|gemini|aider|ai\b)/im },
  { name: "agent session trailer", re: /^\s*claude-session:/im },
  { name: "agent session link", re: /claude\.ai\/code\/session/i },
];

const base = process.env.BASE || process.argv[2] || "origin/master";
const head = process.env.HEAD || process.argv[3] || "HEAD";

const SEP = "\u0000";
const log = execFileSync("git", ["log", "--format=%H%n%B%x00", `${base}..${head}`], { encoding: "utf8" });
const texts = log
  .split(SEP)
  .map((s) => s.trim())
  .filter(Boolean)
  .map((s) => {
    const [sha, ...rest] = s.split("\n");
    return { where: `commit ${sha.slice(0, 10)}`, text: rest.join("\n") };
  });
if (process.env.PR_TITLE) texts.push({ where: "pull request title", text: process.env.PR_TITLE });
if (process.env.PR_BODY) texts.push({ where: "pull request text", text: process.env.PR_BODY });

const problems = [];
for (const { where, text } of texts) {
  for (const rule of RULES) {
    const m = text.match(rule.re);
    if (m) problems.push(`${where}: ${rule.name}: "${m[0].trim()}"`);
  }
}

if (problems.length) {
  console.error("Only the person who made a change is its author. Remove these lines:\n");
  for (const p of problems) console.error(`  ${p}`);
  console.error("\nCommits: git commit --amend, or git rebase -i to edit older ones. The pull request text: edit it on GitHub.");
  process.exit(1);
}
console.log(`Checked ${texts.length} texts: no AI agent named as author.`);
