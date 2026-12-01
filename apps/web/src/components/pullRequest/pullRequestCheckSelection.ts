import { create } from "zustand";

interface PullRequestCheckSelectionState {
  /** The check each change request's Checks tab shows, by the change request's URL. */
  readonly byPullRequest: Readonly<Record<string, string>>;
  readonly select: (pullRequestUrl: string, checkName: string) => void;
}

export function pullRequestCheckSelectionKey(pullRequestUrl: string): string {
  return pullRequestUrl.trim().replace(/\/+$/u, "").toLowerCase();
}

export const usePullRequestCheckSelection = create<PullRequestCheckSelectionState>()((set) => ({
  byPullRequest: {},
  select: (pullRequestUrl, checkName) =>
    set((state) => {
      const key = pullRequestCheckSelectionKey(pullRequestUrl);
      return state.byPullRequest[key] === checkName
        ? state
        : { byPullRequest: { ...state.byPullRequest, [key]: checkName } };
    }),
}));
