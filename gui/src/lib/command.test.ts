import { describe, it, expect } from "vitest";
import { buildCommand, shellQuote } from "./command";
import type { SessionState } from "./types";

const base: SessionState = {
  input_path: "ride.fit",
  layout_path: "layout.json",
  output_path: "out.mov",
  codec: "prores4444",
  quality: 20,
  chromakey: "#00ff00",
  from_seconds: 0,
  to_seconds: 10,
  cli_path_override: null,
  ffmpeg_path_override: null,
  sync_clip_path: null,
  clock_offset_seconds: 0,
  laps: [],
};

describe("shellQuote", () => {
  it("leaves plain tokens alone", () => {
    expect(shellQuote("ride.fit")).toBe("ride.fit");
    expect(shellQuote("0:42:00-1:05:30")).toBe("0:42:00-1:05:30");
  });

  it("quotes spaces, empty strings and shell-significant characters", () => {
    expect(shellQuote("C:\\My Rides\\ride.fit")).toBe('"C:\\My Rides\\ride.fit"');
    expect(shellQuote("")).toBe('""');
    expect(shellQuote("#00ff00")).toBe('"#00ff00"');
    expect(shellQuote("https://www.strava.com/a?b=1&c=2")).toBe(
      '"https://www.strava.com/a?b=1&c=2"',
    );
  });

  it("escapes embedded double quotes", () => {
    expect(shellQuote('say "hi"')).toBe('"say \\"hi\\""');
  });
});

describe("buildCommand", () => {
  it("mirrors the CLI argument order without --progress-json", () => {
    expect(buildCommand(base, null)).toBe(
      'cycling-overlay render -i ride.fit -l layout.json -o out.mov --codec prores4444 --crf 20 --qscale 20 --chromakey "#00ff00" --from 00:00:00 --to 00:00:10',
    );
  });

  it("uses the CLI override path, quoted when needed", () => {
    expect(buildCommand(base, "C:\\Tools\\cycling-overlay.exe")).toMatch(
      /^C:\\Tools\\cycling-overlay\.exe render /,
    );
    expect(buildCommand(base, "C:\\My Tools\\cycling-overlay.exe")).toMatch(
      /^"C:\\My Tools\\cycling-overlay\.exe" render /,
    );
  });

  it("emits one --lap per spec, after --to", () => {
    const url = "https://www.strava.com/activities/19962603684/analysis/11727/17151";
    const cmd = buildCommand({ ...base, laps: ["0-5", url] }, null);
    expect(cmd).toContain(`--to 00:00:10 --lap 0-5 --lap ${url}`);
    expect(cmd.endsWith(url)).toBe(true);
  });

  it("shows placeholders for unset paths and omits --to when unknown", () => {
    const cmd = buildCommand(
      { ...base, input_path: null, layout_path: null, output_path: null, to_seconds: null },
      null,
    );
    expect(cmd).toContain("-i <input> -l <layout> -o <output>");
    expect(cmd).not.toContain("--to");
    expect(cmd.endsWith("--from 00:00:00")).toBe(true);
  });

  it("quotes paths with spaces", () => {
    const cmd = buildCommand({ ...base, input_path: "C:\\My Rides\\ride.fit" }, null);
    expect(cmd).toContain('-i "C:\\My Rides\\ride.fit" -l');
  });
});
