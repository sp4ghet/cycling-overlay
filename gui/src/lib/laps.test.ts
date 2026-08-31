import { describe, it, expect } from "vitest";
import { lapLabel } from "./laps";
import type { LapInfo } from "./types";

const info = (kind: LapInfo["kind"], spec: string): LapInfo => ({
  spec,
  kind,
  start_seconds: 15516,
  end_seconds: 24682,
});

describe("lapLabel", () => {
  it("names strava laps by their row indices", () => {
    expect(
      lapLabel(
        info("strava", "https://www.strava.com/activities/19962603684/analysis/11727/17151"),
      ),
    ).toBe("strava 11727–17151");
  });

  it("falls back to the spec when the URL is unexpected", () => {
    expect(lapLabel(info("strava", "weird"))).toBe("strava weird");
  });

  it("labels time and file laps plainly", () => {
    expect(lapLabel(info("time", "0:42:00-1:05:30"))).toBe("time");
    expect(lapLabel(info("file", ""))).toBe("from file");
  });
});
