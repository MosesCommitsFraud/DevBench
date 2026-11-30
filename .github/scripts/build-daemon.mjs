// Builds devbenchd and puts it where Tauri expects a sidecar: src-tauri/binaries/devbenchd-<target>.
// Tauri then ships it next to the app's own program (and copies it there in development).
//
// Called by beforeDevCommand (debug build) and beforeBuildCommand (release build). The target is
// TAURI_ENV_TARGET_TRIPLE when Tauri builds for another one (macOS Intel on Apple Silicon), else
// the host's.
//
// Usage: node .github/scripts/build-daemon.mjs [--release]
import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync } from "node:fs";
import { join } from "node:path";

const release = process.argv.includes("--release");
const host = execFileSync("rustc", ["-vV"], { encoding: "utf8" }).match(/^host: (.+)$/m)[1].trim();
const target = process.env.TAURI_ENV_TARGET_TRIPLE || host;
const args = ["build", "-p", "devbenchd", "--locked"];
if (release) args.push("--release");
if (target !== host) args.push("--target", target);

try {
  execFileSync("cargo", args, { stdio: "inherit" });
} catch {
  console.error(
    "\nBuilding devbenchd failed. If devbenchd is running from this build folder, stop it first " +
      "(Windows: the running program cannot be overwritten).",
  );
  process.exit(1);
}

const ext = target.includes("windows") ? ".exe" : "";
const built = join("target", ...(target !== host ? [target] : []), release ? "release" : "debug", `devbenchd${ext}`);
mkdirSync(join("src-tauri", "binaries"), { recursive: true });
const sidecar = join("src-tauri", "binaries", `devbenchd-${target}${ext}`);
copyFileSync(built, sidecar);
console.log(`devbenchd → ${sidecar}`);
