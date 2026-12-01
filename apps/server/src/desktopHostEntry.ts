import { runDesktopHostMain } from "@devbench/desktop-core/DesktopHostMain";

import packageJson from "../package.json" with { type: "json" };

/** The desktop app's helper; the WSL backend it runs needs the Node versions the server supports. */
export const runDesktopHost = () =>
  runDesktopHostMain({ nodeEngineRange: packageJson.engines.node });
