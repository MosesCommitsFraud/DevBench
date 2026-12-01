/**
 * Helpers for staging a production `node_modules` with pnpm outside the workspace, as the CLI
 * archive does for the runtime's external packages.
 */

type StagePlatform = "mac" | "linux" | "win";
type StageArch = "arm64" | "x64";

export const STAGE_INSTALL_ARGS = ["install", "--prod"] as const;

/** fff loads its native binary from a platform package pnpm would otherwise skip. */
export function resolveFffNativeDependencies(
  platform: StagePlatform,
  arch: StageArch,
  version: string,
): Record<string, string> {
  if (platform === "mac") return { [`@ff-labs/fff-bin-darwin-${arch}`]: version };
  if (platform === "win") return { [`@ff-labs/fff-bin-win32-${arch}`]: version };
  return Object.fromEntries(
    ["gnu", "musl"].map((libc) => [`@ff-labs/fff-bin-linux-${arch}-${libc}`, version]),
  );
}

export function createStageWorkspaceConfig(input: {
  readonly platform: StagePlatform;
  readonly arch: StageArch;
  readonly allowBuilds?: Record<string, boolean>;
  readonly patchedDependencies?: Record<string, string>;
  readonly overrides?: Record<string, string>;
}) {
  const { platform, arch, allowBuilds, patchedDependencies, overrides } = input;
  const os = platform === "mac" ? "darwin" : platform === "win" ? "win32" : "linux";
  return {
    // Linux runtimes need glibc native optional dependencies; tell pnpm explicitly.
    supportedArchitectures:
      platform === "linux" ? { os: [os], cpu: [arch], libc: ["glibc"] } : { os: [os], cpu: [arch] },
    // pnpm reads build approvals only from pnpm-workspace.yaml; omission fails staged lifecycle installs.
    ...(allowBuilds && Object.keys(allowBuilds).length > 0 ? { allowBuilds } : {}),
    ...(patchedDependencies && Object.keys(patchedDependencies).length > 0
      ? { patchedDependencies }
      : {}),
    ...(overrides && Object.keys(overrides).length > 0 ? { overrides } : {}),
  };
}

/** The workspace's patches that apply to the staged dependencies. */
export function createStagePatchedDependencies(
  patchedDependencies: Record<string, string>,
  dependencies: Record<string, unknown>,
): Record<string, string> {
  return Object.fromEntries(
    Object.entries(patchedDependencies).filter(([patchKey]) =>
      Object.hasOwn(dependencies, getPatchedDependencyPackageName(patchKey)),
    ),
  );
}

function getPatchedDependencyPackageName(patchKey: string): string {
  const versionSeparator = patchKey.lastIndexOf("@");
  return versionSeparator > 0 ? patchKey.slice(0, versionSeparator) : patchKey;
}
