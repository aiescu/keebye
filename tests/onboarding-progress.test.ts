import { describe, expect, it } from "vitest";
import { createRateMeter, formatBytesPair, formatEta, formatSpeed } from "../src/onboarding-progress";

const MB = 1_000_000;

describe("download progress maths", () => {
  it("formats bytes as 'x MB of y MB'", () => {
    expect(formatBytesPair(123 * MB, 640 * MB)).toBe("123 MB of 640 MB");
    expect(formatBytesPair(0, 640 * MB)).toBe("0 MB of 640 MB");
    expect(formatBytesPair(123.6 * MB, 640 * MB)).toBe("124 MB of 640 MB");
  });

  it("switches to GB with one decimal above 1000 MB", () => {
    expect(formatBytesPair(850 * MB, 1_280 * MB)).toBe("850 MB of 1.3 GB");
    expect(formatBytesPair(1_200 * MB, 2_400 * MB)).toBe("1.2 GB of 2.4 GB");
  });

  it("omits the total when it is unknown", () => {
    expect(formatBytesPair(42 * MB, 0)).toBe("42 MB");
  });

  it("formats speed in MB/s with one decimal", () => {
    expect(formatSpeed(4.25 * MB)).toBe("4.3 MB/s");
    expect(formatSpeed(12.04 * MB)).toBe("12 MB/s");
    expect(formatSpeed(null)).toBe("");
  });

  it("formats time left in plain words", () => {
    expect(formatEta(12.2)).toBe("13 s left");
    expect(formatEta(61)).toBe("2 min left");
    expect(formatEta(3600 + 5 * 60)).toBe("1 h 5 min left");
    expect(formatEta(null)).toBe("");
    expect(formatEta(0)).toBe("Almost done");
  });

  it("measures speed from byte samples over time", () => {
    const meter = createRateMeter();
    meter.sample(0, 0);
    meter.sample(10 * MB, 1000);
    expect(meter.speed()).toBeCloseTo(10 * MB, -3);
  });

  it("smooths a sudden spike instead of jumping to it", () => {
    const meter = createRateMeter();
    meter.sample(0, 0);
    for (let t = 1; t <= 5; t++) meter.sample(t * 10 * MB, t * 1000);
    meter.sample(50 * MB + 100 * MB, 6000); // one second at 100 MB/s
    const speed = meter.speed()!;
    expect(speed).toBeGreaterThan(10 * MB);
    expect(speed).toBeLessThan(50 * MB);
  });

  it("ignores samples closer than 250 ms but keeps their bytes", () => {
    const meter = createRateMeter();
    meter.sample(0, 0);
    meter.sample(1 * MB, 100);
    expect(meter.speed()).toBeNull();
    meter.sample(5 * MB, 500);
    expect(meter.speed()).toBeCloseTo(10 * MB, -3);
  });

  it("computes time left from the smoothed speed", () => {
    const meter = createRateMeter();
    meter.sample(0, 0);
    meter.sample(100 * MB, 10_000);
    expect(meter.secondsLeft(100 * MB, 640 * MB)).toBeCloseTo(54, 0);
    expect(createRateMeter().secondsLeft(0, 640 * MB)).toBeNull();
  });

  it("resets when bytes go backwards (a retried download)", () => {
    const meter = createRateMeter();
    meter.sample(0, 0);
    meter.sample(100 * MB, 1000);
    meter.sample(0, 2000);
    expect(meter.speed()).toBeNull();
  });
});
