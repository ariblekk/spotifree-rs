import { useEffect, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { Card, CardHeader, CardTitle, CardDescription, CardContent, CardFooter } from "@/components/ui/card";
import { Alert, AlertTitle, AlertDescription } from "@/components/ui/alert";
import { ArrowLeft, ArrowUpRight, AudioLines, Check, ChevronDown, FileMusic, Library, LoaderCircle, LockKeyhole, Pencil, Save, ShieldCheck, Trash2, Upload } from "lucide-react";
import AdminSidebar from "@/components/admin/AdminSidebar";
import type { AdminView } from "@/components/admin/AdminSidebar";
import AdminSiteHeader from "@/components/admin/AdminSiteHeader";
import { apiUrl, detail, duration } from "@/lib/api";
import { normalizeTrack } from "@/lib/normalize";
import type { TrackDetail } from "@/lib/normalize";
import type { SearchResults, Track } from "@/lib/api";

interface Entry { track_id: string; filename: string; text?: string; draft?: boolean }
interface Route { view: AdminView; track: string; edit: boolean }
function readRoute(): Route {
  const [, root, page, id = "", mode] = window.location.pathname.split("/");
  const params = new URLSearchParams(window.location.search);
  const requestedView = root === "admin" && page ? page : params.get("view");
  const view = requestedView === "library" || requestedView === "editor" ? "distribute" : requestedView;
  const track = page ? id : params.get("track") ?? "";
  return { view: view === "distribute" || view === "editor" ? view : "overview",
    track: view === "distribute" && /^[a-zA-Z0-9]{1,128}$/.test(track) ? track : "", edit: page ? mode === "edit" : params.get("edit") === "1" };
}
function lyricsPreview(entry: Entry) {
  if (!/\.lrc$/i.test(entry.filename)) return entry.text ?? "";
  return (entry.text ?? "").replace(/\r\n?/g, "\n").split("\n")
    .filter(line => !/^\s*\[(?:ar|al|ti|au|by|offset|length|re|ve):[^\]]*\]\s*$/i.test(line))
    .map(line => line.replace(/\[\d+:\d{2}(?:[.:]\d+)?\]/g, "").replace(/<\d+:\d{2}(?:[.:]\d+)?>/g, ""))
    .join("\n");
}
const MAX_FILE = 256 * 1024;
const trackLabel = (track: Track) => `${track.name} — ${track.artists.join(", ")} · ${track.album ?? "Unknown album"} · ${duration(track.duration_ms)} · ${track.id}`;

export default function AdminPage() {
  const [csrf, setCsrf] = useState("");
  const [checking, setChecking] = useState(true);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const [items, setItems] = useState<Entry[]>([]);
  const [trackId, setTrackId] = useState("");
  const [selectedTrack, setSelectedTrack] = useState<Track | null>(null);
  const [query, setQuery] = useState("");
  const [results, setResults] = useState<Track[]>([]);
  const [searched, setSearched] = useState(false);
  const [filename, setFilename] = useState("");
  const [text, setText] = useState("");
  const [route, setRoute] = useState<Route>({ view: "overview", track: "", edit: false });
  const view = route.view;
  const [filter, setFilter] = useState("");
  const [opened, setOpened] = useState<Entry | null>(null);
  const [metadata, setMetadata] = useState<Record<string, TrackDetail | null>>({});
  const [limit, setLimit] = useState(20);
  const releaseDialog = useRef<HTMLDialogElement>(null);
  const dirty = route.edit && !!opened && (text !== (opened.text ?? "") || filename !== opened.filename);

  // Admin stays same-origin; credentials never go into browser token storage.
  async function request<T>(path: string, method = "GET", body?: unknown): Promise<T> {
    const response = await fetch(`/admin/api/${path}`, {
      method, credentials: "same-origin", cache: "no-store",
      headers: { "Content-Type": "application/json", "X-Admin-Request": "1", ...(csrf ? { "X-Admin-CSRF": csrf } : {}) },
      ...(body ? { body: JSON.stringify(body) } : {}),
    });
    if (!response.ok) {
      if (response.status === 401) { setCsrf(""); setItems([]); setText(""); setOpened(null); setMetadata({}); }
      const data = await response.json().catch(() => null);
      throw new Error(data?.error ?? `Request failed (${response.status})`);
    }
    return response.status === 204 ? undefined as T : response.json();
  }
  async function refresh() {
    const entries = await request<Entry[]>("lyrics");
    setItems(entries);
    if (opened) setOpened(entries.some(entry => entry.track_id === opened.track_id)
      ? await request<Entry>(`lyrics/${encodeURIComponent(opened.track_id)}`) : null);
  }
  function editEntry(entry: Entry) {
    setTrackId(entry.track_id); setSelectedTrack(null); setQuery(""); setResults([]); setSearched(false);
    setFilename(entry.filename); setText(entry.text ?? ""); navigate("distribute", entry.track_id, true);
  }
  function navigate(view: AdminView, track = "", edit = false, saved = false) {
    if (!saved && dirty && !window.confirm("Discard unsaved lyrics changes?")) return;
    const next = { view, track, edit };
    const path = `/admin${view === "overview" ? "" : `/${view}`}${track ? `/${encodeURIComponent(track)}` : ""}${edit ? "/edit" : ""}`;
    window.history.pushState(null, "", path);
    setRoute(next);
    if (!track) setOpened(null);
  }
  async function openEntry(id: string) { navigate("distribute", id); }
  async function saveLyrics(id: string, name: string) {
    if (!dirty) return;
    if (new TextEncoder().encode(text).length > MAX_FILE) throw new Error("Lyrics must fit within 256 KiB.");
    await request(`drafts/${encodeURIComponent(id)}`, "PUT", { filename: name, text });
    setOpened({ track_id: id, filename: name, text, draft: true });
    setItems(await request<Entry[]>("lyrics"));
    setMessage("Draft saved privately. Publish when ready.");
  }
  async function chooseTrack(track: Track) {
    const existing = items.find(item => item.track_id === track.id);
    if (!existing) await request(`drafts/${encodeURIComponent(track.id)}`, "PUT", { filename: `${track.id}.txt`, text: "" });
    releaseDialog.current?.close();
    setItems(await request<Entry[]>("lyrics"));
    navigate("distribute", track.id, true);
  }
  async function publishLyrics(entry: Entry) {
    if (dirty) throw new Error("Save your draft before publishing.");
    if (!window.confirm("Publish these lyrics on blexsy? Existing published lyrics will be replaced.")) return;
    await request(`lyrics/${encodeURIComponent(entry.track_id)}/publish`, "POST");
    setOpened({ ...entry, draft: false });
    setItems(await request<Entry[]>("lyrics"));
    navigate("distribute", entry.track_id, false, true); setMessage("Lyrics published on blexsy.");
  }
  async function run(action: () => Promise<void>) {
    setBusy(true); setMessage("");
    try { await action(); }
    catch (error) { setMessage(error instanceof Error ? error.message : "Request failed"); }
    finally { setBusy(false); }
  }
  useEffect(() => {
    let active = true;
    void fetch("/admin/api/session", { cache: "no-store", credentials: "same-origin" })
      .then(async response => {
        if (response.status === 401) return;
        if (!response.ok) throw new Error("Admin backend unavailable");
        const session = await response.json();
        if (active) setCsrf(session.csrf);
      })
      .catch(() => { if (active) setMessage("Admin backend unavailable. Check backend and dev proxy."); })
      .finally(() => { if (active) setChecking(false); });
    return () => { active = false; };
  }, []);
  useEffect(() => { if (csrf) void run(refresh); }, [csrf]);
  useEffect(() => {
    if (!csrf || !query.trim() || (selectedTrack && query === trackLabel(selectedTrack))) return;
    const controller = new AbortController();
    const timer = window.setTimeout(() => {
      void fetch(apiUrl(`/v1/search?q=${encodeURIComponent(query.trim())}&type=track&limit=10`), { signal: controller.signal })
        .then(async response => {
          if (!response.ok) throw new Error("Track search failed. Check the Spotifree backend.");
          const data: SearchResults = await response.json();
          if (!controller.signal.aborted) { setResults(data.tracks); setSearched(true); }
        })
        .catch(error => {
          if (!controller.signal.aborted) setMessage(error instanceof Error ? error.message : "Track search failed");
        });
    }, 300);
    return () => { window.clearTimeout(timer); controller.abort(); };
  }, [csrf, query, selectedTrack]);

  const input = "w-full min-w-0 border bg-background px-3 py-2.5 text-sm outline-none transition-colors focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/20 disabled:opacity-50";
  const visibleItems = items.filter(item => `${item.filename} ${item.track_id} ${metadata[item.track_id]?.name ?? ""} ${metadata[item.track_id]?.artists.map(artist => artist.name).join(" ") ?? ""} ${metadata[item.track_id]?.album?.name ?? ""}`.toLowerCase().includes(filter.toLowerCase()));
  useEffect(() => {
    if (!csrf) return;
    const controller = new AbortController();
    // ponytail: metadata loads for visible uploads only; persist it if collections outgrow this paged view.
    const ids = [...new Set([...(view === "distribute" ? visibleItems.slice(0, limit).map(item => item.track_id) : []), ...(opened ? [opened.track_id] : [])])]
      .filter(id => !(id in metadata));
    void (async () => {
      const loaded: Record<string, TrackDetail | null> = {};
      for (let i = 0; i < ids.length && !controller.signal.aborted; i += 4) {
        await Promise.all(ids.slice(i, i + 4).map(async id => {
          try {
            const payload = await detail("track", id, controller.signal);
            loaded[id] = payload.trackUnion ? normalizeTrack(payload.trackUnion) : null;
          } catch { loaded[id] = null; }
        }));
      }
      if (!controller.signal.aborted && ids.length) setMetadata(current => ({ ...current, ...loaded }));
    })();
    return () => controller.abort();
  }, [csrf, items, limit, opened?.track_id, view, filter, metadata]);
  useEffect(() => {
    const initial = readRoute();
    if (/^\/admin\/(library|editor)\/?$/.test(window.location.pathname) || new URLSearchParams(window.location.search).get("view") === "library") {
      window.history.replaceState(null, "", "/admin/distribute");
    }
    setRoute(initial);
  }, []);
  useEffect(() => {
    if (!csrf || !route.track) return;
    let active = true;
    setOpened(null); setBusy(true); setMessage("");
    void request<Entry>(`lyrics/${encodeURIComponent(route.track)}`)
      .then(entry => { if (active) setOpened(entry); })
      .catch(error => { if (active) setMessage(error instanceof Error ? error.message : "Cannot read lyrics"); })
      .finally(() => { if (active) setBusy(false); });
    return () => { active = false; };
  }, [csrf, route.track]);
  useEffect(() => {
    if (route.edit && opened) {
      setTrackId(opened.track_id); setFilename(opened.filename); setText(opened.text ?? "");
    }
  }, [route.edit, opened?.track_id]);
  useEffect(() => {
    const currentUrl = window.location.href;
    const restore = () => {
      if (dirty && !window.confirm("Discard unsaved lyrics changes?")) {
        window.history.replaceState(null, "", currentUrl);
        return;
      }
      setRoute(readRoute());
    };
    const warn = (event: BeforeUnloadEvent) => { event.preventDefault(); };
    window.addEventListener("popstate", restore);
    if (dirty) window.addEventListener("beforeunload", warn);
    return () => {
      window.removeEventListener("popstate", restore);
      window.removeEventListener("beforeunload", warn);
    };
  }, [dirty, route]);
  const openedTrack = opened ? metadata[opened.track_id] : null;
  const syncedCount = items.filter(item => /\.lrc$/i.test(item.filename)).length;
  const notice = <div role="status" aria-live="polite" aria-atomic="true">
    {message && <Alert><AlertTitle>Workspace update</AlertTitle><AlertDescription>{message}</AlertDescription></Alert>}
  </div>;

  if (checking || !csrf) return (
    <main className="grid min-h-svh lg:grid-cols-2">
      <section className="hidden flex-col justify-between border-r bg-card p-12 lg:flex">
        <a href="/" className="flex items-center gap-3 font-bold"><AudioLines className="size-7 text-primary" aria-hidden="true" /> blexsy <span className="font-normal text-muted-foreground">/ Studio</span></a>
        <div className="flex max-w-lg flex-col gap-6">
          <p className="font-mono text-xs uppercase tracking-[0.25em] text-primary">The words behind the music</p>
          <h1 className="text-6xl font-semibold tracking-tight">Every track.<br />Every word.<br /><span className="text-muted-foreground">In the right place.</span></h1>
          <p className="max-w-sm text-muted-foreground">Your private workspace for publishing, syncing and managing the blexsy lyrics collection.</p>
        </div>
        <p className="flex items-center gap-2 text-xs text-muted-foreground"><ShieldCheck className="size-4" aria-hidden="true" /> Private access. No public registration.</p>
      </section>
      <section className="flex items-center justify-center p-6 sm:p-12">
        <div className="flex w-full max-w-sm flex-col gap-6">
          <LockKeyhole className="size-9 text-primary" aria-hidden="true" />
          <div><h2 className="text-3xl font-semibold tracking-tight">Welcome back.</h2><p className="mt-2 text-sm text-muted-foreground">Sign in to blexsy Studio to manage your lyrics.</p></div>
          {notice}
          {checking ? <p role="status" className="flex items-center gap-2"><LoaderCircle className="size-4 motion-safe:animate-spin" aria-hidden="true" /> Checking session…</p> :
            <form onSubmit={event => {
              event.preventDefault();
              const form = event.currentTarget;
              const data = new FormData(form);
              void run(async () => {
                const session = await request<{ csrf: string }>("login", "POST", { email: data.get("email"), password: data.get("password") });
                setCsrf(session.csrf); form.reset();
              });
            }}>
              <fieldset disabled={busy} className="flex flex-col gap-5">
                <legend className="sr-only">Admin login</legend>
                <label className="flex flex-col gap-2 text-sm">Email<input className={input} name="email" type="email" autoComplete="username" maxLength={254} required /></label>
                <label className="flex flex-col gap-2 text-sm">Password<input className={input} name="password" type="password" autoComplete="current-password" maxLength={256} required /></label>
                <Button type="submit">{busy ? "Signing in…" : "Log in"}<ArrowUpRight data-icon="inline-end" /></Button>
              </fieldset>
            </form>}
          <a href="/" className="flex items-center gap-2 text-sm text-muted-foreground hover:text-foreground"><ArrowLeft className="size-4" aria-hidden="true" /> Back to Spotifree</a>
        </div>
      </section>
    </main>
  );

  return (
    <div className="min-h-svh md:grid md:grid-cols-[224px_minmax(0,1fr)]">
      <a href="#admin-content" className="sr-only focus:not-sr-only">Skip to content</a>
      <AdminSidebar view={view} busy={busy} onNavigate={navigate} onLogout={() => void run(async () => {
        if (dirty && !window.confirm("Discard unsaved lyrics changes and log out?")) return;
        await request("logout", "POST"); setCsrf(""); setItems([]); setText(""); setFilename("");
        setTrackId(""); setSelectedTrack(null); setQuery(""); setResults([]); setSearched(false); navigate("overview", "", false, true); setOpened(null); setMetadata({});
      })} />

      <div className="min-w-0">
        <AdminSiteHeader view={view} busy={busy} onRefresh={() => {
          if (dirty && !window.confirm("Discard unsaved lyrics changes and reload the saved lyrics?")) return;
          void run(async () => {
            await refresh();
            if (route.edit && opened) {
              const entry = await request<Entry>(`lyrics/${encodeURIComponent(opened.track_id)}`);
              setOpened(entry); setText(entry.text ?? ""); setFilename(entry.filename);
            }
          });
        }} />
        <main id="admin-content" tabIndex={-1} className="mx-auto flex max-w-[1440px] flex-col gap-7 px-5 py-8 lg:px-10 lg:py-10">
          {!(view === "distribute" && route.track) && <div className="flex flex-wrap items-end justify-between gap-4">
            <div><p className="mb-3 font-mono text-[10px] uppercase tracking-[0.25em] text-primary">blexsy / content studio</p><h1 className="text-3xl font-semibold tracking-tight sm:text-4xl">{view === "overview" ? "Your lyrics, in sync." : view === "editor" ? "Make every word count." : "Distribute"}</h1><p className="mt-3 max-w-xl text-sm text-muted-foreground">{view === "overview" ? "A little less managing. A lot more music." : view === "editor" ? "Find the right track. Add the words. Publish to blexsy." : "Your uploaded lyrics, published on blexsy. Select a track to read or edit its words."}</p></div>
            <Button onClick={() => { setQuery(""); setResults([]); setSearched(false); releaseDialog.current?.showModal(); }}><Upload data-icon="inline-start" />Add release</Button>
          </div>}
          {notice}
          <dialog ref={releaseDialog} aria-labelledby="release-dialog-title" className="fixed inset-0 m-auto max-h-[80vh] w-[min(36rem,calc(100%_-_2rem))] overflow-y-auto border bg-background p-6 text-foreground backdrop:bg-black/70">
            <div className="mb-5 flex items-center justify-between gap-4"><h2 id="release-dialog-title" className="text-xl font-semibold">Add release</h2><Button variant="ghost" disabled={busy} onClick={() => releaseDialog.current?.close()}>Close</Button></div>
            <label className="flex flex-col gap-2 text-sm">Search track<input className={input} type="search" value={query} maxLength={512} autoComplete="off" onChange={event => { setQuery(event.target.value); setSelectedTrack(null); setResults([]); setSearched(false); }} placeholder="Song title or artist…" /></label>
            <ul className="mt-4 flex flex-col gap-2">{results.map(track => <li key={track.id}><Button variant="ghost" className="h-auto w-full justify-start py-3" disabled={busy} onClick={() => void run(() => chooseTrack(track))}><span className="flex min-w-0 flex-col items-start gap-1"><span className="whitespace-normal text-left">{track.name}</span><span className="whitespace-normal text-left">{track.artists.join(", ")} · {track.album} · {duration(track.duration_ms)}</span></span></Button></li>)}</ul>
            {searched && !results.length && <p role="status" className="mt-4 text-sm text-muted-foreground">No tracks found.</p>}
            {message && <p role="alert" className="mt-4 text-sm text-muted-foreground">{message}</p>}
          </dialog>

          {view === "overview" && <>
            <div className="grid gap-4 sm:grid-cols-3">
              {[["Uploaded lyrics", items.length, "Loaded records · up to 1,000", Library], ["Time-synced files", syncedCount, "LRC uploads in this collection", AudioLines], ["Plain text files", items.length - syncedCount, "TXT uploads in this collection", FileMusic]].map(([label, count, description, Icon]) => {
                const StatIcon = Icon as typeof Library;
                return <Card key={String(label)}><CardHeader><CardTitle><span className="flex items-center justify-between">{String(label)}<StatIcon className="size-4 text-muted-foreground" aria-hidden="true" /></span></CardTitle><CardDescription>{String(description)}</CardDescription></CardHeader><CardContent><p className="font-mono text-4xl tracking-tight">{String(count).padStart(2, "0")}</p></CardContent></Card>;
              })}
            </div>
            <Card><CardHeader><CardTitle><h2>Your next great lyric starts here.</h2></CardTitle><CardDescription>One track, one file. Keep the words matched to the music.</CardDescription></CardHeader><CardContent><div className="grid gap-6 py-3 sm:grid-cols-3">{[["01", "Find your track", "Search Spotifree by song title or artist."], ["02", "Add the lyrics", "Upload a UTF-8 .lrc or .txt file, up to 256 KiB."], ["03", "Publish to blexsy", "Your upload takes priority over public providers."]].map(([number, title, detail]) => <div key={number} className="flex flex-col gap-2"><span className="font-mono text-sm text-primary">{number}</span><h3 className="font-medium">{title}</h3><p className="max-w-xs text-sm text-muted-foreground">{detail}</p></div>)}</div></CardContent><CardFooter><Button variant="outline" onClick={() => navigate("distribute")}>Open Distribute<ArrowUpRight data-icon="inline-end" /></Button></CardFooter></Card>
          </>}

          {view === "distribute" && (route.track ? <section aria-label="Release details" aria-busy={busy} className="flex flex-col gap-8">
            {opened ? <div className="flex flex-col gap-8">
              <div className="flex flex-col gap-6 sm:flex-row sm:items-center">
                {openedTrack?.image ? <img src={openedTrack.image} alt="" className="size-32 shrink-0 object-cover sm:size-36" /> : <div className="flex size-32 shrink-0 items-center justify-center bg-muted sm:size-36"><FileMusic className="size-12 text-primary" aria-hidden="true" /></div>}
                <div className="flex min-w-0 flex-col gap-3">
                  <p className="text-sm font-medium text-primary">{openedTrack?.artists.map(artist => artist.name).join(", ") || "Uploaded lyrics"}</p>
                  <h1 className="break-words text-2xl font-semibold tracking-tight sm:text-4xl">{openedTrack?.name || opened.filename}</h1>
                  <p className="text-sm text-muted-foreground">{[openedTrack?.album?.name, openedTrack?.album?.year].filter(Boolean).join(" · ") || opened.filename}</p>
                  <p className="break-all font-mono text-xs text-muted-foreground">Track ID: {opened.track_id}</p>
                </div>
              </div>
              <div className="flex flex-wrap items-center justify-between gap-4 border-b pb-5">
                <div className="flex flex-wrap items-center gap-4"><h2 className="text-xl font-semibold">Lyrics</h2><p className="flex items-center gap-2 text-sm text-primary"><Check className="size-4" aria-hidden="true" />{opened.draft ? "Draft · not published" : "Published on blexsy"}</p><span className="text-xs text-muted-foreground">{/\.lrc$/i.test(opened.filename) ? "Time-synced · LRC" : "Plain text · TXT"}</span></div>
                {route.edit ? <div className="flex flex-wrap items-center gap-3"><span role="status" className="text-xs text-muted-foreground">{dirty ? "Unsaved changes" : opened.draft ? "Draft saved" : "All changes saved"}</span><Button variant="outline" disabled={busy} onClick={() => navigate("distribute", opened.track_id)}>Cancel</Button><Button type="submit" form="release-lyrics-edit" disabled={busy || !dirty}><Save data-icon="inline-start" />Save draft</Button>{opened.draft && <Button disabled={busy || dirty || !(opened.text ?? "").trim()} onClick={() => void run(() => publishLyrics(opened))}>Publish</Button>}</div> : <div className="flex gap-2"><Button disabled={busy} onClick={() => editEntry(opened)}><Pencil data-icon="inline-start" />Edit</Button>{opened.draft && <Button disabled={busy || !(opened.text ?? "").trim()} onClick={() => void run(() => publishLyrics(opened))}>Publish</Button>}<Button variant="ghost" size="icon" disabled={busy} aria-label={`Delete lyrics for ${opened.track_id}`} onClick={() => void run(async () => {
                  if (!window.confirm(`Delete uploaded lyrics from PostgreSQL for ${opened.track_id}? Public providers will be used again.`)) return;
                  await request(`lyrics/${encodeURIComponent(opened.track_id)}`, "DELETE");
                  setOpened(null); navigate("distribute");
                  if (trackId === opened.track_id) { setText(""); setFilename(""); }
                  setItems(await request<Entry[]>("lyrics")); setMessage("PostgreSQL lyrics deleted.");
                })}><Trash2 /></Button></div>}
              </div>
              {route.edit ? <form id="release-lyrics-edit" onSubmit={event => {
                event.preventDefault(); void run(() => saveLyrics(opened.track_id, filename));
              }}><div className="mb-5 flex flex-wrap items-end gap-4"><label className="flex flex-col gap-2 text-sm">Filename<input className={input} value={filename} onChange={event => setFilename(event.target.value)} maxLength={120} required disabled={busy} /></label><label className="flex flex-col gap-2 text-sm">Upload .lrc / .txt<input type="file" accept=".lrc,.txt" disabled={busy} onChange={event => {
                  const file = event.target.files?.[0]; if (!file) return;
                  void run(async () => {
                    if (file.size > MAX_FILE || !/\.(lrc|txt)$/i.test(file.name)) throw new Error("Choose a .lrc or .txt file up to 256 KiB.");
                    const value = new TextDecoder("utf-8", { fatal: true }).decode(await file.arrayBuffer());
                    setFilename(file.name); setText(value);
                  }); event.target.value = "";
                }} /></label></div><label className="sr-only" htmlFor="release-lyrics-text">Edit lyrics for {opened.track_id}</label><textarea id="release-lyrics-text" className="min-h-[60vh] w-full resize-y bg-transparent font-sans text-sm leading-7 text-muted-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring" value={text} onChange={event => setText(event.target.value)} disabled={busy} spellCheck={false} /></form> : <pre tabIndex={0} aria-label={`Lyrics for ${opened.track_id}`} className="min-h-80 whitespace-pre-wrap break-words font-sans text-sm leading-7 text-muted-foreground">{lyricsPreview(opened)}</pre>}
            </div> : <p role="status" className="py-12 text-sm text-muted-foreground">{busy ? "Loading lyrics…" : "Lyrics unavailable. Check the URL or return to Distribute."}</p>}
          </section> : <section aria-label="Uploaded releases" aria-busy={busy} className="flex flex-col gap-5">
            <label className="flex max-w-sm flex-col gap-2 text-sm"><span className="sr-only">Search uploaded releases</span><input type="search" className={input} value={filter} onChange={event => { setFilter(event.target.value); setLimit(20); }} placeholder="Search song by title, artist or filename…" /></label>
            <p className="text-xs text-muted-foreground">{items.length} loaded uploads · up to 1,000. Metadata unavailable? Files remain accessible.</p>
            {busy && <p role="status" className="text-sm text-muted-foreground">Loading lyrics…</p>}
            <ul aria-label="Uploaded lyrics" className="divide-y">{visibleItems.slice(0, limit).map(item => {
              const track = metadata[item.track_id];
              return <li key={item.track_id}>
                <details className="group">
                  <summary className="flex cursor-pointer list-none items-center gap-4 py-6 outline-none focus-visible:ring-2 focus-visible:ring-ring sm:gap-6 [&::-webkit-details-marker]:hidden">
                    {track?.image ? <img src={track.image} alt="" loading="lazy" className="size-16 shrink-0 object-cover sm:size-20" /> : <span className="flex size-16 shrink-0 items-center justify-center bg-muted sm:size-20"><FileMusic className="size-7 text-primary" aria-hidden="true" /></span>}
                    <span className="flex min-w-0 flex-1 flex-col gap-2"><span className="break-words text-lg font-semibold tracking-tight sm:text-2xl">{track?.album?.name || track?.name || item.filename}</span><span className="text-xs text-muted-foreground sm:text-sm">{["1 uploaded song", track?.artists.map(artist => artist.name).join(", "), track?.album?.year].filter(Boolean).join(" · ")}</span></span>
                    <ChevronDown className="size-5 shrink-0 text-muted-foreground transition-transform group-open:rotate-180" aria-hidden="true" />
                  </summary>
                  <div className="flex flex-wrap items-center justify-between gap-4 pb-6 sm:pl-26">
                    <button type="button" disabled={busy} className="min-w-0 break-words text-left text-sm font-medium underline-offset-4 hover:underline focus-visible:outline-ring disabled:opacity-50" onClick={() => void run(() => openEntry(item.track_id))}>{track?.name || item.filename}</button>
                    <div className="flex flex-wrap items-center gap-4"><p className="flex items-center gap-2 text-xs text-primary"><Check className="size-4" aria-hidden="true" />{item.draft ? "Draft" : "Published on blexsy"}</p><Button variant="secondary" size="sm" disabled={busy} onClick={() => void run(() => openEntry(item.track_id))}>View lyrics<span className="sr-only"> {item.track_id}</span><ArrowUpRight data-icon="inline-end" /></Button></div>
                  </div>
                </details>
              </li>;
            })}</ul>
            {!visibleItems.length && <p className="py-12 text-sm text-muted-foreground">{items.length ? "No matching uploads. Try another title, filename or track ID." : "No lyrics uploaded yet. Use Add release to start."}</p>}
            {visibleItems.length > limit && <Button variant="outline" onClick={() => setLimit(limit + 20)}>Show more releases</Button>}
          </section>)}


          <footer className="flex flex-wrap justify-between gap-2 border-t pt-5 font-mono text-[10px] uppercase tracking-widest text-muted-foreground"><span>blexsy Studio / Lyrics workspace</span><span>Storage: PostgreSQL · Source: blexsy</span></footer>
        </main>
      </div>
    </div>
  );
}
