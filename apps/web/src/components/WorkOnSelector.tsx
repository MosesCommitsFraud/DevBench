import { Select as SelectPrimitive } from "@base-ui/react/select";
import { AuthOrchestrationOperateScope, type ScopedThreadRef } from "@devbench/contracts";
import { T, useGT } from "gt-react";
import { HardDriveIcon, LaptopIcon, MonitorIcon } from "lucide-react";
import { memo } from "react";

import { type ComposerThreadTarget, useComposerDraftStore } from "../composerDraftStore";
import { cn } from "../lib/utils";
import { useServerConfigs, useThreadShell } from "../state/entities";
import { useEnvironmentScope } from "../state/session";
import { threadEnvironment } from "../state/threads";
import { useAtomCommand } from "../state/use-atom-command";
import { ComposerSelectControl } from "./chat/ComposerControl";
import { useComposerMenuProps } from "./chat/composerEventScope";
import { ThreadDetailsControl } from "./chat/ThreadDetailsControl";
import { THREAD_DETAILS_PANEL_ICON_CLASS } from "./chat/threadDetailsPanelStyles";
import { ComposerContextLabel } from "./ComposerContextLabel";
import { LinuxIcon, WindowsIcon } from "./Icons";
import { commandFailureMessage } from "./machines/useMachines";
import {
  Select,
  SelectGroup,
  SelectGroupLabel,
  SelectItem,
  SelectPopup,
  SelectValue,
} from "./ui/select";
import { SharedTooltipTrigger } from "./ui/shared-tooltip";
import { toastManager } from "./ui/toast";
import { workOnFromValue, workOnOptions, workOnValue } from "./workOn.logic";

const ICONS = {
  local: LaptopIcon,
  machine: HardDriveIcon,
  vm: MonitorIcon,
  windows: WindowsIcon,
  linux: LinuxIcon,
} as const;

/**
 * Where the thread's agent does its work: this computer, a machine from settings, or one of its
 * VMs. It can change at any time and applies from the next message. Hidden without machines.
 */
export const WorkOnSelector = memo(function WorkOnSelector(props: {
  readonly threadRef: ScopedThreadRef;
  /** The unsent thread's draft, or null once the thread exists. */
  readonly draftTarget: ComposerThreadTarget | null;
  readonly displayMode?: "toolbar" | "panel";
}) {
  const gt = useGT();
  const composerFloatingLayerProps = useComposerMenuProps();
  const { environmentId, threadId } = props.threadRef;
  const machines = useServerConfigs().get(environmentId)?.settings.machines ?? [];
  const thread = useThreadShell(props.draftTarget === null ? props.threadRef : null);
  const draftWorkOn = useComposerDraftStore((store) =>
    props.draftTarget === null ? undefined : store.getDraftThread(props.draftTarget)?.workOn,
  );
  const setDraftThreadContext = useComposerDraftStore((store) => store.setDraftThreadContext);
  const setWorkOn = useAtomCommand(threadEnvironment.setWorkOn, { reportFailure: false });
  const canOperate = useEnvironmentScope(environmentId, AuthOrchestrationOperateScope);
  const workOn = (props.draftTarget === null ? thread?.workOn : draftWorkOn) ?? null;
  if (machines.length === 0 && workOn === null) return null;

  const options = workOnOptions(machines, workOn, {
    local: gt("This computer"),
    gone: gt("Removed machine"),
  });
  const value = workOnValue(workOn);
  const selected = options.find((option) => option.value === value);
  const Icon = ICONS[selected?.os ?? selected?.kind ?? "local"];
  const label = gt("Work on");
  const isPanel = props.displayMode === "panel";
  const change = async (next: string | null) => {
    if (next === null || next === value) return;
    const choice = workOnFromValue(next);
    if (props.draftTarget !== null) {
      setDraftThreadContext(props.draftTarget, { workOn: choice });
      return;
    }
    const outcome = await setWorkOn({ environmentId, input: { threadId, workOn: choice } });
    if (outcome._tag === "Failure") {
      toastManager.add({
        type: "error",
        title: gt("Where to work was not changed"),
        description: commandFailureMessage(outcome),
      });
    }
  };
  return (
    <Select
      modal={false}
      value={value}
      items={options.map((option) => ({ value: option.value, label: option.path }))}
      disabled={!canOperate}
      onValueChange={(next) => void change(next)}
    >
      <SharedTooltipTrigger
        render={
          isPanel ? (
            <SelectPrimitive.Trigger
              render={<ThreadDetailsControl part="select" />}
              aria-label={label}
              data-composer-context-control
            />
          ) : (
            <ComposerSelectControl
              size="xs"
              className="min-w-0 max-w-full"
              aria-label={label}
              data-composer-context-control
            />
          )
        }
        label={gt("Work on: {place}", { place: selected?.path ?? "" })}
      >
        <Icon
          className={isPanel ? THREAD_DETAILS_PANEL_ICON_CLASS : "size-3 shrink-0"}
          aria-hidden="true"
        />
        <ComposerContextLabel displayMode={props.displayMode ?? "toolbar"}>
          <SelectValue />
        </ComposerContextLabel>
      </SharedTooltipTrigger>
      <SelectPopup alignItemWithTrigger={false} {...composerFloatingLayerProps}>
        <SelectGroup>
          <SelectGroupLabel>
            <T>Work on</T>
          </SelectGroupLabel>
          {options.map((option) => {
            const OptionIcon = ICONS[option.os ?? option.kind];
            return (
              <SelectItem
                key={option.value}
                value={option.value}
                disabled={option.blocked !== null}
              >
                <span
                  className={cn(
                    "inline-flex items-center gap-1.5",
                    option.kind === "vm" && "relative pl-5",
                  )}
                >
                  {/* An elbow up to the machine's icon: the VM runs on the machine above. */}
                  {option.kind === "vm" ? (
                    <span
                      aria-hidden="true"
                      className={cn(
                        "absolute bottom-1/2 left-1.5 w-3 rounded-bl-md border-b border-l border-muted-foreground/60",
                        option.firstVm ? "h-4" : "h-8",
                      )}
                    />
                  ) : null}
                  <OptionIcon className="size-3" aria-hidden="true" />
                  {option.label}
                  {option.blocked === null ? null : (
                    <span className="text-muted-foreground">
                      {option.blocked === "agents"
                        ? gt("agents may not run commands")
                        : gt("no guest access")}
                    </span>
                  )}
                </span>
              </SelectItem>
            );
          })}
        </SelectGroup>
      </SelectPopup>
    </Select>
  );
});
