import {
  AuthProvidersManageScope,
  AuthSettingsWriteScope,
  isManagedSettingPath,
  mcpServerTransportSummary,
  suggestMcpServerName,
  type AgentMcpServer,
  type AgentMcpServerSource,
  type EnvironmentId,
  type McpServerConfig,
  type McpServerTransport,
} from "@devbench/contracts";
import { useAtomValue } from "@effect/atom-react";
import { T, useGT, useMessages } from "gt-react";
import { EllipsisIcon, PlusIcon } from "lucide-react";
import { type ReactNode, useState } from "react";

import { useManagedPolicy } from "../../state/managedPolicy";
import { formatEnvironmentQueryError, useEnvironmentQuery } from "../../state/query";
import { serverEnvironment } from "../../state/server";
import { useEnvironmentScope } from "../../state/session";
import { useAtomCommand } from "../../state/use-atom-command";
import { ProviderInstanceIcon } from "../chat/ProviderInstanceIcon";
import {
  AlertDialog,
  AlertDialogClose,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogPopup,
  AlertDialogTitle,
} from "../ui/alert-dialog";
import { Button } from "../ui/button";
import { Menu, MenuItem, MenuPopup, MenuTrigger } from "../ui/menu";
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from "../ui/select";
import { Spinner } from "../ui/spinner";
import { Switch } from "../ui/switch";
import { toastManager } from "../ui/toast";
import { ManagedControl, ManagedNotice } from "../ManagedPolicy";
import { McpServerIcon } from "../McpServerIcon";
import { useMcpServerDialog } from "./McpServerDialog";
import { SettingsPageContainer, SettingsRow, SettingsSection } from "./settingsLayout";
import { useSettingsScope } from "./SettingsScopeContext";

/**
 * Settings → Tools: the environment's own MCP servers, which every agent there gets, and the
 * servers agents load from their own configs, ready to add.
 */
export function ToolsSettingsPanel() {
  const gt = useGT();
  const { environment } = useSettingsScope();
  if (environment === null) {
    return (
      <SettingsPageContainer>
        <SettingsSection id="mcp-servers" title={gt("MCP servers")}>
          {null}
        </SettingsSection>
      </SettingsPageContainer>
    );
  }
  return (
    <ToolsSections key={environment.environmentId} environmentId={environment.environmentId} />
  );
}

function ToolsSections({ environmentId }: { readonly environmentId: EnvironmentId }) {
  const gt = useGT();
  const { scope } = useSettingsScope();
  const settings = useAtomValue(serverEnvironment.settingsValueAtom(environmentId));
  // Changing servers and reading other agents' configs both need the providers permission.
  const canManage = useEnvironmentScope(environmentId, AuthProvidersManageScope);
  const canWriteSettings = useEnvironmentScope(environmentId, AuthSettingsWriteScope);
  const configs = settings?.mcpServers ?? {};
  const names = new Set(Object.keys(configs));
  const servers = useMcpServerDialog({ environmentId, names });
  // Servers are environment-wide, like the other settings a project scope can't change.
  const canEdit =
    canManage &&
    canWriteSettings &&
    settings !== null &&
    scope.kind !== "project" &&
    scope.kind !== "checkout";
  const policy = useManagedPolicy(environmentId);
  const managed = policy && gt("Managed by {organization}.", { organization: policy.organization });
  const lockedReason = (name: string) =>
    isManagedSettingPath(policy, `mcpServers.${name}`) ? managed : undefined;
  const addLockedReason = policy?.lockedSettings.includes("mcpServers") ? managed : undefined;
  const icons = useEnvironmentQuery(
    serverEnvironment.mcpServerIcons({ environmentId, input: {} }),
    useMessages(),
  ).data?.icons;

  return (
    <SettingsPageContainer>
      <SettingsSection
        id="mcp-servers"
        title={gt("MCP servers")}
        description={
          <T>
            Every agent in this environment gets these servers, next to the ones it loads from its
            own config.
          </T>
        }
        headerAction={
          canManage ? (
            <ManagedControl reason={addLockedReason}>
              <Button size="sm" variant="outline" disabled={!canEdit} onClick={servers.add}>
                <PlusIcon aria-hidden />
                <T>Add server</T>
              </Button>
            </ManagedControl>
          ) : null
        }
      >
        {settings === null ? (
          <SettingsRow
            title={<T>Loading your MCP servers…</T>}
            role="status"
            aria-live="polite"
            aria-busy="true"
          />
        ) : names.size === 0 ? (
          <SettingsRow
            title={<T>No MCP servers</T>}
            description={<T>Add one here, or from the servers your agents use below.</T>}
          />
        ) : (
          Object.entries(configs)
            .toSorted(([left], [right]) => left.localeCompare(right))
            .map(([name, config]) => (
              <McpServerRow
                key={name}
                environmentId={environmentId}
                name={name}
                config={config}
                icon={icons?.[name]}
                canManage={canManage}
                canEdit={canEdit}
                lockedReason={lockedReason(name)}
                onEdit={servers.edit}
              />
            ))
        )}
      </SettingsSection>
      {canManage ? (
        <AgentMcpServerRows
          environmentId={environmentId}
          configs={configs}
          canAdd={canEdit}
          addLockedReason={addLockedReason}
          onImport={servers.importServer}
        />
      ) : null}
      {servers.dialog}
    </SettingsPageContainer>
  );
}

function McpServerRow({
  environmentId,
  name,
  config,
  icon,
  canManage,
  canEdit,
  lockedReason,
  onEdit,
}: {
  readonly environmentId: EnvironmentId;
  readonly name: string;
  readonly config: McpServerConfig;
  readonly icon: string | undefined;
  readonly canManage: boolean;
  /** Changing the server also needs settings:write, and the environment selected. */
  readonly canEdit: boolean;
  /** Why an administrator's policy keeps this server as it is, if it does. */
  readonly lockedReason: string | undefined;
  readonly onEdit: (name: string, config: McpServerConfig) => void;
}) {
  const gt = useGT();
  const m = useMessages();
  const save = useAtomCommand(serverEnvironment.updateSettings, { reportFailure: false });
  const [switching, setSwitching] = useState(false);
  const [removing, setRemoving] = useState<"confirm" | "busy" | null>(null);

  const switchOn = async (enabled: boolean) => {
    setSwitching(true);
    const result = await save({
      environmentId,
      input: { patch: { mcpServers: { [name]: { ...config, enabled } } } },
    });
    setSwitching(false);
    if (result._tag === "Failure") {
      toastManager.add({
        type: "error",
        title: enabled
          ? gt("Couldn't turn on {server}", { server: name })
          : gt("Couldn't turn off {server}", { server: name }),
        description: formatEnvironmentQueryError(result.cause, m),
      });
    }
  };
  const remove = async () => {
    setRemoving("busy");
    const result = await save({
      environmentId,
      input: { patch: { mcpServers: { [name]: null } } },
    });
    setRemoving(null);
    toastManager.add(
      result._tag === "Failure"
        ? {
            type: "error",
            title: gt("Couldn't remove {server}", { server: name }),
            description: formatEnvironmentQueryError(result.cause, m),
          }
        : { type: "success", title: gt("Removed {server}", { server: name }) },
    );
  };

  const control = !canManage ? null : (
    <ManagedControl reason={lockedReason}>
      <div className="flex items-center gap-1.5">
        <Switch
          checked={config.enabled}
          disabled={!canEdit || switching}
          aria-label={gt("Agents get {server}", { server: name })}
          onCheckedChange={(checked) => void switchOn(checked)}
        />
        <Menu>
          <MenuTrigger
            render={
              <Button
                size="icon-sm"
                variant="ghost"
                disabled={!canEdit}
                aria-label={gt("More for {server}", { server: name })}
              />
            }
          >
            <EllipsisIcon aria-hidden />
          </MenuTrigger>
          <MenuPopup align="end">
            <MenuItem onClick={() => onEdit(name, config)}>
              <T>Edit</T>
            </MenuItem>
            <MenuItem variant="destructive" onClick={() => setRemoving("confirm")}>
              <T>Remove</T>
            </MenuItem>
          </MenuPopup>
        </Menu>
      </div>
    </ManagedControl>
  );
  const status = config.enabled ? null : <T>Turned off. Agents don't get it.</T>;

  return (
    <>
      <SettingsRow
        title={
          <McpServerTitle name={name} icon={icon} command={config.transport.type === "stdio"} />
        }
        description={mcpServerTransportSummary(config.transport)}
        status={
          lockedReason === undefined ? (
            status
          ) : (
            <div className="grid gap-1">
              {status}
              <ManagedNotice>{lockedReason}</ManagedNotice>
            </div>
          )
        }
        control={control}
      />
      <AlertDialog
        open={removing !== null}
        onOpenChange={(open) => {
          if (!open && removing !== "busy") setRemoving(null);
        }}
      >
        <AlertDialogPopup>
          <AlertDialogHeader>
            <AlertDialogTitle>{gt("Remove {server}?", { server: name })}</AlertDialogTitle>
            <AlertDialogDescription>
              <T>Agents stop getting it from DevBench. Their own configs stay as they are.</T>
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogClose
              disabled={removing === "busy"}
              render={<Button variant="outline" disabled={removing === "busy"} />}
            >
              <T>Cancel</T>
            </AlertDialogClose>
            <Button
              variant="destructive"
              disabled={removing === "busy"}
              onClick={() => void remove()}
            >
              {removing === "busy" && <Spinner size="sm" />}
              <T>Remove</T>
            </Button>
          </AlertDialogFooter>
        </AlertDialogPopup>
      </AlertDialog>
    </>
  );
}

const variablesOf = (transport: McpServerTransport) =>
  transport.type === "stdio" ? transport.env : transport.headers;

// Variables or headers match by name, and `${NAME}` references by value too; a written value
// is re-entered on import, so it can't be compared.
function sameVariables(found: McpServerTransport, saved: McpServerTransport) {
  const ours = variablesOf(saved);
  const theirs = variablesOf(found);
  return (
    ours.length === theirs.length &&
    theirs.every((variable) =>
      ours.some(
        (own) => own.name === variable.name && (variable.sensitive || own.value === variable.value),
      ),
    )
  );
}

function AgentMcpServerRows({
  environmentId,
  configs,
  canAdd,
  addLockedReason,
  onImport,
}: {
  readonly environmentId: EnvironmentId;
  readonly configs: Readonly<Record<string, McpServerConfig>>;
  readonly canAdd: boolean;
  readonly addLockedReason: string | undefined;
  readonly onImport: (server: AgentMcpServer, name: string) => void;
}) {
  const gt = useGT();
  const query = useEnvironmentQuery(
    serverEnvironment.agentMcpServers({ environmentId, input: {} }),
    useMessages(),
  );
  const [agentFilter, setAgentFilter] = useState<string>("all");
  const section = (children: ReactNode, filter?: ReactNode) => (
    <SettingsSection
      id="agent-mcp-servers"
      title={gt("Found in your agents")}
      description={
        <T>
          Servers your agents load from their own configs. Add one to DevBench and every agent gets
          it. The agent's own config stays as it is.
        </T>
      }
      headerAction={filter}
    >
      {children}
    </SettingsSection>
  );
  if (query.data === null) {
    return section(
      query.error === null ? (
        <SettingsRow
          title={<T>Reading your agents' configs…</T>}
          role="status"
          aria-live="polite"
          aria-busy="true"
        />
      ) : (
        <SettingsRow
          title={<T>Couldn't read your agents' configs</T>}
          description={<span role="alert">{query.error}</span>}
          control={
            <Button variant="outline" size="sm" onClick={() => query.refresh()}>
              <T>Try again</T>
            </Button>
          }
        />
      ),
    );
  }
  const names = new Set(Object.keys(configs));
  // Added when DevBench has it at the same address under the agent's name, or the suffixed name
  // an import picks when that one is taken; another server sharing the name is offered.
  const inDevBench = (server: AgentMcpServer) => {
    const transport = server.transport;
    if (transport === undefined) return false;
    const base = suggestMcpServerName(server.name, new Set());
    const summary = mcpServerTransportSummary(transport);
    return Object.entries(configs).some(
      ([name, config]) =>
        (name === base ||
          (name.startsWith(`${base}-`) && /^\d+$/.test(name.slice(base.length + 1)))) &&
        config.transport.type === transport.type &&
        mcpServerTransportSummary(config.transport) === summary &&
        sameVariables(transport, config.transport),
    );
  };
  // The agents found, once each, in the order they first appear.
  const agents = [
    ...new Map(
      query.data.servers
        .flatMap((server) => server.sources)
        .map((source) => [source.driver, source]),
    ).values(),
  ];
  const shown = agents.some((source) => source.driver === agentFilter) ? agentFilter : "all";
  const servers = query.data.servers
    .filter((server) => shown === "all" || server.sources.some((source) => source.driver === shown))
    .toSorted((left, right) => Number(inDevBench(left)) - Number(inDevBench(right)));
  if (servers.length === 0) {
    return section(
      <SettingsRow
        title={<T>No MCP servers found</T>}
        description={
          <T>None of Claude, Codex, Grok Build, Kiro, Antigravity or fx names one in its config.</T>
        }
      />,
    );
  }
  const filter =
    agents.length < 2 ? undefined : (
      <Select
        value={shown}
        onValueChange={(value) => {
          if (value !== null) setAgentFilter(value);
        }}
      >
        <SelectTrigger aria-label={gt("Show servers from")} className="min-w-40" size="sm">
          <SelectValue>
            {shown === "all" ? (
              <T>All agents</T>
            ) : (
              <AgentOption source={agents.find((source) => source.driver === shown)} />
            )}
          </SelectValue>
        </SelectTrigger>
        <SelectPopup>
          <SelectItem value="all">
            <T>All agents</T>
          </SelectItem>
          {agents.map((source) => (
            <SelectItem key={source.driver} value={source.driver}>
              <AgentOption source={source} />
            </SelectItem>
          ))}
        </SelectPopup>
      </Select>
    );
  const rows = servers.map((server) => {
    const sources = server.sources
      .map((source) =>
        source.project === undefined ? source.agent : `${source.agent} · ${source.project}`,
      )
      .join(", ");
    const added = inDevBench(server);
    return (
      <SettingsRow
        key={`${server.name}\n${server.sources.map((source) => `${source.file}:${source.project ?? ""}`).join("\n")}`}
        title={
          <McpServerTitle
            name={server.name}
            icon={server.icon}
            command={server.transport?.type === "stdio"}
          />
        }
        description={
          server.transport === undefined ? undefined : mcpServerTransportSummary(server.transport)
        }
        status={
          <span className="inline-flex flex-wrap items-center gap-1.5">
            <AgentIcons sources={server.sources} />
            {added
              ? gt("Already in DevBench. From {agents}.", { agents: sources })
              : server.unsupported === "sse"
                ? gt("Uses SSE, which DevBench doesn't support. From {agents}.", {
                    agents: sources,
                  })
                : gt("From {agents}.", { agents: sources })}
          </span>
        }
        control={
          added || server.transport === undefined ? null : (
            <ManagedControl reason={addLockedReason}>
              <Button
                size="sm"
                variant="outline"
                aria-label={gt("Add {server} to DevBench", { server: server.name })}
                disabled={!canAdd}
                onClick={() => onImport(server, suggestMcpServerName(server.name, names))}
              >
                <T>Add to DevBench</T>
              </Button>
            </ManagedControl>
          )
        }
        serverScoped
      />
    );
  });
  return section(rows, filter);
}

/** A server's name with its icon: its site's favicon, else what kind it is. */
function McpServerTitle({
  name,
  icon,
  command,
}: {
  readonly name: string;
  readonly icon: string | undefined;
  readonly command: boolean;
}) {
  return (
    <span className="flex min-w-0 items-center gap-2">
      <McpServerIcon icon={icon} command={command} />
      <span className="min-w-0 truncate">{name}</span>
    </span>
  );
}

/** The agents whose configs name a server, once each; their names follow in the text. */
function AgentIcons({ sources }: { readonly sources: ReadonlyArray<AgentMcpServerSource> }) {
  const agents = [...new Map(sources.map((source) => [source.driver, source])).values()];
  return (
    <span aria-hidden className="inline-flex items-center gap-1">
      {agents.map((source) => (
        <ProviderInstanceIcon
          key={source.driver}
          driverKind={source.driver}
          displayName={source.agent}
          badgeContent="none"
          iconClassName="size-3.5"
        />
      ))}
    </span>
  );
}

/** An agent with its logo, as the filter lists it. */
function AgentOption({ source }: { readonly source: AgentMcpServerSource | undefined }) {
  if (source === undefined) return null;
  return (
    <span className="inline-flex items-center gap-2">
      <ProviderInstanceIcon
        driverKind={source.driver}
        displayName={source.agent}
        badgeContent="none"
        iconClassName="size-3.5"
      />
      {source.agent}
    </span>
  );
}
