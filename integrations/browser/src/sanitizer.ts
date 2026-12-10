export interface SanitizedTabObservation {
  type: "browser_context_event";
  browser_family: "chrome" | "edge";
  profile_id: string;
  window_focused: boolean;
  incognito: boolean;
  url?: string;
  approved_context?: string;
  media_playing: boolean;
  progress_observed: boolean;
  page_visible: boolean;
  timestamp_utc_ms: number;
}

/**
 * Strips credentials, paths (except approved YouTube/GitHub prefixes), queries
 * (except YouTube `v`), and fragments before anything is spooled or sent.
 */
export function sanitizeTabUrl(rawUrl: string | undefined, incognito: boolean): string | undefined {
  if (incognito || !rawUrl) {
    return undefined;
  }
  try {
    const u = new URL(rawUrl);
    if (u.protocol !== "http:" && u.protocol !== "https:") {
      return undefined;
    }
    const host = u.hostname.toLowerCase();
    // Strip username/password and fragments unconditionally.
    if (host === "youtube.com" || host.endsWith(".youtube.com")) {
      if (u.pathname.startsWith("/shorts/")) {
        return `${u.protocol}//${host}/shorts/`;
      }
      if (u.pathname === "/watch") {
        const v = u.searchParams.get("v");
        return v ? `${u.protocol}//${host}/watch?v=${encodeURIComponent(v)}` : `${u.protocol}//${host}/watch`;
      }
      return `${u.protocol}//${host}/`;
    }
    if (host === "github.com") {
      const parts = u.pathname.split("/").filter(Boolean).slice(0, 2);
      return parts.length >= 2 ? `${u.protocol}//${host}/${parts[0]}/${parts[1]}` : `${u.protocol}//${host}/`;
    }
    return `${u.protocol}//${host}/`;
  } catch {
    return undefined;
  }
}
