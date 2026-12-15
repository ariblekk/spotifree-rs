import { useEffect, useState } from "react";
import type { Track } from "@/lib/api";
import { pb } from "@/lib/pocketbase";
import { Button } from "@/components/ui/button";

const PAGE = 20;

export function useAccount() {
  const [record, setRecord] = useState(() => pb.authStore.record);
  const [favorites, setFavorites] = useState<Favorite[]>([]);
  const [offset, setOffset] = useState(0);
  const [hasMore, setHasMore] = useState(false);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");

  // PocketBase keeps the session in memory + a cookie; mirror it into React.
  useEffect(() => pb.authStore.onChange((_token, model) => setRecord(model)), []);

  async function run(action: () => Promise<void>) {
    setBusy(true); setMessage("");
    try { await action(); }
    catch (error) { setMessage(error instanceof Error ? error.message : "Request failed"); }
    finally { setBusy(false); }
  }

  async function page(nextOffset = 0) {
    if (!pb.authStore.isValid) return;
    const result = await pb.collection("saved_tracks").getList<Favorite>(nextOffset / PAGE + 1, PAGE, {
      filter: `user = "${pb.authStore.record?.id}"`,
      sort: "-created",
    });
    setFavorites(result.items); setOffset(nextOffset); setHasMore(result.items.length === PAGE);
  }

  useEffect(() => { void page(0).catch(() => {}); }, [record?.id]);

  return {
    token: pb.authStore.token, username: record?.username ?? "",
    favorites, busy, message, offset, hasMore,
    login: (name: string, password: string, register: boolean) => run(async () => {
      if (register) {
        await pb.collection("users").create({ username: name, password, passwordConfirm: password, name });
      }
      await pb.collection("users").authWithPassword(name, password);
      await page(0);
    }),
    logout: () => run(async () => {
      pb.authStore.clear(); setFavorites([]); setHasMore(false);
    }),
    save: (track: Track) => run(async () => {
      await pb.collection("saved_tracks").create({ user: pb.authStore.record?.id, item_id: track.id, track });
      await page(0);
    }),
    remove: (id: string) => run(async () => {
      const existing = await pb.collection("saved_tracks").getFirstListItem(`user = "${pb.authStore.record?.id}" && item_id = "${id}"`);
      await pb.collection("saved_tracks").delete(existing.id);
      await page(offset);
    }),
    page: (nextOffset: number) => run(() => page(nextOffset)),
  };
}

/// A saved row: the Spotify snapshot plus PocketBase's own system fields.
export interface Favorite {
  id: string;
  user: string;
  item_id: string;
  track: Track;
  created: string;
}

type Account = ReturnType<typeof useAccount>;

export default function AccountPanel({ account }: { account: Account }) {
  const [register, setRegister] = useState(false);
  return (
    <section aria-labelledby="account-title" className="my-5 flex flex-col gap-3">
      <h2 id="account-title" className="font-bold">Account</h2>
      {account.token ? <>
        <div className="flex flex-wrap items-center gap-3">
          <span>Signed in as {account.username}</span>
          <Button variant="outline" size="sm" disabled={account.busy} onClick={() => void account.logout()}>Log out</Button>
        </div>
        <h3 className="font-bold">Favorite tracks</h3>
        {!account.favorites.length && <p>No saved tracks.</p>}
        <ul className="flex flex-col gap-2">
          {account.favorites.map(({ id, track }) => <li key={id} className="flex items-center justify-between gap-3">
            <a href={`/detail?type=track&id=${encodeURIComponent(track.id)}`}>{track.name} — {track.artists.join(", ")}</a>
            <Button variant="outline" size="sm" disabled={account.busy} aria-label={`Remove ${track.name} from favorites`} onClick={() => void account.remove(track.id)}>Remove</Button>
          </li>)}
        </ul>
        <div className="flex gap-2">
          <Button variant="outline" size="sm" disabled={account.busy || account.offset === 0} onClick={() => void account.page(account.offset - PAGE)}>Previous</Button>
          <Button variant="outline" size="sm" disabled={account.busy || !account.hasMore} onClick={() => void account.page(account.offset + PAGE)}>Next</Button>
        </div>
      </> : <form onSubmit={(event) => {
        event.preventDefault();
        const form = event.currentTarget;
        const data = new FormData(form);
        void account.login(String(data.get("username")), String(data.get("password")), register);
        form.reset();
      }}>
        <fieldset disabled={account.busy} className="flex flex-wrap items-end gap-3">
          <legend className="mb-2 text-sm text-muted-foreground">Separate from Spotify. Stored in PocketBase.</legend>
          <label className="flex flex-col gap-1">Username
            <input name="username" autoComplete="username" required minLength={3} maxLength={32} pattern="[A-Za-z0-9_]+" className="rounded border bg-background px-3 py-2" />
          </label>
          <label className="flex flex-col gap-1">Password
            <input name="password" type="password" autoComplete={register ? "new-password" : "current-password"} required minLength={8} maxLength={128} className="rounded border bg-background px-3 py-2" />
          </label>
          <Button type="submit">{register ? "Register and log in" : "Log in"}</Button>
          <Button type="button" variant="outline" onClick={() => setRegister(!register)}>{register ? "Use existing account" : "Create account"}</Button>
        </fieldset>
      </form>}
      <p role="status" aria-live="polite">{account.busy ? "Saving…" : account.message}</p>
    </section>
  );
}
