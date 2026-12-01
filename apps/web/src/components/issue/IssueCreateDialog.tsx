import type { IssueScopeTarget } from "@devbench/client-runtime/issue-list";
import { squashAtomCommandFailure } from "@devbench/client-runtime/state/runtime";
import type {
  IssueAssigneeCandidate,
  IssueCreateResult,
  IssueLabelCandidate,
} from "@devbench/contracts";
import { Atom } from "effect/reactivity";
import { msg, T, useGT, useMessages } from "gt-react";
import { CheckIcon, ChevronDownIcon, TagIcon, UserPlusIcon } from "lucide-react";
import { useRef, useState } from "react";

import { m } from "~/i18n/messages";
import { appAtomRegistry } from "~/rpc/atomRegistry";
import { useProjects } from "~/state/entities";
import { issueEnvironment, refreshIssueLists } from "~/state/issues";
import { useEnvironmentQuery } from "~/state/query";
import { useDebouncedValue } from "~/state/queries";
import { useAtomCommand } from "~/state/use-atom-command";
import { issueAssigneeSearchView } from "@devbench/client-runtime/issue-selection";

import { PullRequestCandidatePicker } from "../pullRequest/PullRequestCandidatePicker";
import { PullRequestMarkdown } from "../pullRequest/PullRequestMarkdown";
import { PullRequestMarkdownTextarea } from "../pullRequest/PullRequestMarkdownTextarea";
import { readableFailure } from "../pullRequest/pullRequestDetail.logic";
import { pullRequestLabelColor } from "../pullRequest/pullRequestList.logic";
import { Button } from "../ui/button";
import {
  Dialog,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "../ui/dialog";
import { Input } from "../ui/input";
import { Menu, MenuPopup, MenuRadioGroup, MenuRadioItem, MenuTrigger } from "../ui/menu";
import { Toggle, ToggleGroup } from "../ui/toggle-group";
import {
  buildIssueCreateInput,
  issueCreateTargetKey,
  resolveIssueCreateTarget,
} from "./issueCreate.logic";
import { issueTrackerPresentation } from "./issuePresentation";

/** Asks the issues page to open the dialog; held until the page closes it, so it survives navigating there. */
export const issueCreateDialogRequestAtom = Atom.make(false).pipe(
  Atom.keepAlive,
  Atom.withLabel("issues:create-dialog-request"),
);

export function requestIssueCreateDialog(): void {
  appAtomRegistry.set(issueCreateDialogRequestAtom, true);
}

export function settleIssueCreateDialogRequest(): void {
  appAtomRegistry.set(issueCreateDialogRequestAtom, false);
}

function issueCreateTargetLabel(target: IssueScopeTarget): string {
  const { providerName } = issueTrackerPresentation(target.input.tracker);
  return `${providerName} · ${target.input.scope}`;
}

export function IssueCreateDialog({
  open,
  onOpenChange,
  targets,
  targetsPending = false,
  onCreated,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  /** The scopes this viewer may file in, as the issues list reads them. */
  targets: ReadonlyArray<IssueScopeTarget>;
  /** The listing that names the scopes is still being read. */
  targetsPending?: boolean;
  onCreated: (target: IssueScopeTarget, result: IssueCreateResult) => void;
}) {
  const gt = useGT();
  const titleRef = useRef<HTMLInputElement>(null);
  const [pickedKey, setPickedKey] = useState<string | null>(null);
  const [title, setTitle] = useState("");
  const [body, setBody] = useState("");
  const [preview, setPreview] = useState(false);
  const [labels, setLabels] = useState<ReadonlyArray<IssueLabelCandidate>>([]);
  const [assignees, setAssignees] = useState<ReadonlyArray<IssueAssigneeCandidate>>([]);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const create = useAtomCommand(issueEnvironment.create, { reportFailure: false });
  const projects = useProjects();

  const [openSeen, setOpenSeen] = useState(open);
  if (openSeen !== open) {
    setOpenSeen(open);
    if (open) {
      setTitle("");
      setBody("");
      setPreview(false);
      setLabels([]);
      setAssignees([]);
      setError(null);
    }
  }

  const target = resolveIssueCreateTarget(targets, pickedKey);
  const input =
    target === null ? null : buildIssueCreateInput(target, { title, body, labels, assignees });
  const cwd =
    target === null
      ? ""
      : (projects.find(
          (project) =>
            project.environmentId === target.environmentId && project.id === target.input.projectId,
        )?.workspaceRoot ?? "");
  const capabilities = target?.tracker.capabilities ?? null;

  const pickTarget = (key: string) => {
    if (key === pickedKey) return;
    setPickedKey(key);
    // Labels and people belong to the scope they were picked in.
    setLabels([]);
    setAssignees([]);
  };

  const submit = async () => {
    if (pending || target === null || input === null) return;
    setPending(true);
    setError(null);
    const result = await create({ environmentId: target.environmentId, input });
    setPending(false);
    if (result._tag === "Failure") {
      setError(
        readableFailure(squashAtomCommandFailure(result), m(msg("The tracker refused it."))),
      );
      return;
    }
    refreshIssueLists(target.environmentId);
    onCreated(target, result.value);
    onOpenChange(false);
  };

  return (
    <Dialog open={open} onOpenChange={(next) => (pending ? undefined : onOpenChange(next))}>
      <DialogPopup className="max-w-2xl" initialFocus={titleRef}>
        <DialogHeader>
          <DialogTitle>
            <T>New issue</T>
          </DialogTitle>
        </DialogHeader>
        <DialogPanel>
          <div className="flex flex-col gap-3">
            {target === null ? (
              <p className="text-sm text-muted-foreground">
                {targetsPending ? (
                  <T>Reading the trackers…</T>
                ) : (
                  <T>No tracker here can file issues, or this connection may not write to one.</T>
                )}
              </p>
            ) : (
              <>
                {targets.length > 1 ? (
                  <Menu>
                    <MenuTrigger
                      aria-label={gt("Tracker: {target}", {
                        target: issueCreateTargetLabel(target),
                      })}
                      disabled={pending}
                      render={<Button variant="outline" size="sm" className="self-start" />}
                    >
                      <TargetLabel target={target} />
                      <ChevronDownIcon aria-hidden className="size-3" />
                    </MenuTrigger>
                    <MenuPopup align="start">
                      <MenuRadioGroup
                        value={issueCreateTargetKey(target)}
                        onValueChange={(key: string) => pickTarget(key)}
                      >
                        {targets.map((option) => (
                          <MenuRadioItem
                            key={issueCreateTargetKey(option)}
                            value={issueCreateTargetKey(option)}
                            closeOnClick
                          >
                            <TargetLabel target={option} />
                          </MenuRadioItem>
                        ))}
                      </MenuRadioGroup>
                    </MenuPopup>
                  </Menu>
                ) : (
                  <p className="flex items-center gap-1.5 text-xs text-muted-foreground">
                    <TargetLabel target={target} />
                  </p>
                )}
                <Input
                  ref={titleRef}
                  aria-label={gt("Title", { $context: "issue title field" })}
                  placeholder={gt("Title", { $context: "issue title field" })}
                  value={title}
                  readOnly={pending}
                  onChange={(event) => setTitle(event.target.value)}
                  onKeyDown={(event) => {
                    if (
                      event.key !== "Enter" ||
                      event.repeat ||
                      event.nativeEvent.isComposing ||
                      event.keyCode === 229
                    )
                      return;
                    event.preventDefault();
                    void submit();
                  }}
                />
                <div className="flex flex-col gap-2">
                  <ToggleGroup
                    aria-label={gt("Markdown editor mode")}
                    variant="segmented"
                    value={[preview ? "preview" : "write"]}
                    disabled={pending}
                    onValueChange={(next) => {
                      const mode = next[0];
                      if (mode === "write" || mode === "preview") setPreview(mode === "preview");
                    }}
                  >
                    <Toggle value="write">
                      <T context="verb, markdown editor mode">Write</T>
                    </Toggle>
                    <Toggle value="preview">
                      <T context="markdown editor mode">Preview</T>
                    </Toggle>
                  </ToggleGroup>
                  {preview ? (
                    <div className="min-h-36 rounded-lg border border-border/60 px-3 py-2">
                      {body.trim().length === 0 ? (
                        <p className="text-xs text-muted-foreground">
                          <T>Nothing to preview.</T>
                        </p>
                      ) : (
                        <PullRequestMarkdown
                          text={body}
                          cwd={cwd}
                          environmentId={target.environmentId}
                        />
                      )}
                    </div>
                  ) : (
                    <PullRequestMarkdownTextarea
                      completionScope={null}
                      value={body}
                      rows={8}
                      disabled={pending}
                      placeholder={gt("Describe the issue. Markdown works.")}
                      aria-label={gt("Description")}
                      onValueChange={setBody}
                      onKeyDown={(event) => {
                        if (event.nativeEvent.isComposing || event.keyCode === 229) return;
                        if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
                          event.preventDefault();
                          if (!event.repeat) void submit();
                        }
                      }}
                    />
                  )}
                </div>
                {capabilities?.labels === true || capabilities?.assignees === true ? (
                  <div className="flex flex-col divide-y divide-border/60 text-xs">
                    {capabilities.labels ? (
                      <div className="flex min-h-8 items-center gap-2 py-1">
                        <span className="w-20 shrink-0 text-muted-foreground">
                          <T>Labels</T>
                        </span>
                        <span className="min-w-0 flex-1 truncate">
                          {labels.length === 0 ? (
                            <span className="text-muted-foreground">
                              <T>None</T>
                            </span>
                          ) : (
                            labels.map((label) => label.name).join(", ")
                          )}
                        </span>
                        <LabelPicker
                          key={issueCreateTargetKey(target)}
                          target={target}
                          picked={labels}
                          disabled={pending}
                          onChange={setLabels}
                        />
                      </div>
                    ) : null}
                    {capabilities.assignees ? (
                      <div className="flex min-h-8 items-center gap-2 py-1">
                        <span className="w-20 shrink-0 text-muted-foreground">
                          <T>Assignees</T>
                        </span>
                        <span className="min-w-0 flex-1 truncate">
                          {assignees.length === 0 ? (
                            <span className="text-muted-foreground">
                              <T>Nobody</T>
                            </span>
                          ) : (
                            assignees.map((person) => person.name ?? person.login).join(", ")
                          )}
                        </span>
                        <AssigneePicker
                          key={issueCreateTargetKey(target)}
                          target={target}
                          picked={assignees}
                          disabled={pending}
                          onChange={setAssignees}
                        />
                      </div>
                    ) : null}
                  </div>
                ) : null}
              </>
            )}
            {error === null ? null : (
              <p role="alert" className="text-xs text-destructive">
                {error}
              </p>
            )}
          </div>
        </DialogPanel>
        <DialogFooter>
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={pending}
            onClick={() => onOpenChange(false)}
          >
            <T>Cancel</T>
          </Button>
          <Button
            type="button"
            size="sm"
            disabled={pending || input === null}
            onClick={() => void submit()}
          >
            {pending ? gt("Creating…") : gt("Create issue")}
          </Button>
        </DialogFooter>
      </DialogPopup>
    </Dialog>
  );
}

function TargetLabel({ target }: { target: IssueScopeTarget }) {
  const { Icon, providerName } = issueTrackerPresentation(target.input.tracker);
  return (
    <span className="flex min-w-0 items-center gap-1.5">
      <Icon aria-hidden className="size-3.5 shrink-0" />
      <span className="shrink-0">{providerName}</span>
      <span className="min-w-0 truncate text-muted-foreground">{target.input.scope}</span>
    </span>
  );
}

function toggled<T>(list: ReadonlyArray<T>, item: T, same: (a: T, b: T) => boolean) {
  return list.some((entry) => same(entry, item))
    ? list.filter((entry) => !same(entry, item))
    : [...list, item];
}

function LabelPicker({
  target,
  picked,
  disabled,
  onChange,
}: {
  target: IssueScopeTarget;
  picked: ReadonlyArray<IssueLabelCandidate>;
  disabled: boolean;
  onChange: (labels: ReadonlyArray<IssueLabelCandidate>) => void;
}) {
  const gt = useGT();
  const resolve = useMessages();
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const candidatesQuery = useEnvironmentQuery(
    open
      ? issueEnvironment.candidates({ environmentId: target.environmentId, input: target.input })
      : null,
    resolve,
  );
  const needle = query.trim().toLowerCase();
  const candidates = (candidatesQuery.data?.labels ?? []).filter(
    (label) =>
      needle.length === 0 ||
      label.name.toLowerCase().includes(needle) ||
      (label.description ?? "").toLowerCase().includes(needle),
  );
  return (
    <PullRequestCandidatePicker
      icon={<TagIcon className="size-3.5" />}
      label={gt("Change labels")}
      allowed={!disabled}
      disabledReason={gt("Wait until the issue is filed.")}
      open={open}
      onOpenChange={setOpen}
      query={query}
      onQueryChange={setQuery}
      searchLabel={gt("Search labels")}
      isPending={candidatesQuery.isPending && candidatesQuery.data === null}
      error={candidatesQuery.data === null ? candidatesQuery.error : null}
      candidates={candidates}
      emptyLabel={gt("This tracker has no labels.")}
      noMatchLabel={gt("No label matches that.")}
      errorLabel={gt("The labels could not be read.")}
      truncated={candidatesQuery.data?.truncated === true}
      truncatedLabel={gt("More labels exist than are listed here.")}
      candidateKey={(candidate) => candidate.name}
      onSelect={(candidate) => onChange(toggled(picked, candidate, (a, b) => a.name === b.name))}
    >
      {(candidate) => {
        const dot = pullRequestLabelColor(candidate.color);
        return (
          <>
            <span
              aria-hidden
              className="size-2 shrink-0 rounded-full bg-muted-foreground"
              {...(dot ? { style: { backgroundColor: dot } } : {})}
            />
            <span className="min-w-0 flex-1 truncate">
              {candidate.name}
              {candidate.description ? (
                <span className="text-muted-foreground"> · {candidate.description}</span>
              ) : null}
            </span>
            {picked.some((label) => label.name === candidate.name) ? (
              <CheckIcon
                aria-label={gt("Applied", { $context: "label is applied to the issue" })}
                className="size-3.5 shrink-0"
              />
            ) : null}
          </>
        );
      }}
    </PullRequestCandidatePicker>
  );
}

function AssigneePicker({
  target,
  picked,
  disabled,
  onChange,
}: {
  target: IssueScopeTarget;
  picked: ReadonlyArray<IssueAssigneeCandidate>;
  disabled: boolean;
  onChange: (assignees: ReadonlyArray<IssueAssigneeCandidate>) => void;
}) {
  const gt = useGT();
  const resolve = useMessages();
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const candidatesQuery = useEnvironmentQuery(
    open
      ? issueEnvironment.candidates({ environmentId: target.environmentId, input: target.input })
      : null,
    resolve,
  );
  const debouncedQuery = useDebouncedValue(query.trim(), 250);
  const searchable = candidatesQuery.data?.assigneeSearch === true;
  const hostQuery = searchable && debouncedQuery.length > 0 ? debouncedQuery : null;
  const search = useEnvironmentQuery(
    open && hostQuery !== null
      ? issueEnvironment.candidates({
          environmentId: target.environmentId,
          input: { ...target.input, query: hostQuery },
        })
      : null,
    resolve,
  );
  const view = issueAssigneeSearchView({
    loaded: candidatesQuery.data?.assignees ?? [],
    searchable,
    query,
    debouncedQuery,
    search,
  });
  return (
    <PullRequestCandidatePicker
      icon={<UserPlusIcon className="size-3.5" />}
      label={gt("Change assignees")}
      allowed={!disabled}
      disabledReason={gt("Wait until the issue is filed.")}
      open={open}
      onOpenChange={setOpen}
      query={query}
      onQueryChange={setQuery}
      searchLabel={gt("Search people")}
      isPending={(candidatesQuery.isPending && candidatesQuery.data === null) || view.pending}
      error={candidatesQuery.data === null ? candidatesQuery.error : view.error}
      candidates={view.candidates}
      emptyLabel={gt("Nobody can be assigned here.")}
      noMatchLabel={gt("Nobody matches that.")}
      errorLabel={gt("The people could not be read.")}
      truncated={candidatesQuery.data?.truncated === true}
      truncatedLabel={gt("More people exist than are listed here.")}
      candidateKey={(candidate) => candidate.id}
      onSelect={(candidate) => onChange(toggled(picked, candidate, (a, b) => a.id === b.id))}
    >
      {(candidate) => (
        <>
          <span className="min-w-0 flex-1 truncate">
            {candidate.login}
            {candidate.name ? (
              <span className="text-muted-foreground"> · {candidate.name}</span>
            ) : null}
          </span>
          {picked.some((person) => person.id === candidate.id) ? (
            <CheckIcon
              aria-label={gt("Assigned", { $context: "person is assigned to the issue" })}
              className="size-3.5 shrink-0"
            />
          ) : null}
        </>
      )}
    </PullRequestCandidatePicker>
  );
}
