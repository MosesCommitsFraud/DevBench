import { createFileRoute } from "@tanstack/react-router";

import { settledSearchFromUrl } from "../components/settled/settledThreads.logic";
import { SettledThreadsPage } from "../components/settled/SettledThreadsPage";

export const Route = createFileRoute("/_chat/settled")({
  validateSearch: settledSearchFromUrl,
  component: SettledThreadsPage,
});
