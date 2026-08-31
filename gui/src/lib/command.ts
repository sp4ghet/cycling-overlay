import type { SessionState } from "./types";
import { formatTimeSpec } from "./time";

/** Characters that never need quoting in cmd/PowerShell/bash. `#`, `?`, `&`
 *  and spaces are deliberately absent: `#` starts a comment, `?`/`&` are
 *  shell-significant, and Strava URLs may carry a query string. */
const PLAIN = /^[A-Za-z0-9_\-.:/\\=+,@%]+$/;

/** Quote a single argument for pasting into a terminal. */
export function shellQuote(s: string): string {
  if (s !== "" && PLAIN.test(s)) return s;
  return `"${s.replace(/"/g, '\\"')}"`;
}

/**
 * The `cycling-overlay render …` line equivalent to what the GUI would run,
 * minus `--progress-json` (that flag is for the GUI's own progress parser).
 * Mirrors `cli_args` in `gui/src-tauri/src/export.rs`.
 */
export function buildCommand(s: SessionState, cliPath: string | null): string {
  const path = (p: string | null, placeholder: string) => (p ? shellQuote(p) : placeholder);
  const parts: string[] = [
    shellQuote(cliPath ?? "cycling-overlay"),
    "render",
    "-i",
    path(s.input_path, "<input>"),
    "-l",
    path(s.layout_path, "<layout>"),
    "-o",
    path(s.output_path, "<output>"),
    "--codec",
    shellQuote(s.codec),
    "--crf",
    String(s.quality),
    "--qscale",
    String(s.quality),
    "--chromakey",
    shellQuote(s.chromakey),
    "--from",
    formatTimeSpec(s.from_seconds),
  ];
  if (s.to_seconds != null) parts.push("--to", formatTimeSpec(s.to_seconds));
  for (const lap of s.laps) parts.push("--lap", shellQuote(lap));
  return parts.join(" ");
}
