// Download progress maths for onboarding: "123 MB of 640 MB", the current speed
// and the time left. Speed is an exponential moving average of per-interval
// rates, so one fast or slow chunk does not make the numbers jump.

const MB = 1_000_000;
const GB = 1_000_000_000;
/** Weight of the newest interval in the moving average. */
const ALPHA = 0.3;
/** Shorter intervals are folded into the next one: their rate is noise. */
const MIN_INTERVAL_MS = 250;

export function formatBytes(bytes: number, gbDigits = 1): string {
  return bytes >= GB ? `${(bytes / GB).toFixed(gbDigits)} GB` : `${Math.round(bytes / MB)} MB`;
}

export function formatBytesPair(bytes: number, total: number, gbDigits = 1): string {
  return total > 0 ? `${formatBytes(bytes, gbDigits)} of ${formatBytes(total, gbDigits)}` : formatBytes(bytes, gbDigits);
}

export function formatSpeed(bytesPerSecond: number | null): string {
  if (bytesPerSecond === null || !Number.isFinite(bytesPerSecond)) return "";
  return `${(bytesPerSecond / MB).toFixed(1).replace(/\.0$/, "")} MB/s`;
}

export function formatEta(seconds: number | null): string {
  if (seconds === null || !Number.isFinite(seconds)) return "";
  if (seconds < 1) return "Almost done";
  if (seconds < 60) return `${Math.ceil(seconds)} s left`;
  const minutes = Math.ceil(seconds / 60);
  if (minutes < 60) return `${minutes} min left`;
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  return rest ? `${hours} h ${rest} min left` : `${hours} h left`;
}

export interface RateMeter {
  /** Record the bytes downloaded so far at time `now` (ms). */
  sample(bytes: number, now: number): void;
  /** Smoothed bytes per second, or null before the first full interval. */
  speed(): number | null;
  secondsLeft(bytes: number, total: number): number | null;
}

export function createRateMeter(): RateMeter {
  let last: { bytes: number; at: number } | null = null;
  let ema: number | null = null;
  return {
    sample(bytes, now) {
      if (!last || bytes < last.bytes) { last = { bytes, at: now }; ema = null; return; }
      const elapsed = now - last.at;
      if (elapsed < MIN_INTERVAL_MS) return;
      const rate = ((bytes - last.bytes) * 1000) / elapsed;
      ema = ema === null ? rate : ALPHA * rate + (1 - ALPHA) * ema;
      last = { bytes, at: now };
    },
    speed: () => ema,
    secondsLeft(bytes, total) {
      if (ema === null || ema <= 0 || total <= 0) return null;
      return Math.max(0, total - bytes) / ema;
    },
  };
}
