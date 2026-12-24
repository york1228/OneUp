import type { Progress } from "./api";

type Sample = {
  bytes: number;
  at: number;
  lastChange: number;
  latest: number;
  rate?: number;
};
export class DownloadRates {
  private tasks = new Map<string, Sample>();
  observe(event: Progress, now: number) {
    const { id, stage, downloaded_bytes: bytes } = event;
    if (stage !== "Downloading" || bytes == null) {
      this.tasks.delete(id);
      return;
    }
    const task = this.tasks.get(id);
    if (!task || bytes < task.latest) {
      this.tasks.set(id, { bytes, latest: bytes, at: now, lastChange: now });
      return;
    }
    if (bytes > task.latest) {
      task.latest = bytes;
      task.lastChange = now;
    }
  }
  sample(now: number) {
    const rates: Record<string, string> = {};
    for (const [id, t] of this.tasks) {
      const elapsed = now - t.at;
      if (now - t.lastChange >= 2000) {
        t.rate = 0;
        t.at = now;
        t.bytes = t.latest;
      } else if (elapsed >= 500 && t.latest > t.bytes) {
        const instant = ((t.latest - t.bytes) * 1000) / elapsed;
        // Time-weighted smoothing also handles delayed WebView timers.
        const weight = 1 - Math.exp(-elapsed / 1000);
        t.rate = t.rate ? t.rate + (instant - t.rate) * weight : instant;
        t.bytes = t.latest;
        t.at = now;
      }
      if (t.rate != null) rates[id] = formatRate(t.rate);
    }
    return rates;
  }
}
export function formatRate(rate: number) {
  return rate >= 1e6
    ? (rate / 1e6).toFixed(1) + " MB/s"
    : Math.min(999, Math.round(rate / 1000)) + " KB/s";
}
