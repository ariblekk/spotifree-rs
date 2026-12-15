/// PocketBase is the account backend: auth, saved library, history, playback
/// handoff and avatar uploads. The Rust API only serves public catalogue data.
import PocketBase from "pocketbase";

/// Public PocketBase origin. An empty value keeps `baseUrl` relative, so a
/// deploy must set `PUBLIC_POCKETBASE_URL`; `astro dev` falls back to the local
/// PocketBase so the account panel works without extra setup.
export const POCKETBASE_URL = (
  import.meta.env.PUBLIC_POCKETBASE_URL ??
  (import.meta.env.DEV ? "http://127.0.0.1:8090" : "")
)
  .trim()
  .replace(/\/+$/, "");

export const pb = new PocketBase(POCKETBASE_URL || undefined);
// The account panel refetches deliberately; auto-cancel would abort a list call
// when the next keystroke-triggered request starts.
pb.autoCancellation(false);

// SDK LocalAuthStore persists user sessions in localStorage and syncs tabs.
// User tokens are script-readable (SPA trade-off); never store superuser tokens here.
