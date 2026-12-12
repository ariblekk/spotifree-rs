import { useState } from "react";
import type { Track } from "@/lib/api";
import { apiUrl } from "@/lib/api";
import { Button } from "@/components/ui/button";

interface Favorite { track: Track; added_at: number }

export function useAccount() {
  // ponytail: memory-only session; add a same-origin HttpOnly cookie flow for persistent login.
  const [token, setToken] = useState("");
  const [username, setUsername] = useState("");
  const [favorites, setFavorites] = useState<Favorite[]>([]);
  const [offset, setOffset] = useState(0);
  const [hasMore, setHasMore] = useState(false);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");

  async function request<T>(path: string, method: string, bearer: string, body?: unknown): Promise<T> {
    const response = await fetch(apiUrl(path), {
      method, cache: "no-store",
      headers: {
        ...(bearer ? { Authorization: `Bearer ${bearer}` } : {}),
        ...(body ? { "Content-Type": "application/json" } : {}),
      },
      ...(body ? { body: JSON.stringify(body) } : {}),
    });
    const data = await response.json();
    if (!response.ok) {
      if (response.status === 401 && bearer) {
        setToken(""); setFavorites([]); setUsername(""); setHasMore(false);
      }
      throw new Error(data.error || `HTTP ${response.status}`);
    }
    return data as T;
  }

  async function page(bearer: string, nextOffset = 0) {
    const data = await request<{ items: Favorite[] }>(`/v1/me/tracks?limit=20&offset=${nextOffset}`, "GET", bearer);
    setFavorites(data.items); setOffset(nextOffset); setHasMore(data.items.length === 20);
  }

  async function run(action: () => Promise<void>) {
    setBusy(true); setMessage("");
    try { await action(); }
    catch (error) { setMessage(error instanceof Error ? error.message : "Request failed"); }
    finally { setBusy(false); }
  }

  return {
    token, username, favorites, busy, message, offset, hasMore,
    login: (name: string, password: string, register: boolean) => run(async () => {
      if (register) await request("/v1/auth/register", "POST", "", { username: name, password });
      const session = await request<{ token: string }>("/v1/auth/login", "POST", "", {
        username: name, password, device_name: "Web browser",
      });
      setToken(session.token); setUsername(name);
      await page(session.token);
    }),
    logout: () => run(async () => {
      await request("/v1/auth/logout", "POST", token);
      setToken(""); setUsername(""); setFavorites([]); setHasMore(false);
    }),
    save: (track: Track) => run(async () => {
      await request("/v1/me/tracks", "PUT", token, { track });
      await page(token);
    }),
    remove: (id: string) => run(async () => {
      await request("/v1/me/tracks", "DELETE", token, { id });
      await page(token);
    }),
    page: (nextOffset: number) => run(() => page(token, nextOffset)),
  };
}

type Account = ReturnType<typeof useAccount>;

export default function AccountPanel({ account }: { account: Account }) {
  const [register, setRegister] = useState(false);
  return (
    <section aria-labelledby="account-title" className="my-5 flex flex-col gap-3">
      <h2 id="account-title" className="font-bold">Local account</h2>
      {account.token ? <>
        <div className="flex flex-wrap items-center gap-3">
          <span>Signed in as {account.username}</span>
          <Button variant="outline" size="sm" disabled={account.busy} onClick={() => void account.logout()}>Log out</Button>
        </div>
        <h3 className="font-bold">Favorite tracks</h3>
        {!account.favorites.length && <p>No saved tracks.</p>}
        <ul className="flex flex-col gap-2">
          {account.favorites.map(({ track }) => <li key={track.id} className="flex items-center justify-between gap-3">
            <a href={`/detail?type=track&id=${encodeURIComponent(track.id)}`}>{track.name} — {track.artists.join(", ")}</a>
            <Button variant="outline" size="sm" disabled={account.busy} aria-label={`Remove ${track.name} from favorites`} onClick={() => void account.remove(track.id)}>Remove</Button>
          </li>)}
        </ul>
        <div className="flex gap-2">
          <Button variant="outline" size="sm" disabled={account.busy || account.offset === 0} onClick={() => void account.page(account.offset - 20)}>Previous</Button>
          <Button variant="outline" size="sm" disabled={account.busy || !account.hasMore} onClick={() => void account.page(account.offset + 20)}>Next</Button>
        </div>
      </> : <form onSubmit={(event) => {
        event.preventDefault();
        const form = event.currentTarget;
        const data = new FormData(form);
        void account.login(String(data.get("username")), String(data.get("password")), register);
        form.reset();
      }}>
        <fieldset disabled={account.busy} className="flex flex-wrap items-end gap-3">
          <legend className="mb-2 text-sm text-muted-foreground">Separate from Spotify. Session ends on reload.</legend>
          <label className="flex flex-col gap-1">Username
            <input name="username" autoComplete="username" required minLength={3} maxLength={32} pattern="[A-Za-z0-9_]+" className="rounded border bg-background px-3 py-2" />
          </label>
          <label className="flex flex-col gap-1">Password
            <input name="password" type="password" autoComplete={register ? "new-password" : "current-password"} required minLength={12} maxLength={128} className="rounded border bg-background px-3 py-2" />
          </label>
          <Button type="submit">{register ? "Register and log in" : "Log in"}</Button>
          <Button type="button" variant="outline" onClick={() => setRegister(!register)}>{register ? "Use existing account" : "Create account"}</Button>
        </fieldset>
      </form>}
      <p role="status" aria-live="polite">{account.busy ? "Saving…" : account.message}</p>
    </section>
  );
}
