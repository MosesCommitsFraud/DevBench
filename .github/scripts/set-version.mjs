// Setzt die Version in package.json, tauri.conf.json, Cargo.toml und Cargo.lock.
// Aufruf: npm run set-version 0.2.0   (oder: node .github/scripts/set-version.mjs 0.2.0)
import { readFileSync, writeFileSync } from "node:fs";
import { spawnSync } from "node:child_process";

const version = process.argv[2]?.replace(/^v/, "");
if (!version || !/^\d+\.\d+\.\d+(-[\w.]+)?$/.test(version)) {
  console.error(`Invalid version: ${process.argv[2] ?? "(leer)"} – erwartet z. B. 0.2.0`);
  process.exit(1);
}

/** Ersetzt nur den Wert von "version", damit die übrige Formatierung bleibt. */
function setJsonVersion(path) {
  const text = readFileSync(path, "utf8");
  const pattern = /("version"\s*:\s*")[^"]+(")/;
  if (!pattern.test(text)) {
    console.error(`Kein "version" in ${path}`);
    process.exit(1);
  }
  writeFileSync(path, text.replace(pattern, `$1${version}$2`));
}

setJsonVersion("package.json");
setJsonVersion("src-tauri/tauri.conf.json");

const cargo = readFileSync("src-tauri/Cargo.toml", "utf8");
// Nur die Version im [package]-Abschnitt, nicht die der Abhängigkeiten.
const pattern = /(\[package\][^[]*?\nversion\s*=\s*")[^"]+(")/;
if (!pattern.test(cargo)) {
  console.error("Version in src-tauri/Cargo.toml nicht gefunden");
  process.exit(1);
}
writeFileSync("src-tauri/Cargo.toml", cargo.replace(pattern, `$1${version}$2`));

// Cargo.lock nachziehen, sonst scheitert `cargo … --locked` in der CI.
const update = spawnSync("cargo", ["update", "--manifest-path", "src-tauri/Cargo.toml", "-p", "devbench", "--offline"], {
  stdio: "inherit",
  shell: process.platform === "win32",
});
if (update.status !== 0) {
  console.error("cargo update -p devbench ist fehlgeschlagen");
  process.exit(1);
}
console.log(`Version ${version} gesetzt`);
