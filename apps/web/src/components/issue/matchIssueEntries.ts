import type { IssueListEntry } from "@devbench/contracts";

/**
 * Issues whose key or title holds every word of the query, an exact key first and otherwise in
 * the order given. A tracker's own search may match words only the body has; those are left out.
 */
export function matchIssueEntries<
  Entry extends Pick<IssueListEntry, "key" | "displayKey" | "title">,
>(entries: ReadonlyArray<Entry>, query: string, limit: number): ReadonlyArray<Entry> {
  const needle = query.trim().toLowerCase().replace(/^#/u, "");
  const words = needle.split(/\s+/u).filter(Boolean);
  const isExact = (entry: Entry) => entry.key.toLowerCase() === needle;
  const matches = entries.filter((entry) => {
    const text = `${entry.displayKey} ${entry.title}`.toLowerCase();
    return words.every((word) => text.includes(word));
  });
  return [...matches.filter(isExact), ...matches.filter((entry) => !isExact(entry))].slice(
    0,
    limit,
  );
}
