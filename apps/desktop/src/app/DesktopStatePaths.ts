import * as Option from "effect/Option";

export type JoinPath = (first: string, ...segments: string[]) => string;

function normalizeConfiguredBaseDir(devbenchHome: Option.Option<string>): Option.Option<string> {
  if (Option.isNone(devbenchHome)) {
    return Option.none();
  }
  const trimmed = devbenchHome.value.trim();
  return trimmed.length > 0 ? Option.some(trimmed) : Option.none();
}

export function resolveDesktopBaseDir(input: {
  readonly homeDirectory: string;
  readonly joinPath: JoinPath;
  readonly devbenchHome: Option.Option<string>;
}): string {
  return Option.getOrElse(normalizeConfiguredBaseDir(input.devbenchHome), () =>
    input.joinPath(input.homeDirectory, ".devbench"),
  );
}

export function resolveDesktopStateDir(input: {
  readonly baseDir: string;
  readonly isDevelopment: boolean;
  readonly joinPath: JoinPath;
  readonly devbenchHome: Option.Option<string>;
}): string {
  const useDevSubdir =
    input.isDevelopment && Option.isNone(normalizeConfiguredBaseDir(input.devbenchHome));
  return input.joinPath(input.baseDir, useDevSubdir ? "dev" : "userdata");
}
