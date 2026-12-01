import * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Option from "effect/Option";
import * as Random from "effect/Random";

import * as DesktopEnvironment from "./DesktopEnvironment.ts";
import { makeComponentLogger } from "./DesktopObservability.ts";

const { logInfo, logWarning } = makeComponentLogger("desktop-cli-shim");

export const MARKER = "Written by DevBench: runs the desktop app's bundled devbench CLI.";

const shellWord = (value: string) => `'${value.replaceAll("'", `'"'"'`)}'`;
/** cmd.exe expands `%` even inside quotes; Windows paths cannot contain `"`. */
const cmdText = (value: string) => value.replaceAll("%", "%%");
const cmdWord = (value: string) => `"${cmdText(value)}"`;

const MOVED = "DevBench has moved or been removed. Open the app once to update this command.";

/** Embed this install's home and executable path so `sudo`, which clears the environment, uses the same install. */
export const renderCliShim = (input: {
  /** The CLI as a single executable, as the desktop app ships it beside its server. */
  readonly executable: string;
  readonly shimPath: string;
  readonly devbenchHome: string;
  readonly platform: NodeJS.Platform;
}) => {
  const { executable } = input;
  if (input.platform === "win32") {
    const utf8 = [executable, input.shimPath, input.devbenchHome].some((value) =>
      [...value].some((character) => character.codePointAt(0)! > 0x7f),
    );
    const restore = utf8 ? ["chcp %devbench_codepage% >nul"] : [];
    return [
      "@echo off",
      `rem ${MARKER}`,
      // Delayed expansion would rewrite `!name!` in paths and arguments.
      "setlocal EnableExtensions DisableDelayedExpansion",
      // Ctrl-C skips codepage restoration, so switch to UTF-8 only for non-ASCII install paths.
      ...(utf8
        ? [
            `for /f "tokens=2 delims=:." %%c in ('chcp') do set "devbench_codepage=%%c"`,
            "chcp 65001 >nul",
          ]
        : []),
      `set "DEVBENCH_CLI_PATH=${cmdText(input.shimPath)}"`,
      `if not defined DEVBENCH_HOME set "DEVBENCH_HOME=${cmdText(input.devbenchHome)}"`,
      // A goto, not a parenthesized block: "Program Files (x86)" would close the block early.
      `if exist ${cmdWord(executable)} goto run`,
      ...restore,
      `echo ${MOVED} 1>&2`,
      "exit /b 127",
      ":run",
      `${cmdWord(executable)} %*`,
      'set "devbench_exit=%ERRORLEVEL%"',
      ...restore,
      "exit /b %devbench_exit%",
      "",
    ].join("\r\n");
  }
  return [
    "#!/bin/sh",
    `# ${MARKER}`,
    `export DEVBENCH_CLI_PATH=${shellWord(input.shimPath)}`,
    `home=${shellWord(input.devbenchHome)}`,
    'export DEVBENCH_HOME="${DEVBENCH_HOME:-$home}"',
    `app=${shellWord(executable)}`,
    'if [ ! -x "$app" ]; then',
    `  echo "${MOVED}" >&2`,
    "  exit 127",
    "fi",
    'exec "$app" "$@"',
    "",
  ].join("\n");
};

export const launcherPath = (environment: DesktopEnvironment.DesktopEnvironment["Service"]) =>
  environment.path.join(
    environment.baseDir,
    "bin",
    environment.platform === "win32" ? "devbench.cmd" : "devbench",
  );

export const install = Effect.gen(function* () {
  const environment = yield* DesktopEnvironment.DesktopEnvironment;
  if (!environment.isPackaged) return Option.none<string>();
  const fs = yield* FileSystem.FileSystem;
  const path = environment.path;
  const shimPath = launcherPath(environment);
  // The packaged desktop app runs the CLI as a single executable; it is the CLI itself.
  const content = renderCliShim({
    executable: process.execPath,
    shimPath,
    devbenchHome: environment.baseDir,
    platform: environment.platform,
  });

  return yield* Effect.gen(function* () {
    const existing = yield* fs.readFileString(shimPath).pipe(Effect.option);
    if (Option.isSome(existing) && !existing.value.includes(MARKER)) {
      yield* logWarning("leaving a devbench launcher the app did not write", { shimPath });
      return Option.none<string>();
    }
    if (Option.getOrUndefined(existing) !== content) {
      yield* fs.makeDirectory(path.dirname(shimPath), { recursive: true });
      // Unique per call: backend startup and the first-launch command install can race here.
      const staging = `${shimPath}.${process.pid}.${yield* Random.nextIntBetween(0, 0xffffff)}.tmp`;
      yield* fs.writeFileString(staging, content, { mode: 0o755 });
      yield* fs.rename(staging, shimPath);
      yield* logInfo("installed devbench launcher", { shimPath });
    }
    return Option.some(shimPath);
  }).pipe(
    Effect.catchCause((cause) =>
      logWarning("could not install devbench launcher", {
        shimPath,
        cause: Cause.pretty(cause),
      }).pipe(Effect.as(Option.none<string>())),
    ),
    Effect.withSpan("desktop.cliShim.install"),
  );
});
