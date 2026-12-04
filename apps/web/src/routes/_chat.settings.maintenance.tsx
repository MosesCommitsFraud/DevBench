import { createFileRoute } from "@tanstack/react-router";

// Its settings moved to Threads, Providers, Worktrees and About; the settings route redirects old links.
export const Route = createFileRoute("/_chat/settings/maintenance")({});
