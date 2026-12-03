import type { IssueListState } from "@devbench/contracts";
import { msg } from "gt-react";
import { CircleCheckIcon, LayersIcon } from "lucide-react";

import type { PullRequestFilterOption } from "../pullRequest/PullRequestListFilters";
import { IssueGlyph } from "./issuePresentation";

export const ISSUE_STATE_TABS = [
  { value: "open", label: msg("Open", { $context: "issue state" }), Icon: IssueGlyph.issue },
  { value: "closed", label: msg("Closed", { $context: "issue state" }), Icon: CircleCheckIcon },
  { value: "all", label: msg("All", { $context: "issue filter" }), Icon: LayersIcon },
] as const satisfies ReadonlyArray<PullRequestFilterOption<IssueListState>>;
