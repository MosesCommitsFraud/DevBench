export type DevBenchMcpToolLogo = "devbench";

export interface DevBenchMcpToolPresentation {
  readonly displayName: string;
  readonly logo: DevBenchMcpToolLogo;
}

export type DevBenchMcpToolSummaryAction =
  | "capabilities"
  | "delegate"
  | "task-status"
  | "task-cancel"
  | "thread-create"
  | "thread-list"
  | "thread-read"
  | "thread-send"
  | "thread-wait"
  | "thread-interrupt"
  | "workflow-stop"
  | "background-wait"
  | "thread-configuration"
  | "thread-configure"
  | "thread-fork"
  | "thread-merge"
  | "thread-search"
  | "thread-transfers"
  | "thread-organize"
  | "thread-update"
  | "queue-list"
  | "queue-read"
  | "queue-edit"
  | "queue-cancel"
  | "queue-reorder"
  | "queue-steer"
  | "question-list"
  | "question-read"
  | "question-respond"
  | "secret-request"
  | "worktree-handoff"
  | "worktree-list"
  | "worktree-status"
  | "project-list"
  | "project-read"
  | "project-create"
  | "project-update"
  | "project-delete"
  | "project-clone"
  | "environment-read"
  | "environment-links"
  | "environment-link"
  | "environment-unlink"
  | "environment-update"
  | "theme-read"
  | "theme-set"
  | "mcp-server-list"
  | "mcp-server-update"
  | "mcp-server-remove"
  | "attachment-prepare"
  | "attachment-discard"
  | "attachment-send"
  | "link-pr"
  | "unlink-pr"
  | "list-prs"
  | "watch-pr"
  | "unwatch-pr"
  | "write-pr-guides"
  | "read-pr-guide"
  | "list-issues"
  | "read-issue"
  | "create-issue"
  | "comment-issue"
  | "set-issue-state"
  | "link-issue"
  | "unlink-issue"
  | "list-thread-issues"
  | "read-pr"
  | "list-repo-prs"
  | "search-repo-prs"
  | "create-pr"
  | "update-pr"
  | "respond-pr"
  | "merge-pr"
  | "review-pr"
  | "ci-logs"
  | "ci-rerun"
  | "browser"
  | "device"
  | "machine"
  | "html-preview"
  | "html-render"
  | "send-to-user";

export interface DevBenchMcpToolDefinition {
  readonly displayName: string;
  readonly labels: readonly [action: string, running: string, completed: string, detail: string];
  readonly icon:
    | "devbench"
    | "browser"
    | "device"
    | "pull-request"
    | "machine"
    | "terminal"
    | "eye"
    | "square-pen";
  readonly summaryAction: DevBenchMcpToolSummaryAction;
}

function tool(
  labels: DevBenchMcpToolDefinition["labels"],
  summaryAction: DevBenchMcpToolSummaryAction,
  icon: DevBenchMcpToolDefinition["icon"] = "devbench",
  displayName = `${labels[0]} ${labels[3]}`,
): DevBenchMcpToolDefinition {
  return { displayName, labels, icon, summaryAction };
}

// Codex registers "devbench-direct" for DevBench tools kept out of Code Mode.
const DEVBENCH_MCP_SERVER_ALIASES = new Set(["devbench", "devbench-direct", "devbench_direct"]);

// `server: null` removes the server, so that call reads as a removal.
const MCP_SERVER_REMOVE = tool(
  ["Remove", "Removing", "Removed", "an MCP server"],
  "mcp-server-remove",
);

const PULL_REQUEST_SEARCH = tool(
  ["Search", "Searching", "Searched", "pull requests"],
  "search-repo-prs",
  "pull-request",
);

const DEVBENCH_MCP_TOOLS: Readonly<Record<string, DevBenchMcpToolDefinition>> = {
  link_pull_request: tool(
    ["Link", "Linking", "Linked", "a pull request"],
    "link-pr",
    "pull-request",
  ),
  link_pull_requests: tool(
    ["Link", "Linking", "Linked", "pull requests"],
    "link-pr",
    "pull-request",
  ),
  unlink_pull_request: tool(
    ["Unlink", "Unlinking", "Unlinked", "a pull request"],
    "unlink-pr",
    "pull-request",
  ),
  unlink_pull_requests: tool(
    ["Unlink", "Unlinking", "Unlinked", "pull requests by state"],
    "unlink-pr",
    "pull-request",
  ),
  list_thread_pull_requests: tool(
    ["Check", "Checking", "Checked", "linked pull requests"],
    "list-prs",
    "pull-request",
  ),
  watch_pull_request: tool(
    ["Watch", "Watching", "Watching", "a pull request"],
    "watch-pr",
    "pull-request",
  ),
  unwatch_pull_request: tool(
    ["Stop watching", "Unwatching", "Stopped watching", "a pull request"],
    "unwatch-pr",
    "pull-request",
  ),
  write_pull_request_guides: tool(
    ["Write", "Writing", "Started writing", "review guides"],
    "write-pr-guides",
    "pull-request",
  ),
  read_pull_request_guide: tool(
    ["Read", "Reading", "Read", "a review guide"],
    "read-pr-guide",
    "pull-request",
  ),
  list_issues: tool(["List", "Listing", "Listed", "issues"], "list-issues"),
  read_issue: tool(["Read", "Reading", "Read", "an issue"], "read-issue"),
  create_issue: tool(["File", "Filing", "Filed", "an issue"], "create-issue"),
  comment_on_issue: tool(
    ["Comment on", "Commenting on", "Commented on", "an issue"],
    "comment-issue",
  ),
  set_issue_state: tool(["Change", "Changing", "Changed", "an issue's state"], "set-issue-state"),
  link_issue: tool(["Link", "Linking", "Linked", "an issue"], "link-issue"),
  unlink_issue: tool(["Unlink", "Unlinking", "Unlinked", "an issue"], "unlink-issue"),
  list_thread_issues: tool(["Check", "Checking", "Checked", "linked issues"], "list-thread-issues"),
  pull_request_read: tool(["Read", "Reading", "Read", "a pull request"], "read-pr", "pull-request"),
  pull_request_list: tool(
    ["List", "Listing", "Listed", "pull requests"],
    "list-repo-prs",
    "pull-request",
  ),
  pull_request_create: tool(
    ["Open", "Opening", "Opened", "a pull request"],
    "create-pr",
    "pull-request",
  ),
  pull_request_update: tool(
    ["Update", "Updating", "Updated", "a pull request"],
    "update-pr",
    "pull-request",
  ),
  pull_request_respond: tool(
    ["Respond", "Responding", "Responded", "on a pull request"],
    "respond-pr",
    "pull-request",
  ),
  pull_request_review: tool(
    ["Review", "Reviewing", "Reviewed", "a pull request"],
    "review-pr",
    "pull-request",
  ),
  ci_logs: tool(["Read", "Reading", "Read", "CI logs"], "ci-logs", "pull-request"),
  ci_rerun: tool(["Re-run", "Re-running", "Re-ran", "CI"], "ci-rerun", "pull-request"),
  pull_request_merge: tool(
    ["Merge", "Merging", "Merged", "a pull request"],
    "merge-pr",
    "pull-request",
  ),
  orchestrator_capabilities: tool(
    ["Get", "Getting", "Got", "orchestration capabilities"],
    "capabilities",
  ),
  delegate_task: tool(["Delegate", "Delegating", "Delegated", "a child task"], "delegate"),
  task_status: tool(["Get", "Getting", "Got", "delegated task status"], "task-status"),
  task_cancel: tool(
    ["Cancel", "Canceling", "Requested cancellation of", "a delegated task"],
    "task-cancel",
  ),
  request_secret: tool(["Ask for", "Asking for", "Asked for", "a secret"], "secret-request"),
  create_threads: tool(["Create", "Creating", "Created", "DevBench threads"], "thread-create"),
  devbench_thread_start: tool(
    ["Start", "Starting", "Started", "a DevBench thread"],
    "thread-create",
  ),
  devbench_thread_list: tool(["List", "Listing", "Listed", "DevBench threads"], "thread-list"),
  devbench_thread_read: tool(["Read", "Reading", "Read", "a DevBench thread"], "thread-read"),
  devbench_thread_send: tool(["Send", "Sending", "Sent", "to a DevBench thread"], "thread-send"),
  devbench_thread_wait: tool(["Wait", "Waiting", "Waited", "for a DevBench thread"], "thread-wait"),
  devbench_workflow_stop: tool(
    ["Stop", "Stopping", "Requested a stop for", "a workflow"],
    "workflow-stop",
  ),
  devbench_background_wait: tool(
    ["Update", "Updating", "Updated", "background waits"],
    "background-wait",
  ),
  devbench_thread_interrupt: tool(
    ["Interrupt", "Interrupting", "Requested an interrupt of", "a DevBench thread"],
    "thread-interrupt",
  ),
  devbench_worktree_handoff: tool(
    ["Hand off", "Handing off", "Handed off", "thread to a git worktree"],
    "worktree-handoff",
  ),
  devbench_worktree_status: tool(
    ["Get", "Getting", "Got", "thread worktree status"],
    "worktree-status",
  ),
  preview_status: tool(["Get", "Getting", "Got", "preview browser status"], "browser", "browser"),
  preview_open: tool(
    ["Open", "Opening", "Opened", "a page in the preview browser"],
    "browser",
    "browser",
  ),
  preview_navigate: tool(
    ["Navigate", "Navigating", "Navigated", "the preview browser"],
    "browser",
    "browser",
  ),
  preview_dialog: tool(
    ["Respond", "Responding", "Responded", "to a preview browser dialog"],
    "browser",
    "browser",
  ),
  preview_snapshot: tool(
    ["Take a snapshot of", "Taking a snapshot of", "Took a snapshot of", "the preview page"],
    "browser",
    "browser",
    "Snapshot the preview page",
  ),
  preview_act: tool(["Use", "Using", "Used", "the preview browser"], "browser", "browser"),
  preview_click: tool(
    ["Click", "Clicking", "Clicked", "in the preview browser"],
    "browser",
    "browser",
  ),
  preview_press: tool(
    ["Press", "Pressing", "Pressed", "a key in the preview browser"],
    "browser",
    "browser",
  ),
  preview_type: tool(["Type", "Typing", "Typed", "in the preview browser"], "browser", "browser"),
  preview_hover: tool(
    ["Hover", "Hovering", "Hovered", "in the preview browser"],
    "browser",
    "browser",
  ),
  preview_select: tool(
    ["Choose", "Choosing", "Chose", "an option in the preview browser"],
    "browser",
    "browser",
  ),
  preview_drag: tool(
    ["Drag", "Dragging", "Dragged", "in the preview browser"],
    "browser",
    "browser",
  ),
  preview_upload: tool(
    ["Upload", "Uploading", "Uploaded", "files to the preview browser"],
    "browser",
    "browser",
  ),
  preview_scroll: tool(
    ["Scroll", "Scrolling", "Scrolled", "the preview browser"],
    "browser",
    "browser",
  ),
  preview_resize: tool(
    ["Resize", "Resizing", "Resized", "the preview browser"],
    "browser",
    "browser",
  ),
  preview_evaluate: tool(
    ["Evaluate", "Evaluating", "Evaluated", "script in the preview browser"],
    "browser",
    "browser",
  ),
  preview_wait_for: tool(
    ["Wait", "Waiting", "Waited", "for the preview page"],
    "browser",
    "browser",
  ),
  preview_set_appearance: tool(
    ["Set", "Setting", "Set", "preview browser appearance"],
    "browser",
    "browser",
  ),
  preview_recording_start: tool(
    ["Start", "Starting", "Started", "recording the preview browser"],
    "browser",
    "browser",
  ),
  preview_recording_stop: tool(
    ["Stop", "Stopping", "Stopped", "recording the preview browser"],
    "browser",
    "browser",
  ),
  device_list: tool(["List", "Listing", "Listed", "simulators and emulators"], "device", "device"),
  device_open: tool(
    ["Open", "Opening", "Opened", "a device in the Device panel"],
    "device",
    "device",
  ),
  device_screenshot: tool(
    ["Take a screenshot of", "Taking a screenshot of", "Took a screenshot of", "the device"],
    "device",
    "device",
  ),
  device_close: tool(["Close", "Closing", "Closed", "a device"], "device", "device"),
  machine_list: tool(["List", "Listing", "Listed", "machines"], "machine", "machine"),
  machine_status: tool(["Check", "Checking", "Checked", "a machine"], "machine", "machine"),
  machine_wake: tool(["Wake", "Waking", "Woke", "a machine"], "machine", "machine"),
  machine_power: tool(["Power", "Powering", "Powered", "a machine"], "machine", "machine"),
  machine_exec: tool(["Run", "Running", "Ran", "a command on a machine"], "machine", "terminal"),
  machine_read_file: tool(["Read", "Reading", "Read", "a file on a machine"], "machine", "eye"),
  machine_write_file: tool(
    ["Edit", "Editing", "Edited", "a file on a machine"],
    "machine",
    "square-pen",
  ),
  vm_list: tool(["List", "Listing", "Listed", "VMs"], "machine", "machine"),
  vm_action: tool(["Power", "Powering", "Powered", "a VM"], "machine", "machine"),
  local_model_list: tool(["List", "Listing", "Listed", "local models"], "machine", "machine"),
  local_model_action: tool(
    ["Start or stop", "Starting or stopping", "Started or stopped", "a local model"],
    "machine",
    "machine",
  ),
  vm_screenshot: tool(
    ["Take a screenshot of", "Taking a screenshot of", "Took a screenshot of", "a VM"],
    "machine",
    "machine",
  ),
  vm_act: tool(["Use", "Using", "Used", "a VM's mouse and keyboard"], "machine", "machine"),
  devbench_queue: tool(["Manage", "Managing", "Managed", "queued messages"], "queue-edit"),
  devbench_pending_request: tool(
    ["Handle", "Handling", "Handled", "pending questions"],
    "question-respond",
  ),
  devbench_workflow: tool(["Use", "Using", "Used", "workflow runs"], "thread-send"),
  devbench_submit_output: tool(["Submit", "Submitting", "Submitted", "the result"], "thread-send"),
  devbench_queue_list: tool(["List", "Listing", "Listed", "queued messages"], "queue-list"),
  devbench_queue_read: tool(["Read", "Reading", "Read", "a queued message"], "queue-read"),
  devbench_queue_edit: tool(["Edit", "Editing", "Edited", "a queued message"], "queue-edit"),
  devbench_queue_cancel: tool(
    ["Cancel", "Canceling", "Requested cancellation of", "a queued run"],
    "queue-cancel",
  ),
  devbench_queue_reorder: tool(
    ["Reorder", "Reordering", "Reordered", "a queued run"],
    "queue-reorder",
  ),
  devbench_queue_promote_to_steer: tool(
    ["Steer with", "Steering with", "Requested steering with", "a queued message"],
    "queue-steer",
  ),
  devbench_pending_request_list: tool(
    ["List", "Listing", "Listed", "pending questions"],
    "question-list",
  ),
  devbench_pending_request_read: tool(
    ["Read", "Reading", "Read", "pending questions"],
    "question-read",
  ),
  devbench_pending_request_respond: tool(
    ["Answer", "Answering", "Answered", "pending questions"],
    "question-respond",
  ),
  devbench_thread_configuration: tool(
    ["Read", "Reading", "Read", "thread configuration"],
    "thread-configuration",
  ),
  devbench_thread_configure: tool(
    ["Use", "Using", "Used", "thread model settings"],
    "thread-configure",
  ),
  devbench_thread_transfer: tool(["Use", "Using", "Used", "thread transfers"], "thread-fork"),
  devbench_thread_fork: tool(
    ["Fork", "Forking", "Requested a fork of", "this thread"],
    "thread-fork",
  ),
  devbench_thread_merge_back: tool(
    ["Merge", "Merging", "Requested a merge of", "thread context"],
    "thread-merge",
  ),
  devbench_thread_search: tool(
    ["Search", "Searching", "Searched", "thread content"],
    "thread-search",
  ),
  devbench_thread_transfers: tool(
    ["Read", "Reading", "Read", "thread transfers"],
    "thread-transfers",
  ),
  devbench_thread_organize: tool(
    ["Organize", "Organizing", "Organized", "a thread"],
    "thread-organize",
  ),
  devbench_thread_update: tool(
    ["Update", "Updating", "Updated", "DevBench thread metadata"],
    "thread-update",
  ),
  devbench_worktree_list: tool(
    ["List", "Listing", "Listed", "workspace branches"],
    "worktree-list",
  ),
  devbench_preview_list: tool(["List", "Listing", "Listed", "preview tabs"], "browser", "browser"),
  devbench_preview_close: tool(
    ["Close", "Closing", "Closed", "a preview tab"],
    "browser",
    "browser",
  ),
  devbench_environment_read: tool(
    ["Read", "Reading", "Read", "environment preferences"],
    "environment-read",
  ),
  devbench_thread_handoff: tool(
    ["Ask", "Asking", "Asked", "to move this thread to another environment"],
    "thread-update",
  ),
  devbench_environment_links: tool(
    ["List", "Listing", "Listed", "linked environments"],
    "environment-links",
  ),
  devbench_environment_link: tool(
    ["Ask to link", "Asking to link", "Asked to link", "an environment"],
    "environment-link",
  ),
  devbench_environment_unlink: tool(
    ["Forget", "Forgetting", "Forgot", "a linked environment"],
    "environment-unlink",
  ),
  devbench_environment_preferences_update: tool(
    ["Update", "Updating", "Updated", "environment preferences"],
    "environment-update",
  ),
  devbench_theme_read: tool(["Read", "Reading", "Read", "themes"], "theme-read"),
  devbench_theme_set: tool(["Set", "Setting", "Set", "the theme"], "theme-set"),
  devbench_mcp_servers_read: tool(["List", "Listing", "Listed", "MCP servers"], "mcp-server-list"),
  devbench_mcp_server_update: tool(
    ["Set up", "Setting up", "Set up", "an MCP server"],
    "mcp-server-update",
  ),
  devbench_thread_launch: tool(
    ["Launch", "Launching", "Launched", "a project thread"],
    "thread-create",
  ),
  devbench_thread_import: tool(
    ["Import", "Importing", "Imported", "a thread from another environment"],
    "thread-create",
  ),
  devbench_project_list: tool(["List", "Listing", "Listed", "projects"], "project-list"),
  devbench_project_read: tool(["Read", "Reading", "Read", "a project"], "project-read"),
  devbench_project_create: tool(
    ["Register", "Registering", "Registered", "a project"],
    "project-create",
  ),
  devbench_project_update: tool(["Update", "Updating", "Updated", "a project"], "project-update"),
  devbench_project_delete: tool(["Delete", "Deleting", "Deleted", "a project"], "project-delete"),
  devbench_project_clone: tool(["Clone", "Cloning", "Cloned", "a repository"], "project-clone"),
  devbench_attachment_prepare_upload: tool(
    ["Prepare", "Preparing", "Prepared", "an attachment upload"],
    "attachment-prepare",
  ),
  devbench_attachment_discard: tool(
    ["Discard", "Discarding", "Discarded", "a pending attachment"],
    "attachment-discard",
  ),
  devbench_thread_send_attachments: tool(
    ["Send", "Sending", "Sent", "attachments"],
    "attachment-send",
  ),
  html_preview: tool(["Preview", "Previewing", "Previewed", "an HTML page"], "html-preview"),
  html_render: tool(["Render", "Rendering", "Rendered", "an HTML page"], "html-render"),
  send_to_user: tool(["Send", "Sending", "Sent", "a message"], "send-to-user"),
};

export const DEVBENCH_MCP_TOOL_NAMES: ReadonlySet<string> = new Set(
  Object.keys(DEVBENCH_MCP_TOOLS),
);

function normalizeDevBenchMcpToolLabel(value: string): string {
  return value.replace(/\s+(?:complete|completed)\s*$/i, "").trim();
}

// Timelines resolve every work row's tool name on each update; names repeat across updates.
// ACP titles can carry whole commands, so long labels are parsed but not kept.
const toolNameCache = new Map<string, string | null>();
const TOOL_NAME_CACHE_LIMIT = 10_000;
const TOOL_NAME_CACHE_MAX_KEY_LENGTH = 256;

function resolveDevBenchMcpToolName(value: string): string | null {
  if (value.length > TOOL_NAME_CACHE_MAX_KEY_LENGTH) return parseDevBenchMcpToolName(value);
  const cached = toolNameCache.get(value);
  if (cached !== undefined) return cached;
  const name = parseDevBenchMcpToolName(value);
  if (toolNameCache.size >= TOOL_NAME_CACHE_LIMIT) toolNameCache.clear();
  toolNameCache.set(value, name);
  return name;
}

// ACP tool prefixes vary; match loosely but require a known display-name entry.
function parseDevBenchMcpToolName(value: string): string | null {
  const label = normalizeDevBenchMcpToolLabel(value);
  const mcpMatch = /^mcp__(?<server>.+?)__(?<tool>.+)$/i.exec(label);
  if (mcpMatch?.groups) {
    const { server, tool } = mcpMatch.groups;
    return server !== undefined &&
      tool !== undefined &&
      DEVBENCH_MCP_SERVER_ALIASES.has(server.toLowerCase())
      ? tool
      : null;
  }

  const namespaceMatch =
    /^(?<server>devbench[-_]direct|devbench)(?:[.:/]|\s*·\s*)(?<tool>.+)$/i.exec(label);
  if (namespaceMatch?.groups) {
    return namespaceMatch.groups.tool ?? null;
  }

  const prefixed = /^(?:mcp[-_]{1,2})?devbench(?:__|[-_.:/ ])(?<tool>.+)$/i.exec(label);
  // Tool names can start with the server name ("devbench_queue"), so the whole label is a candidate too.
  for (const candidate of [prefixed?.groups?.tool, label]) {
    if (candidate !== undefined && Object.hasOwn(DEVBENCH_MCP_TOOLS, candidate)) return candidate;
  }
  // OpenCode 2 thread prefixes can contain underscores; choose the longest known tool-name suffix.
  if (!/^devbench-/i.test(label)) return null;
  let longest: string | null = null;
  for (const tool of Object.keys(DEVBENCH_MCP_TOOLS)) {
    if (label.endsWith(`_${tool}`) && tool.length > (longest?.length ?? 0)) longest = tool;
  }
  return longest;
}

export function resolveDevBenchMcpToolId(toolName: string | null | undefined): string | null {
  const name = toolName == null ? null : resolveDevBenchMcpToolName(toolName);
  return name !== null && Object.hasOwn(DEVBENCH_MCP_TOOLS, name) ? name : null;
}

type SummaryInput = Readonly<Record<string, unknown>>;

const asSummaryInput = (input: unknown): SummaryInput | undefined =>
  typeof input === "object" && input !== null ? (input as SummaryInput) : undefined;

/** Action tools present each call as the single-purpose tool its action replaced. */
const ACTION_TOOLS: Readonly<Record<string, (action: string) => string | undefined>> = {
  preview_act: (action) => `preview_${action}`,
  devbench_queue: (action) => `devbench_queue_${action}`,
  devbench_pending_request: (action) => `devbench_pending_request_${action}`,
  devbench_thread_transfer: (action) =>
    ({
      fork: "devbench_thread_fork",
      merge_back: "devbench_thread_merge_back",
      status: "devbench_thread_transfers",
    })[action],
};

/** Pass the call's input so an action tool resolves to the labels and summary of its action. */
export function resolveDevBenchMcpToolDefinition(
  toolName: string | null | undefined,
  input?: unknown,
): DevBenchMcpToolDefinition | null {
  const name = toolName == null ? null : resolveDevBenchMcpToolName(toolName);
  if (name === null || !Object.hasOwn(DEVBENCH_MCP_TOOLS, name)) return null;
  const fields = asSummaryInput(input);
  if (name === "pull_request_list") {
    const query = fields?.query ?? asSummaryInput(fields?.args)?.query;
    if (typeof query === "string" && query.trim() !== "") return PULL_REQUEST_SEARCH;
  }
  if (name === "devbench_mcp_server_update" && fields?.server === null) return MCP_SERVER_REMOVE;
  const action = fields?.action;
  const actionTool = typeof action === "string" ? ACTION_TOOLS[name]?.(action) : undefined;
  return actionTool !== undefined && Object.hasOwn(DEVBENCH_MCP_TOOLS, actionTool)
    ? DEVBENCH_MCP_TOOLS[actionTool]!
    : DEVBENCH_MCP_TOOLS[name]!;
}

/** Tools whose summary depends on which fields a call sets. */
const ACTION_SUMMARIES: Readonly<
  Record<string, (input: SummaryInput) => DevBenchMcpToolSummaryAction | undefined>
> = {
  devbench_thread_configure: ({ modelSelection }) =>
    modelSelection === undefined ? "thread-configuration" : "thread-configure",
};

export function resolveDevBenchMcpSummaryAction(
  toolName: string | null | undefined,
  input: unknown,
): DevBenchMcpToolSummaryAction | null {
  const definition = resolveDevBenchMcpToolDefinition(toolName, input);
  if (definition === null) return null;
  const summarize = ACTION_SUMMARIES[resolveDevBenchMcpToolName(toolName!) ?? ""];
  const fields = asSummaryInput(input);
  return (fields && summarize?.(fields)) ?? definition.summaryAction;
}

export function resolveDevBenchMcpToolPresentation(
  toolName: string | null | undefined,
  input?: unknown,
): DevBenchMcpToolPresentation | null {
  const definition = resolveDevBenchMcpToolDefinition(toolName, input);
  return definition === null ? null : { displayName: definition.displayName, logo: "devbench" };
}
