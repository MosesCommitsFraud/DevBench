// Fails when a tracked file contains a private IPv4 address, a MAC address or a path in a
// user's home folder. DevBench is meant for anyone: machines, networks and accounts belong
// in the user's own configuration, never in the repository.
//
// Documentation addresses (192.0.2.0/24, 198.51.100.0/24, 203.0.113.0/24) are not private
// and pass. Everything else that is fine on purpose (libvirt's default network, example
// MACs) is listed in .github/address-allowlist.txt, one value or /regex/ per line.
//
// Usage: node .github/scripts/check-addresses.mjs
import { execFileSync } from "node:child_process";
import { readFileSync, existsSync } from "node:fs";

const SKIP = [/(^|\/)package-lock\.json$/, /(^|\/)Cargo\.lock$/, /\.(png|jpe?g|gif|ico|icns|webp|woff2?|ttf|otf|pdf|zip|gz)$/i];

const octet = "(25[0-5]|2[0-4]\\d|1\\d\\d|[1-9]?\\d)";
const RULES = [
  {
    name: "private IPv4 address",
    re: new RegExp(
      `\\b(10\\.${octet}\\.${octet}\\.${octet}|172\\.(1[6-9]|2\\d|3[01])\\.${octet}\\.${octet}|192\\.168\\.${octet}\\.${octet}|100\\.(6[4-9]|[7-9]\\d|1[01]\\d|12[0-7])\\.${octet}\\.${octet})\\b`,
      "g",
    ),
  },
  { name: "MAC address", re: /\b([0-9a-f]{2}[:-]){5}[0-9a-f]{2}\b/gi },
  { name: "Windows user path", re: /\b[a-z]:[\\/]+users[\\/]+[a-z0-9._-]+/gi },
  { name: "Unix home path", re: /\/(home|Users)\/[a-z0-9._-]+/g },
];

const allow = existsSync(".github/address-allowlist.txt")
  ? readFileSync(".github/address-allowlist.txt", "utf8")
      .split(/\r?\n/)
      .map((l) => l.trim())
      .filter((l) => l && !l.startsWith("#"))
      .map((l) => (l.startsWith("/") && l.endsWith("/") && l.length > 2 ? new RegExp(`^${l.slice(1, -1)}$`, "i") : l.toLowerCase()))
  : [];
const allowed = (value) => allow.some((a) => (typeof a === "string" ? a === value.toLowerCase() : a.test(value)));

const files = execFileSync("git", ["ls-files", "-z"], { encoding: "utf8" }).split("\0").filter(Boolean);
const problems = [];
for (const file of files) {
  if (SKIP.some((re) => re.test(file)) || !existsSync(file)) continue;
  const buf = readFileSync(file);
  if (buf.includes(0)) continue; // binary
  const lines = buf.toString("utf8").split(/\r?\n/);
  lines.forEach((line, i) => {
    for (const rule of RULES) {
      for (const m of line.matchAll(rule.re)) {
        if (!allowed(m[0])) problems.push(`${file}:${i + 1}: ${rule.name}: ${m[0]}`);
      }
    }
  });
}

if (problems.length) {
  console.error("These look like a real machine, network or account. Put them in your own configuration, use a");
  console.error("documentation address (192.0.2.x, 198.51.100.x, example.com), or, if it is an example on purpose,");
  console.error("add it to .github/address-allowlist.txt:\n");
  for (const p of problems) console.error(`  ${p}`);
  process.exit(1);
}
console.log(`Checked ${files.length} files: no private addresses or user paths.`);
