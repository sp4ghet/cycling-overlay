import { setLaps } from "./tauri";
import { lapInfos, lapsError } from "./stores";
import type { LapInfo } from "./types";

/** Short source label for a lap row: `strava 11727–17151`, `time`, `from file`. */
export function lapLabel(info: LapInfo): string {
  switch (info.kind) {
    case "strava": {
      const m = info.spec.match(/\/analysis\/(\d+)\/(\d+)/);
      return m ? `strava ${m[1]}–${m[2]}` : `strava ${info.spec}`;
    }
    case "time":
      return "time";
    default:
      return "from file";
  }
}

/**
 * Push `specs` to the backend (which resolves them against the loaded
 * activity and applies them for the preview), and mirror the result into
 * the `lapInfos` / `lapsError` stores. Returns true on success. On failure
 * the backend keeps its previous laps, so the caller should not commit
 * `specs` to the session.
 */
export async function syncLaps(specs: string[]): Promise<boolean> {
  try {
    const infos = await setLaps(specs);
    lapInfos.set(infos);
    lapsError.set(null);
    return true;
  } catch (e) {
    lapsError.set(String(e));
    return false;
  }
}
