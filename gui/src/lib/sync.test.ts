import { describe, it, expect } from "vitest";
import { activityTimeFor, formatOffsetArg, inRange, stepOffset } from "./sync";

const A0 = "2026-08-29T21:20:53.000Z"; // activity start
const C0 = "2026-08-29T21:22:05.000Z"; // clip creation_time (+72 s)

describe("activityTimeFor", () => {
  it("maps clip time onto the activity timeline", () => {
    expect(activityTimeFor(C0, 0, 0, A0)).toBe(72);
    expect(activityTimeFor(C0, 10, 0, A0)).toBe(82);
  });
  it("applies the clock offset (negative = camera fast)", () => {
    expect(activityTimeFor(C0, 10, -1.5, A0)).toBe(80.5);
  });
  it("handles clips that start before the activity (negative result)", () => {
    expect(activityTimeFor("2026-08-29T21:20:00.000Z", 3, 0, A0)).toBe(-50);
  });
  it("handles clips on the next UTC day", () => {
    expect(activityTimeFor("2026-08-30T00:00:00.000Z", 0, 0, A0)).toBe(9547);
  });
  it("accepts the +00:00 offset form too", () => {
    expect(activityTimeFor("2026-08-29T21:22:05+00:00", 0, 0, A0)).toBe(72);
  });
  it("returns NaN for unparseable timestamps", () => {
    expect(activityTimeFor("nope", 0, 0, A0)).toBeNaN();
  });
});

describe("inRange", () => {
  it("is inclusive of 0 and exclusive of duration", () => {
    expect(inRange(0, 100)).toBe(true);
    expect(inRange(99.9, 100)).toBe(true);
    expect(inRange(100, 100)).toBe(false);
    expect(inRange(-0.1, 100)).toBe(false);
    expect(inRange(NaN, 100)).toBe(false);
  });
});

describe("formatOffsetArg", () => {
  it("renders the CLI flag with a compact number", () => {
    expect(formatOffsetArg(0)).toBe("--clock-offset 0");
    expect(formatOffsetArg(-1.5)).toBe("--clock-offset -1.5");
    expect(formatOffsetArg(2)).toBe("--clock-offset 2");
    expect(formatOffsetArg(0.1 + 0.2)).toBe("--clock-offset 0.3");
  });
});

describe("stepOffset", () => {
  it("adds the step and rounds away float noise", () => {
    expect(stepOffset(0, 0.1)).toBe(0.1);
    expect(stepOffset(0.1, 0.1)).toBe(0.2);
    expect(stepOffset(0.3, -0.1)).toBe(0.2);
    expect(stepOffset(-1.5, 10)).toBe(8.5);
  });
});
