/** How much is used, 0 to 100, or null when either figure is missing. */
export function usedPercent(total: number | undefined, free: number | undefined): number | null {
  if (total === undefined || free === undefined || total <= 0) return null;
  return Math.min(100, Math.max(0, ((total - free) / total) * 100));
}

export function resourceTone(percent: number): "normal" | "warning" | "error" {
  return percent >= 95 ? "error" : percent >= 85 ? "warning" : "normal";
}
