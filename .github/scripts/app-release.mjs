// The app's release files (apps/desktop, built with cargo-packager).
//
//   node app-release.mjs collect --dir target/release --platform windows-x86_64 \
//     --version 0.5.0 --tag v0.5.0 --repo owner/name --out upload
//       Picks the installer or update bundle cargo-packager made and its signature, names them
//       for the release and writes this platform's entry for the manifest
//       (<platform>.platform.json). On macOS the disk image is picked too, for first installs.
//
//   node app-release.mjs manifest --version 0.5.0 --notes notes.md --parts parts --out latest.json
//       Joins the platform entries into the manifest installed copies read. macOS entries are
//       written twice, as `macos-…` (this app's updater) and as `darwin-…` (the name the Tauri
//       app's updater looks for), so installed Tauri copies update to this app.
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

/** The newest file in `dir` (or up to two levels below) whose name ends with `suffix`. */
function newest(dir, suffix, depth = 2) {
  const hits = [];
  const walk = (d, left) => {
    for (const name of readdirSync(d)) {
      const path = join(d, name);
      if (name.endsWith(suffix)) hits.push(path);
      else if (left > 0 && statSync(path).isDirectory()) walk(path, left - 1);
    }
  };
  walk(dir, depth);
  if (hits.length === 0) fail(`nothing ends with ${suffix} in ${dir}`);
  return hits.sort((a, b) => statSync(b).mtimeMs - statSync(a).mtimeMs)[0];
}

/** The files of one platform: the update bundle (signed) and, on macOS, the disk image. */
function kinds(platform, version) {
  const [system, arch] = platform.split("-");
  switch (system) {
    case "windows":
      return { update: { suffix: "-setup.exe", name: `DevBench_${version}_x64-setup.exe`, format: "nsis" } };
    case "linux":
      return { update: { suffix: ".AppImage", name: `DevBench_${version}_amd64.AppImage`, format: "appimage" } };
    case "macos":
      return {
        update: { suffix: ".app.tar.gz", name: `DevBench_${version}_${arch}.app.tar.gz`, format: "app" },
        extra: { suffix: ".dmg", name: `DevBench_${version}_${arch}.dmg` },
      };
    default:
      return fail(`unknown platform ${platform}`);
  }
}

/** The manifest's platforms, with each macOS entry also under the Tauri app's name. */
function withTauriNames(platforms) {
  const out = { ...platforms };
  for (const [key, entry] of Object.entries(platforms)) {
    if (key.startsWith("macos-")) out[`darwin-${key.slice("macos-".length)}`] = entry;
  }
  return out;
}

if (command === "collect") {
  need("dir", "platform", "version", "tag", "repo", "out");
  mkdirSync(args.out, { recursive: true });
  const { update, extra } = kinds(args.platform, args.version);
  const source = newest(args.dir, update.suffix);
  const signature = `${source}.sig`;
  if (!existsSync(signature)) fail(`no signature next to ${source}: is the signing key set?`);
  copyFileSync(source, join(args.out, update.name));
  copyFileSync(signature, join(args.out, `${update.name}.sig`));
  if (extra) copyFileSync(newest(args.dir, extra.suffix), join(args.out, extra.name));
  const entry = {
    [args.platform]: {
      url: `https://github.com/${args.repo}/releases/download/${args.tag}/${update.name}`,
      signature: readFileSync(signature, "utf8").trim(),
      format: update.format,
    },
  };
  writeFileSync(join(args.out, `${args.platform}.platform.json`), JSON.stringify(entry, null, 2));
  console.log(`${args.platform}: ${update.name} (${update.format})${extra ? ` and ${extra.name}` : ""}`);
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
    platforms: withTauriNames(platforms),
  };
  writeFileSync(args.out, JSON.stringify(manifest, null, 2));
  console.log("platforms:", Object.keys(manifest.platforms).sort().join(", "));
} else {
  fail("usage: app-release.mjs collect|manifest --name value …");
}
