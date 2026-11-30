// The native app's release files (apps/desktop), next to the Tauri app's in the same release.
//
//   node app-release.mjs collect --dir target/release --platform windows-x86_64 \
//     --version 0.5.0 --tag v0.5.0 --repo owner/name --out upload
//       Picks the installer cargo-packager made and its signature, names them for the release
//       and writes this platform's entry for latest-app.json (<platform>.platform.json).
//
//   node app-release.mjs manifest --version 0.5.0 --notes notes.md --parts parts --out latest-app.json
//       Joins the platform entries into latest-app.json, the file the app's updater reads.
//
// The Tauri app keeps its own latest.json; the two never share a file.
import { copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const [command, ...rest] = process.argv.slice(2);
const args = {};
for (let i = 0; i < rest.length; i += 2) {
  if (!rest[i].startsWith("--") || rest[i + 1] === undefined) fail(`bad arguments near ${rest[i]}`);
  args[rest[i].slice(2)] = rest[i + 1];
}

function fail(message) {
  console.error(message);
  process.exit(1);
}

function need(...names) {
  for (const n of names) if (!args[n]) fail(`--${n} is missing`);
}

/** The newest file in `dir` (or one level below) whose name ends with `suffix`. */
function newest(dir, suffix) {
  const hits = [];
  for (const name of readdirSync(dir)) {
    const path = join(dir, name);
    if (name.endsWith(suffix)) hits.push(path);
    else if (statSync(path).isDirectory()) {
      for (const inner of readdirSync(path)) if (inner.endsWith(suffix)) hits.push(join(path, inner));
    }
  }
  if (hits.length === 0) fail(`nothing ends with ${suffix} in ${dir}`);
  return hits.sort((a, b) => statSync(b).mtimeMs - statSync(a).mtimeMs)[0];
}

if (command === "collect") {
  need("dir", "platform", "version", "tag", "repo", "out");
  mkdirSync(args.out, { recursive: true });
  const [system] = args.platform.split("-");
  const formats = {
    windows: { suffix: "-setup.exe", name: `DevBench-Preview_${args.version}_x64-setup.exe`, format: "nsis" },
    linux: { suffix: ".AppImage", name: `DevBench-Preview_${args.version}_amd64.AppImage`, format: "appimage" },
  };
  const kind = formats[system] ?? fail(`unknown platform ${args.platform}`);
  const source = newest(args.dir, kind.suffix);
  const signature = `${source}.sig`;
  if (!existsSync(signature)) fail(`no signature next to ${source}: is the signing key set?`);
  copyFileSync(source, join(args.out, kind.name));
  copyFileSync(signature, join(args.out, `${kind.name}.sig`));
  const entry = {
    [args.platform]: {
      url: `https://github.com/${args.repo}/releases/download/${args.tag}/${kind.name}`,
      signature: readFileSync(signature, "utf8").trim(),
      format: kind.format,
    },
  };
  writeFileSync(join(args.out, `${args.platform}.platform.json`), JSON.stringify(entry, null, 2));
  console.log(`${args.platform}: ${kind.name} (${kind.format})`);
} else if (command === "manifest") {
  need("version", "notes", "parts", "out");
  const platforms = {};
  for (const name of readdirSync(args.parts).sort()) {
    if (name.endsWith(".platform.json")) Object.assign(platforms, JSON.parse(readFileSync(join(args.parts, name), "utf8")));
  }
  if (Object.keys(platforms).length === 0) fail("no platform built, so there is nothing to update to");
  const manifest = {
    version: args.version,
    notes: readFileSync(args.notes, "utf8").trim(),
    pub_date: new Date().toISOString().replace(/\.\d{3}Z$/, "Z"),
    platforms,
  };
  writeFileSync(args.out, JSON.stringify(manifest, null, 2));
  console.log("platforms:", Object.keys(platforms).sort().join(", "));
} else {
  fail("usage: app-release.mjs collect|manifest --name value …");
}
