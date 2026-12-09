import type { IssueListState } from "@devbench/contracts";
import { msg } from "gt-react";
import { CircleCheckIcon, LayersIcon } from "lucide-react";

import type { Unresolved } from "~/i18n/messages";
import type { PullRequestFilterOption } from "../pullRequest/PullRequestListFilters";
import { IssueGlyph } from "./issuePresentation";

export const ISSUE_STATE_TABS = [
  { value: "open", label: msg({ context: "issue state" })`Open`, Icon: IssueGlyph.issue },
  { value: "closed", label: msg({ context: "issue state" })`Closed`, Icon: CircleCheckIcon },
  { value: "all", label: msg({ context: "issue filter" })`All`, Icon: LayersIcon },
] as const satisfies ReadonlyArray<Unresolved<PullRequestFilterOption<IssueListState>>>;
