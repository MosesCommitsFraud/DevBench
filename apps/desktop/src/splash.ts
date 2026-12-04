/**
 * The window's page until the app's loads: startup progress and the recovery screens. The shell
 * renders states with `window.__devbenchSplash.render`; buttons are links to an origin the shell
 * intercepts, so the page needs no IPC grant.
 */
import { msg } from "gt-i18n";

import { m, setLanguage } from "./i18n/messages.ts";

/** Matches `RECOVERY_ACTION_ORIGIN` in `src-tauri/src/startup.rs`. */
const ACTION_ORIGIN = "https://startup-recovery.invalid";

interface HomeOwner {
  readonly pid: number;
  readonly port: number;
  readonly serviceManaged: boolean;
  readonly serverVersion?: string | null;
}

type Offer =
  | { readonly tag: "Checking" }
  | { readonly tag: "Update"; readonly version: string }
  | { readonly tag: "Downloading"; readonly version: string; readonly percent: number | null }
  | { readonly tag: "Reinstall"; readonly version: string }
  | { readonly tag: "Releases" }
  | { readonly tag: "ManagedPolicy" };

type SplashState =
  | { readonly kind: "starting"; readonly wsl: boolean }
  | {
      readonly kind: "failed";
      readonly reason: string;
      readonly output: string;
      readonly offer: Offer;
      readonly appVersion: string;
      readonly logDir: string;
    }
  | { readonly kind: "homeOwned"; readonly owner: HomeOwner | null; readonly canStop: boolean }
  | { readonly kind: "wslFailed"; readonly reason: string; readonly fatal: boolean };

interface SplashMessage {
  readonly language: string;
  readonly systemLocales: readonly string[];
  readonly state: SplashState;
}

interface SplashWindow {
  __devbenchSplash?: { render: (message: SplashMessage) => void };
}

function element<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  options: { className?: string; text?: string } = {},
  ...children: Node[]
): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (options.className !== undefined) node.className = options.className;
  if (options.text !== undefined) node.textContent = options.text;
  node.append(...children);
  return node;
}

function actionLink(action: string, label: string, primary = false): HTMLAnchorElement {
  const link = element("a", { className: primary ? "button primary" : "button", text: label });
  link.href = `${ACTION_ORIGIN}/${action}`;
  return link;
}

/** The page has no clipboard permission of its own; a selection copied by a click works. */
function copyButton(text: string): HTMLAnchorElement {
  const link = element("a", { className: "button", text: m(msg("Copy details")) });
  link.href = "#";
  link.addEventListener("click", (event) => {
    event.preventDefault();
    const area = element("textarea");
    area.value = text;
    document.body.append(area);
    area.select();
    document.execCommand("copy");
    area.remove();
  });
  return link;
}

function describeOffer(offer: Offer): { text: string; action: HTMLAnchorElement | null } {
  switch (offer.tag) {
    case "Checking":
      return { text: m(msg("Checking for a newer version…")), action: null };
    case "Update":
      return {
        text: m(msg("Version {version} is available. It can contain a fix."), {
          version: offer.version,
        }),
        action: actionLink(
          "update",
          m(msg("Update to {version}"), { version: offer.version }),
          true,
        ),
      };
    case "Downloading":
      return {
        text:
          offer.percent === null
            ? m(msg("Downloading {version}. DevBench restarts when the download is done."), {
                version: offer.version,
              })
            : m(
                msg(
                  "Downloading {version} ({percent}%). DevBench restarts when the download is done.",
                ),
                { version: offer.version, percent: String(Math.floor(offer.percent / 10) * 10) },
              ),
        action: null,
      };
    case "Reinstall":
      return {
        text: m(
          msg(
            "Version {version} started correctly on this computer. Download it and install it to go back.",
          ),
          { version: offer.version },
        ),
        action: actionLink(
          "reinstall",
          m(msg("Download {version}"), { version: offer.version }),
          true,
        ),
      };
    case "Releases":
      return {
        text: m(msg("Get a different version from the releases page.")),
        action: actionLink("releases", m(msg("Open releases")), true),
      };
    case "ManagedPolicy":
      return {
        text: m(
          msg(
            "Your organization's managed policy stopped DevBench from starting. Send the details below to your IT administrator.",
          ),
        ),
        action: null,
      };
  }
}

/** The text for a DevBench home another server owns. */
function homeOwnedMessage(owner: HomeOwner | null): string {
  if (owner === null) {
    return m(
      msg(
        "Another DevBench server, such as the background service, is using this data directory, or an older background service is set up for it. Stop that server or try `devbench update`. If the older launcher cannot update, run `devbench service uninstall` and optionally reinstall with `devbench service install` from a current CLI. Use `npx devbench@latest` if `devbench` is missing or outdated, and pass `--base-dir` with the service's DevBench home to each command. Then reopen DevBench. You can also set a separate DEVBENCH_HOME and pair with the running server.",
      ),
    );
  }
  const variables = {
    pid: String(owner.pid),
    port: String(owner.port),
    version: owner.serverVersion ?? "",
  };
  if (owner.serviceManaged) {
    return owner.serverVersion
      ? m(
          msg(
            "The DevBench background service is using this DevBench home (PID {pid}, port {port}, version {version}). Stop it with `devbench service uninstall`, passing `--base-dir` with this DevBench home, and reopen DevBench. You can also set a separate DEVBENCH_HOME and pair with the running server.",
          ),
          variables,
        )
      : m(
          msg(
            "The DevBench background service is using this DevBench home (PID {pid}, port {port}). Stop it with `devbench service uninstall`, passing `--base-dir` with this DevBench home, and reopen DevBench. You can also set a separate DEVBENCH_HOME and pair with the running server.",
          ),
          variables,
        );
  }
  return owner.serverVersion
    ? m(
        msg(
          "Another DevBench server (for example `devbench serve`, or one started over SSH) is using this DevBench home (PID {pid}, port {port}, version {version}). If a DevBench app on another machine started it over SSH, that app restarts it: remove or disconnect that SSH environment there, or quit that app. Then stop the server, and reopen DevBench. You can also set a separate DEVBENCH_HOME and pair with the running server.",
        ),
        variables,
      )
    : m(
        msg(
          "Another DevBench server (for example `devbench serve`, or one started over SSH) is using this DevBench home (PID {pid}, port {port}). If a DevBench app on another machine started it over SSH, that app restarts it: remove or disconnect that SSH environment there, or quit that app. Then stop the server, and reopen DevBench. You can also set a separate DEVBENCH_HOME and pair with the running server.",
        ),
        variables,
      );
}

const quitLabel = () => m(msg("Quit", { $context: "button, quits the app" }));

function renderState(state: SplashState): HTMLElement {
  switch (state.kind) {
    case "starting": {
      const logo = element("img", { className: "logo" });
      logo.alt = "DevBench";
      logo.src = logoSource;
      // A WSL start can take a while, so it says what it waits for.
      const label = state.wsl
        ? [element("div", { className: "label", text: m(msg("Starting DevBench in WSL…")) })]
        : [];
      const card = element("div", { className: "card" }, logo, ...label);
      return element("main", { className: "starting" }, card);
    }
    case "failed": {
      const offer = describeOffer(state.offer);
      const output = state.output.trim();
      const details = `DevBench ${state.appVersion} could not start.\n${state.reason}\n\n${output}`;
      return element(
        "main",
        { className: "recovery" },
        element("h1", { text: m(msg("DevBench could not start")) }),
        element("p", { text: state.reason }),
        element("p", { text: offer.text }),
        element(
          "div",
          { className: "actions" },
          ...(offer.action === null ? [] : [offer.action]),
          actionLink("retry", m(msg("Try again")), offer.action === null),
          actionLink("logs", m(msg("Open logs folder"))),
          copyButton(details),
          actionLink("quit", quitLabel()),
        ),
        element("pre", {
          text: output.length > 0 ? output : m(msg("The server wrote no output.")),
        }),
        element("p", {
          className: "muted",
          text: m(
            msg("Version {version}. DevBench tries again in the background. Logs: {logDir}"),
            {
              version: state.appVersion,
              logDir: state.logDir,
            },
          ),
        }),
      );
    }
    // A WSL-only primary that cannot start.
    case "wslFailed":
      return element(
        "main",
        { className: "recovery" },
        element("h1", {
          text: state.fatal
            ? m(msg("WSL backend couldn't start"))
            : m(msg("WSL backend is still unavailable")),
        }),
        element("p", { text: state.reason }),
        element("p", {
          text: state.fatal
            ? m(
                msg(
                  "Falling back to the Windows backend so DevBench can open. Re-enable the WSL backend from Settings > Sharing & access once the WSL distro is fixed.",
                ),
              )
            : m(
                msg(
                  "DevBench will use the Windows backend for this launch and retry WSL the next time the app starts.",
                ),
              ),
        }),
        element(
          "div",
          { className: "actions" },
          actionLink("windows", m(msg("Continue")), true),
          actionLink("logs", m(msg("Open logs folder"))),
          actionLink("quit", quitLabel()),
        ),
      );
    case "homeOwned":
      return element(
        "main",
        { className: "recovery" },
        element("h1", { text: m(msg("This DevBench home is unavailable")) }),
        element("p", { text: homeOwnedMessage(state.owner) }),
        element(
          "p",
          { className: "muted" },
          document.createTextNode(
            m(
              msg(
                "Without the local environment, DevBench opens without its own server, and you can pair with the running one from Settings.",
              ),
            ),
          ),
        ),
        element(
          "div",
          { className: "actions" },
          actionLink("retry", m(msg("Try again")), true),
          ...(state.canStop ? [actionLink("stop-owner", m(msg("Stop that server")))] : []),
          actionLink("without-local", m(msg("Open without the local environment"))),
          actionLink("quit", quitLabel()),
        ),
      );
  }
}

/** The page carries the logo inline; kept here because the first render replaces it. */
let logoSource = "";

function render(message: SplashMessage): void {
  setLanguage(message.language, message.systemLocales);
  const show = () => {
    logoSource ||= document.querySelector<HTMLImageElement>("#logo")?.src ?? "";
    document.title =
      message.state.kind === "starting" ? "DevBench" : m(msg("DevBench could not start"));
    document.body.replaceChildren(renderState(message.state));
  };
  if (document.body === null) {
    document.addEventListener("DOMContentLoaded", show, { once: true });
  } else {
    show();
  }
}

(window as SplashWindow).__devbenchSplash = { render };
