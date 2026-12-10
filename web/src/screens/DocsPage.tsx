import type { ReactNode } from "react";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
import {
  CodeBlock,
  CodeBlockActions,
  CodeBlockContent,
  CodeBlockCopyButton,
} from "@/components/ui/code-block";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { API_BASE } from "@/lib/api";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { cn } from "@/lib/utils";

/// Docs show the public deployment unless the build is pointed elsewhere, so a
/// self-hosted copy documents its own API instead of this one.
const BASE = API_BASE || "http://localhost:8080";

const CURL = `# Search
curl "${BASE}/v1/search?q=lofi&limit=5"

# Only tracks and albums
curl "${BASE}/v1/search?q=lofi&type=track,album"

# Details (Spotify id from any list above)
curl "${BASE}/v1/album/4aawyAB9vmqN3uQ7FjRGTy"
curl "${BASE}/v1/track/23NgAzXBCwZdtwBn5hQzD5"`;

const JS_FETCH = `const BASE = "${BASE}";

const search = await fetch(\`\${BASE}/v1/search?q=lofi&limit=5\`);
if (!search.ok) throw new Error((await search.json()).error);
const data = await search.json();

console.log(data.tracks[0].name, data.tracks[0].artists.join(", "));

// Detail endpoints return the resource as-is.
const album = await (await fetch(\`\${BASE}/v1/album/\${data.albums[0].id}\`)).json();
console.log(album.albumUnion.name, album.albumUnion.tracksV2.items.length);

// Charts: market is id or global; top is daily or alltime.
const charts = await (await fetch(\`\${BASE}/v1/charts/id?top=daily\`)).json();
for (const artist of charts.popular_artists) {
  console.log(artist.name, artist.id);
}`;

const PYTHON = `import requests

BASE = "${BASE}"

r = requests.get(f"{BASE}/v1/search", params={"q": "lofi", "limit": 5}, timeout=15)
r.raise_for_status()
data = r.json()

for track in data["tracks"]:
    print(track["name"], "-", ", ".join(track["artists"]))

# Charts: market is id or global, optional top=daily|alltime
charts = requests.get(f"{BASE}/v1/charts/id", params={"top": "daily"}, timeout=20).json()
for row in charts["charts"][0]["entries"]:
    print(row["position"], row["name"], row["plays"])

for artist in charts["popular_artists"]:
    print(artist["name"], artist["id"])`;

const CHARTS = `curl "${BASE}/v1/charts/id"
curl "${BASE}/v1/charts/id?top=daily"
curl "${BASE}/v1/charts/id?top=alltime"
curl "${BASE}/v1/charts/global?top=daily"`;

const CHARTS_JSON = `{
  "country": "id",
  "color": "#F037A5",
  "charts": [
    {
      "id": "37i9dQZEVXbObFQZ3JLcXt",
      "name": "Top 50 - Indonesia",
      "frequency": "daily",
      "updated_at": "2026-11-14T14:01:05Z",
      "entries": [
        {
          "position": 1,
          "previous": 3,
          "plays": 380572470,
          "name": "Sesi Potret",
          "id": "4xoY4lZNoTjEuHsSmhgF1G",
          "uri": "spotify:track:4xoY4lZNoTjEuHsSmhgF1G",
          "artists": ["e\u0144au", "Ari Lesmana"],
          "album": "Sesi Potret",
          "image": "https://i.scdn.co/image/\u2026"
        }
      ]
    }
  ],
  "trending": [
    {
      "id": "5d2Sj3lMKJFefwU26GInQu",
      "uri": "spotify:track:5d2Sj3lMKJFefwU26GInQu",
      "name": "Party With The Boys",
      "artists": ["Don Toliver"],
      "album": "Party With The Boys",
      "duration_ms": null,
      "image": "https://i.scdn.co/image/\u2026"
    }
  ],
  "popular_albums": [
    {
      "id": "3WZZF72ihlKPZBS4zSsNHl",
      "uri": "spotify:album:3WZZF72ihlKPZBS4zSsNHl",
      "name": "you seem pretty sad for a girl so in love",
      "artists": ["Olivia Rodrigo"],
      "image": "https://i.scdn.co/image/\u2026"
    }
  ],
  "popular_artists": [
    {
      "id": "3TVXtAsR1Inumwj472S9r4",
      "uri": "spotify:artist:3TVXtAsR1Inumwj472S9r4",
      "name": "Drake",
      "image": "https://i.scdn.co/image/\u2026"
    }
  ]
}`;

const PLAYBACK = `const res = await fetch(\`${BASE}/v1/track/\${id}\`);
const { trackUnion } = await res.json();

// Cover art, largest source first
const cover = [...(trackUnion.albumOfTrack.coverArt.sources ?? [])]
  .sort((a, b) => b.width - a.width)[0]?.url;

console.log(trackUnion.name, cover);`;

const SEARCH_JSON = `{
  "query": "lofi",
  "tracks": [
    {
      "id": "23NgAzXBCwZdtwBn5hQzD5",
      "uri": "spotify:track:23NgAzXBCwZdtwBn5hQzD5",
      "name": "Mood - Lofi",
      "artists": ["Yagih Mael"],
      "album": "…",
      "duration_ms": 123000,
      "image": "https://i.scdn.co/image/…"
    }
  ],
  "artists": [],
  "albums": [],
  "playlists": []
}`;

const ACCOUNT_AUTH = `# Register (creates an account, not a session)
curl -X POST "${BASE}/v1/auth/register" \\
  -H 'Content-Type: application/json' \\
  -d '{"username":"alice","password":"a-long-unique-password","device_name":"Phone"}'

# Login separately on each device; use device_name "PC" on your computer
curl -X POST "${BASE}/v1/auth/login" \\
  -H 'Content-Type: application/json' \\
  -d '{"username":"alice","password":"a-long-unique-password","device_name":"Phone"}'

# Use the returned local token, NOT a Spotify token
curl "${BASE}/v1/me" -H 'Authorization: Bearer <local-token>'`;

const ACCOUNT_SESSION = `{
  "token": "<secret-local-bearer-token>",
  "token_type": "Bearer",
  "expires_at": 1809000000,
  "device_id": "<this-device-session-id>"
}`;

const ACCOUNT_TRACK = {
  id: "23NgAzXBCwZdtwBn5hQzD5",
  name: "Song",
  artists: ["Artist"],
  album: "Album",
  image: "https://i.scdn.co/image/example",
  duration_ms: 200000,
};
const ACCOUNT_PLAYER = {
  revision: 0,
  state: {
    track: ACCOUNT_TRACK,
    youtube_id: "dQw4w9WgXcQ",
    position_ms: 12000,
    playing: true,
    queue: [],
  },
};
const ACCOUNT_HANDOFF = `# Save the exact position first using PUT /v1/me/player.
# Use that response's revision here (example: 1).
curl -X PUT "${BASE}/v1/me/player/device" \\
  -H 'Authorization: Bearer <phone-local-token>' \\
  -H 'Content-Type: application/json' \\
  -d '{"revision":1,"device_id":"<pc-device-id>"}'`;

const ERROR_BODY = '{"error":"…"}';

const SECTION_TITLE =
  "mt-14 mb-1.5 border-b-2 border-primary pb-2.5 text-[22px] font-bold tracking-[-0.01em]";

function Section({
  title,
  lead,
  first,
  children,
}: {
  title: string;
  lead?: ReactNode;
  first?: boolean;
  children?: ReactNode;
}) {
  return (
    <>
      <h2 className={cn(SECTION_TITLE, first && "mt-0")}>{title}</h2>
      {lead ? (
        <p className="mb-4.5 text-[15px] text-muted-foreground">{lead}</p>
      ) : null}
      {children}
    </>
  );
}

function Endpoint({
  path,
  method = "GET",
  children,
}: {
  path: string;
  method?: "GET" | "POST" | "PUT" | "PATCH" | "DELETE";
  children?: ReactNode;
}) {
  return (
    <div className="mb-3.5 border">
      <div className="flex flex-wrap items-center gap-3 border-b px-4 py-3 font-mono text-[13px]">
        <span className="bg-primary px-1.75 py-0.75 text-[11px] font-bold tracking-[0.06em] text-primary-foreground">
          {method}
        </span>
        <span className="break-all">{path}</span>
      </div>
      <div className="px-4 py-3.5 text-[15px] text-foreground/80 [&>:first-child]:mt-0 [&>:last-child]:mb-0">
        {children}
      </div>
    </div>
  );
}

function Code({ children }: { children: string }) {
  return (
    <CodeBlock className="my-3 mb-5">
      <CodeBlockActions>
        <CodeBlockCopyButton value={children} />
      </CodeBlockActions>
      <CodeBlockContent>{children}</CodeBlockContent>
    </CodeBlock>
  );
}

function Th({ children }: { children: ReactNode }) {
  return (
    <TableHead className="h-auto px-2 py-2 text-[13px] font-normal tracking-[0.05em] whitespace-nowrap text-muted-foreground uppercase">
      {children}
    </TableHead>
  );
}

function Td({ children }: { children: ReactNode }) {
  return (
    <TableCell className="px-2 py-2.5 align-top text-[15px] whitespace-normal text-foreground/80">
      {children}
    </TableCell>
  );
}

function TdMono({ children }: { children: ReactNode }) {
  return (
    <TableCell className="px-2 py-2.5 align-top font-mono text-[13px] whitespace-nowrap text-foreground">
      {children}
    </TableCell>
  );
}

function Note({ title, children }: { title: string; children: ReactNode }) {
  return (
    <Alert className="mb-4.5 border-l-2 border-l-primary bg-muted/40">
      <AlertTitle className="text-[15px] font-bold text-foreground">
        {title}
      </AlertTitle>
      <AlertDescription className="text-[15px] text-foreground/80">
        {children}
      </AlertDescription>
    </Alert>
  );
}

export default function DocsPage() {
  return (
    <main className="mx-auto max-w-[1400px] px-6 pt-14 pb-22 max-sm:px-4 max-sm:pt-9 max-sm:pb-15">
      <h1 className="mb-2.5 text-[42px] leading-[1.1] font-bold tracking-[-0.03em] max-sm:text-[clamp(1.6rem,7vw,2.4rem)]">
        API
      </h1>
      <p className="mb-11 max-w-[62ch] text-[17px] text-muted-foreground">
        JSON over HTTP. Base URL <code className="text-foreground">{BASE}</code>
        . Public catalogue endpoints need no application API key or login and
        use a shared anonymous Spotify session.{" "}
        <a href="#local-accounts">Local account endpoints</a> require a
        Spotifree bearer session; they store your data without calling Spotify.
      </p>

      <Section title="Endpoints" first>
        <Endpoint path="/v1/search?q=lofi&limit=20">
          Plain search results as typed JSON.
          <Table>
            <TableHeader>
              <TableRow className="hover:bg-transparent">
                <Th>Query param</Th>
                <Th>Type</Th>
                <Th>Notes</Th>
              </TableRow>
            </TableHeader>
            <TableBody>
              <TableRow>
                <TdMono>q</TdMono>
                <Td>string</Td>
                <Td>Required, max 120 chars</Td>
              </TableRow>
              <TableRow>
                <TdMono>limit</TdMono>
                <Td>integer</Td>
                <Td>Per category, 1–50 (default 10)</Td>
              </TableRow>
              <TableRow>
                <TdMono>offset</TdMono>
                <Td>integer</Td>
                <Td>Pagination, 0–10000 (default 0)</Td>
              </TableRow>
              <TableRow>
                <TdMono>type</TdMono>
                <Td>string</Td>
                <Td>
                  Keep only some sections: <code>track</code>,{" "}
                  <code>artist</code>, <code>album</code>, <code>playlist</code>
                  . Omit for all
                </Td>
              </TableRow>
            </TableBody>
          </Table>
        </Endpoint>

        <Endpoint path="/v1/search/suggest?q={query}">
          Instant search suggestions (top hits and autocomplete query chips) as
          the user types.
        </Endpoint>

        <Endpoint path="/v1/charts/{country}">
          Charts for <code>id</code> or <code>global</code>: the ranked chart
          (50 rows), trending songs, popular albums and artists. See{" "}
          <a
            href="/charts"
            className="text-primary underline-offset-2 hover:underline"
          >
            Charts
          </a>
          .
        </Endpoint>

        <Endpoint path="/v1/track/{id}">
          One track: name, artists, album, duration, cover.
        </Endpoint>

        <Endpoint path="/v1/track/{id}/credits">
          Track credits: songwriters, producers, performers, publishers, and
          record labels.
        </Endpoint>

        <Endpoint path="/v1/track/{id}/recommendations">
          Seeded recommended tracks related to this track (also available at{" "}
          <code>/v1/track/{"{id}"}/related</code>).
        </Endpoint>

        <Endpoint path="/v1/album/{id}">
          Album with its <strong>complete</strong> track list — long albums are
          paged server-side, not cut off.
        </Endpoint>

        <Endpoint path="/v1/artist/{id}">
          Artist profile, top tracks, albums and singles.
        </Endpoint>

        <Endpoint path="/v1/artist/{id}/discography?type={all|album|single|compilation}&offset={n}&limit={n}">
          Artist discography catalog releases with pagination.
        </Endpoint>

        <Endpoint path="/v1/playlist/{id}">
          Playlist with its items (up to 1000, paged server-side).
        </Endpoint>

        <Endpoint path="/v1/browse">
          Browse / explore categories and genres (title, card color, icon image,
          ID).
        </Endpoint>

        <Endpoint path="/v1/genre/{id}">
          Curated genre page with playlists, new releases, and subcategories.
        </Endpoint>

        <Endpoint path="/v1/track/{id}/lyrics">
          Lyrics resolved server-side (lrc.red by ISRC, then LRCLIB) and cached
          for 6 hours: <code>{"{ isrc, lyrics }"}</code>, where{" "}
          <code>lyrics.kind</code> is <code>plain</code>, <code>synced</code> or{" "}
          <code>instrumental</code>. A miss is <code>lyrics: null</code>, never an
          error.
        </Endpoint>

        <Endpoint path="/v1/me/export">
          The whole account as one JSON document — profile, playlists with ordered
          tracks, history, saved items, device sessions and playback state.
          Password hashes, token digests and the avatar object key are excluded.
        </Endpoint>

        <Endpoint path="/healthz">
          Readiness probe plus cache and session stats. Returns <code>503</code>{" "}
          while the server is still starting. <code>/livez</code> answers{" "}
          <code>200</code> as soon as the process is up, which is what a restart
          policy should watch.
        </Endpoint>

        <Endpoint path="/openapi.json">
          OpenAPI 3.1 description of every endpoint, for client generators,
          Postman and Insomnia. Public, no key needed.
        </Endpoint>
      </Section>

      <Section
        title="Use it from another project"
        lead="Any HTTP client works. Public catalogue responses are cacheable (30s–30m)."
      >
        <Tabs defaultValue="curl">
          <TabsList>
            <TabsTrigger value="curl">curl</TabsTrigger>
            <TabsTrigger value="javascript">JavaScript</TabsTrigger>
            <TabsTrigger value="python">Python</TabsTrigger>
          </TabsList>
          <TabsContent value="curl">
            <Code>{CURL}</Code>
          </TabsContent>
          <TabsContent value="javascript">
            <Code>{JS_FETCH}</Code>
          </TabsContent>
          <TabsContent value="python">
            <Code>{PYTHON}</Code>
          </TabsContent>
        </Tabs>
      </Section>

      <Section
        title="Search response"
        lead={
          <>
            Detail endpoints return the resource itself, so read{" "}
            <code>body.albumUnion</code>, <code>body.trackUnion</code>,{" "}
            <code>body.artistUnion</code> or <code>body.playlistV2</code>.
          </>
        }
      >
        <Code>{SEARCH_JSON}</Code>
      </Section>

      <Section
        title="Build a player"
        lead="The API is data only: it hands you ids, covers, durations and optional 30-second previews. Audio playback and full tracks need your own player, so use the official SDK where it applies."
      >
        <Code>{PLAYBACK}</Code>
        <Note title="No audio stream.">
          This service never proxies or decrypts Spotify audio. Use the ids it
          returns with the Spotify Web Playback SDK, or an embed such as{" "}
          <code>open.spotify.com/embed/track/…</code>, for real playback.
        </Note>
      </Section>

      <Section
        title="Charts"
        lead={
          <>
            Charts for Indonesia (<code>id</code>) and the world (
            <code>global</code>): the ranked chart plus trending songs, popular
            albums and artists. <code>top</code> picks which chart is expanded
            with its 50 ranked rows.
          </>
        }
      >
        <Table>
          <TableHeader>
            <TableRow className="hover:bg-transparent">
              <Th>Query param</Th>
              <Th>Type</Th>
              <Th>Notes</Th>
            </TableRow>
          </TableHeader>
          <TableBody>
            <TableRow>
              <TdMono>top</TdMono>
              <Td>string</Td>
              <Td>
                <code>daily</code> (default) or <code>alltime</code>
              </Td>
            </TableRow>
            <TableRow>
              <TdMono>limit</TdMono>
              <Td>integer</Td>
              <Td>Accepted for compatibility; rows are always capped at 50</Td>
            </TableRow>
          </TableBody>
        </Table>

        <Code>{CHARTS}</Code>
        <Code>{CHARTS_JSON}</Code>
        <Note title="One market at a time.">
          Each chart row carries its rank (<code>position</code>), the previous
          rank (<code>previous</code>) and the play count (<code>plays</code>).
          Charts refresh a few times a day, so they are cached as a whole.
        </Note>
        <Table>
          <TableHeader>
            <TableRow className="hover:bg-transparent">
              <Th>Field</Th>
              <Th>Shape</Th>
              <Th>Notes</Th>
            </TableRow>
          </TableHeader>
          <TableBody>
            <TableRow>
              <TdMono>charts[0].entries</TdMono>
              <Td>ChartEntry[]</Td>
              <Td>
                The ranked rows: up to 50, with <code>position</code>,{" "}
                <code>previous</code> (<code>null</code> = new entry),{" "}
                <code>plays</code>, plus the usual track fields
              </Td>
            </TableRow>
            <TableRow>
              <TdMono>trending</TdMono>
              <Td>Track[]</Td>
              <Td>
                Tracks rising in the market right now; 9 per market,{" "}
                <code>duration_ms</code> usually <code>null</code>
              </Td>
            </TableRow>
            <TableRow>
              <TdMono>popular_albums</TdMono>
              <Td>Album[]</Td>
              <Td>Albums charting in the market; 9 per market</Td>
            </TableRow>
            <TableRow>
              <TdMono>popular_artists</TdMono>
              <Td>Artist[]</Td>
              <Td>
                Artists trending in the market; 9 per market. Call{" "}
                <code>/v1/artist/&#123;id&#125;</code> for the full profile
              </Td>
            </TableRow>
          </TableBody>
        </Table>
        <Note title="Sections can be empty.">
          Every list is published per market, so a market with no shelf answers
          with <code>[]</code> — the page hides that section instead of failing.
          Field names are always present.
        </Note>
      </Section>

      <div id="local-accounts" className="scroll-mt-20">
        <Section
          title="Local accounts and storage"
          lead="Your own Spotifree account, playlists, listening history, and device state. No Spotify login or token required."
        >
          <Note title="Storage only — playback stays on the client.">
            These endpoints read/write SQLite without calling Spotify. Clients
            submit Spotify metadata snapshots and play YouTube themselves. The
            existing web player is not yet connected to account storage or
            device polling. All account/auth responses, including errors, use{" "}
            <code>private, no-store</code>.
          </Note>
          <p className="mb-4 text-[15px] text-foreground/80">
            Jump to <a href="#account-auth">authentication</a>,{" "}
            <a href="#account-library">playlists and history</a>, or{" "}
            <a href="#account-devices">devices and playback handoff</a>. Send
            JSON bodies with <code>Content-Type: application/json</code>{" "}
            (maximum 128 KiB; 2 MiB for raw image uploads on{" "}
            <code>/v1/me/avatar</code>). All timestamps are Unix seconds;
            duration and playback position are milliseconds. Lists use{" "}
            <code>limit=1..100</code> (default 20) and{" "}
            <code>offset=0..100000</code>, returning <code>items</code>,{" "}
            <code>limit</code>, and <code>offset</code>. Stop paging when fewer
            than the requested limit are returned.
          </p>

          <h3 id="account-auth" className="mb-3 scroll-mt-20 text-lg font-bold">
            Authentication
          </h3>
          <Endpoint method="POST" path="/v1/auth/register">
            Creates a local account and returns <code>id</code>,{" "}
            <code>username</code>, and <code>name</code>. Body:{" "}
            <code>username</code>, <code>password</code>,{" "}
            <code>device_name</code>, plus optional display <code>name</code>{" "}
            (defaults to username). Usernames are case-insensitive, 3–32 ASCII
            letters/digits/underscores; passwords are 12–128 bytes, device names
            1–80 bytes. Register does not log you in.
          </Endpoint>
          <Endpoint method="POST" path="/v1/auth/login">
            Body: <code>username</code>, <code>password</code>,{" "}
            <code>device_name</code>. Returns a new device session and local
            bearer token valid for 30 days. Login separately on each device;
            maximum 20 sessions per account.
            <Code>{ACCOUNT_SESSION}</Code>
          </Endpoint>
          <Code>{ACCOUNT_AUTH}</Code>
          <Note title="Keep your local token secret.">
            All endpoints below require{" "}
            <code>Authorization: Bearer &lt;local-token&gt;</code>. Use HTTPS in
            production. Never send a Spotify token or cookie here, put local
            tokens in URLs/logs, or store them in browser localStorage.
            Passwords use Argon2id; stored session tokens are SHA-256 digests.
            Authentication allows 30 attempts/minute per client IP (shared across
            login, signup, password change, and account deletion); login also allows
            10/minute per case-insensitive username, including unknown users and
            successes. Fixed 60-second windows, process-local, reset on restart.
            Limits return 429 with <code>Retry-After: 60</code>; limiter capacity
            exhaustion returns 503. Public hosting still needs edge rate limits.
          </Note>
          <Note title="Trusted reverse proxies">
            Limits use the TCP peer by default, ignoring forwarded headers. Set{" "}
            <code>TRUSTED_PROXY_IPS</code> to exact comma-separated proxy IPs (no CIDR)
            to accept <code>X-Forwarded-For</code> from those peers only. The chain is
            checked right-to-left to the first untrusted IP; malformed or duplicate
            headers fall back to the peer. Proxies must overwrite the header or
            append the actual peer. NAT users share an IP budget. Unknown username
            and wrong password return the same 401 and both use Argon2; signup still
            returns 409 for a taken username.
          </Note>
          <Endpoint method="POST" path="/v1/auth/logout">
            Revokes the current token. If this device owns playback, playback is
            paused, ownership cleared, and the revision incremented. Returns{" "}
            <code>{'{"ok":true}'}</code>.
          </Endpoint>
          <Endpoint path="/v1/me">
            Local profile: <code>id</code>, <code>username</code>,{" "}
            <code>name</code>, <code>avatar_url</code>, <code>avatar_seed</code>
            , <code>created_at</code>. This is not your Spotify profile. Old
            accounts default their name to username and avatar fields to{" "}
            <code>null</code>.
          </Endpoint>
          <Endpoint method="PATCH" path="/v1/me">
            Update any subset of display <code>name</code> (1–100 UTF-8 bytes,
            trimmed), <code>avatar_url</code> (HTTPS URL up to 2048 bytes, or{" "}
            <code>null</code> to clear), and <code>avatar_seed</code> (1–100
            bytes trimmed, or <code>null</code> to clear). At least one field is
            required; login username never changes.
            <Code>
              {JSON.stringify(
                {
                  name: "Ari Haryanto",
                  avatar_url:
                    "https://s3.example.com/spotifree-avatars/avatars/u/img.png",
                  avatar_seed: "ari-42",
                },
                null,
                2,
              )}
            </Code>
          </Endpoint>
          <Endpoint method="PUT" path="/v1/me/avatar">
            Upload a raw PNG, JPEG, or WebP image body (magic-byte verified, max
            2 MiB; also accepts <code>POST</code>) to your self-hosted MinIO
            bucket (<code>MINIO_ENDPOINT</code>, <code>MINIO_BUCKET</code>,{" "}
            <code>MINIO_ACCESS_KEY</code>, <code>MINIO_SECRET_KEY</code>,
            optional <code>MINIO_PUBLIC_URL</code>). Updates{" "}
            <code>avatar_url</code>, deletes the previous managed object, and
            returns the updated profile. Returns <code>503</code> when MinIO is
            not configured. The session is checked again before saving; revoked or
            expired sessions cannot commit uploads. In-flight uploads share the bounded
            storage-work budget. Signed MinIO requests do not follow redirects: use
            the final API endpoint without URL credentials, query, or fragment.
            Magic bytes do not guarantee valid/sanitized images; decoding and dimension
            checks are not implemented. Use a separate public-read-only avatar origin.
            <Code>{`curl -X PUT "${BASE}/v1/me/avatar" \\\n  -H 'Authorization: Bearer <local-token>' \\\n  --data-binary @avatar.png`}</Code>
          </Endpoint>
          <Endpoint method="DELETE" path="/v1/me/avatar">
            Clears <code>avatar_url</code>, deletes the managed MinIO object if
            present, and returns the updated profile.
          </Endpoint>
          <Endpoint method="PATCH" path="/v1/me/password">
            Change password. Verifies <code>current_password</code>, requires{" "}
            <code>new_password</code> (12–128 bytes), and revokes other device
            sessions by default (<code>revoke_other_sessions</code> defaults to{" "}
            <code>true</code>).
            <Code>
              {JSON.stringify(
                {
                  current_password: "old-long-password",
                  new_password: "new-long-password",
                  revoke_other_sessions: true,
                },
                null,
                2,
              )}
            </Code>
          </Endpoint>
          <Endpoint method="DELETE" path="/v1/me">
            Permanently delete the authenticated account, cascading all
            sessions, playlists, history, library items, playback state, and
            cleaning up any managed MinIO avatar. Requires current password
            confirmation.
            <Code>{'{"password":"current-long-password"}'}</Code>
          </Endpoint>

          <h3
            id="account-library"
            className="mt-7 mb-3 scroll-mt-20 text-lg font-bold"
          >
            Playlists and listening history
          </h3>
          <p className="mb-3 text-[15px] text-foreground/80">
            Track metadata uses the public search model. The backend constructs
            the Spotify URI from the 22-character track ID (
            <code>source: "spotify"</code>, default). YouTube Music tracks use{" "}
            <code>source: "youtube"</code> with an 11-character video ID; all
            track storage endpoints and queues support both. <code>album</code>,{" "}
            <code>image</code>, and <code>duration_ms</code> may be
            omitted/null. Images must use HTTPS; the backend never fetches them.
            Names are plain text. Snapshots are validated, not verified against
            or refreshed from Spotify.
          </p>
          <Code>{JSON.stringify(ACCOUNT_TRACK, null, 2)}</Code>
          <Endpoint path="/v1/me/playlists?limit=20&offset=0">
            Paginated owned playlist summaries: <code>id</code>,{" "}
            <code>name</code>, <code>created_at</code>.
          </Endpoint>
          <Endpoint method="POST" path="/v1/me/playlists">
            Create a playlist. Name must be nonblank and at most 200 bytes.
            <Code>{'{"name":"Favourites"}'}</Code>
            Returns <code>id</code> and <code>name</code>.
          </Endpoint>
          <Endpoint path="/v1/me/playlists/{id}?limit=20&offset=0">
            Returns <code>id</code>, <code>name</code>, <code>items</code>,{" "}
            <code>limit</code>, and <code>offset</code>. Each item has{" "}
            <code>track</code> metadata and <code>added_at</code>.
          </Endpoint>
          <Endpoint method="PATCH" path="/v1/me/playlists/{id}">
            Edit owned playlist metadata. All fields are optional, at least one
            required:
            <Code>
              {JSON.stringify(
                {
                  name: "New name",
                  description: "My collection",
                  image: "https://example.com/cover.jpg",
                },
                null,
                2,
              )}
            </Code>
            Create accepts these fields too (name required). Description: up to
            2000 bytes, no control characters. Image: HTTPS URL, up to 2048
            bytes; null clears it. Covers are stored URLs, not uploaded files.
            List/detail responses include both.
          </Endpoint>
          <Endpoint method="DELETE" path="/v1/me/playlists/{id}">
            Deletes the owned playlist and all its track entries.
          </Endpoint>
          <Endpoint method="POST" path="/v1/me/playlists/{id}/tracks">
            Insert or update a track by Spotify ID; the original added time is
            preserved.
            <Code>{JSON.stringify({ track: ACCOUNT_TRACK }, null, 2)}</Code>
          </Endpoint>
          <Endpoint
            method="DELETE"
            path="/v1/me/playlists/{id}/tracks/{track_id}"
          >
            Removes the track from the owned playlist. Mutations return{" "}
            <code>{'{"ok":true}'}</code>
            unless another response is documented. Missing or other users’
            playlists return <code>404</code>.
          </Endpoint>
          <Endpoint method="PUT" path="/v1/me/playlists/{id}/tracks/reorder">
            Move a contiguous range atomically. Zero-based indices;
            insert_before is measured in the original list (list length means
            append). range_length defaults to 1.
            <Code>
              {'{"range_start":0,"range_length":1,"insert_before":3}'}
            </Code>
            This moves the first track after the original third track. GET
            detail returns items in saved order with position. Existing
            playlists preserve their old order. Concurrent reorder requests are
            serialized; last committed request wins.
          </Endpoint>
          <Endpoint path="/v1/me/history?limit=20&offset=0">
            Paginated events, newest first. Returns <code>items</code> (each
            with <code>event_id</code>, <code>track</code>, and{" "}
            <code>played_at</code>), <code>total</code> (O(1) maintained total
            count across all pages), <code>limit</code>, and <code>offset</code>
            .
          </Endpoint>
          <Endpoint method="POST" path="/v1/me/history">
            Record once per listening event, not every player tick. Generate a
            unique event ID (1–64 letters/digits/hyphens/underscores). Retrying
            the same event ID is idempotent. <code>played_at</code> is Unix
            seconds, at most 5 minutes in the future.
            <Code>
              {JSON.stringify(
                {
                  event_id: "play-unique-1",
                  track: ACCOUNT_TRACK,
                  played_at: 1795900000,
                },
                null,
                2,
              )}
            </Code>
            Replace the example timestamp with the actual listening time.
          </Endpoint>
          <Endpoint method="DELETE" path="/v1/me/history">
            Clears all listening history for the authenticated account.
          </Endpoint>

          <h3 className="mt-7 mb-3 text-lg font-bold">
            Favorites, saved albums, and statistics
          </h3>
          <Endpoint path="/v1/me/tracks?limit=20&offset=0">
            Paginated favorites: items with track and added_at. Local to
            Spotifree, not Spotify likes.
          </Endpoint>
          <Endpoint method="PUT" path="/v1/me/tracks">
            Upsert a favorite; preserves original added time.
            <Code>{JSON.stringify({ track: ACCOUNT_TRACK }, null, 2)}</Code>
          </Endpoint>
          <Endpoint method="DELETE" path="/v1/me/tracks">
            Remove a favorite: <code>{'{"id":"23NgAzXBCwZdtwBn5hQzD5"}'}</code>.
          </Endpoint>
          <Endpoint path="/v1/me/albums?limit=20&offset=0">
            Paginated saved albums: items with album and added_at.
          </Endpoint>
          <Endpoint method="PUT" path="/v1/me/albums">
            Save an album snapshot. Requires a 22-character Spotify album ID,
            name, and nonempty artist name array; image may be omitted/null or
            an HTTPS URL.
            <Code>
              {JSON.stringify(
                {
                  album: {
                    id: "4aawyAB9vmqN3uQ7FjRGTy",
                    name: "Album",
                    artists: ["Artist"],
                    image: null,
                  },
                },
                null,
                2,
              )}
            </Code>
          </Endpoint>
          <Endpoint method="DELETE" path="/v1/me/albums">
            Remove a saved album:{" "}
            <code>{'{"id":"4aawyAB9vmqN3uQ7FjRGTy"}'}</code>.
          </Endpoint>
          <Endpoint path="/v1/me/artists?limit=20&offset=0">
            Favorite artist snapshots, newest saved first. Returns items with
            artist (id, uri, name, image) and added_at, plus limit and offset.
            Private to this local account; these are not Spotify follows.
          </Endpoint>
          <Endpoint method="PUT" path="/v1/me/artists">
            Save an artist: 22-character alphanumeric Spotify ID, nonblank name
            up to 300 UTF-8 bytes without control characters, optional HTTPS
            image URL up to 2048 bytes or null. Repeated PUT updates metadata
            and preserves added_at. Returns <code>{'{"ok":true}'}</code>; no
            upstream request is made.
            <Code>
              {JSON.stringify(
                {
                  artist: {
                    id: "06HL4z0CvFAxyc27GXpf02",
                    name: "Taylor Swift",
                    image: null,
                  },
                },
                null,
                2,
              )}
            </Code>
          </Endpoint>
          <Endpoint method="DELETE" path="/v1/me/artists">
            Remove a favorite artist (idempotent). Returns{" "}
            <code>{'{"ok":true}'}</code>.
            <Code>{'{"id":"06HL4z0CvFAxyc27GXpf02"}'}</Code>
          </Endpoint>
          <Endpoint path="/v1/me/stats?limit=20&offset=0">
            Returns total_plays, top_tracks (track, play_count, last_played),
            top_artists (name, play_count), limit, offset. Counts unique history
            events across devices; clearing history clears stats. Artists group
            by exact snapshot name, not a canonical Spotify ID, and count once
            per credited artist per event. Spotify and YouTube IDs remain
            distinct. Both top lists use the requested pagination.
          </Endpoint>

          <h3
            id="account-devices"
            className="mt-7 mb-3 scroll-mt-20 text-lg font-bold"
          >
            Devices and playback handoff
          </h3>
          <Endpoint path="/v1/me/devices?limit=20&offset=0">
            Lists this account’s unexpired device sessions: <code>id</code>,{" "}
            <code>name</code>, <code>last_seen</code>, <code>online</code>. Any
            authenticated request heartbeats the requesting device; online means
            seen in the last 60 seconds.
          </Endpoint>
          <Endpoint method="PATCH" path="/v1/me/devices/{id}">
            Rename an owned session: <code>{'{"name":"My PC"}'}</code> (1–80
            bytes).
          </Endpoint>
          <Endpoint method="DELETE" path="/v1/me/devices/{id}">
            Revoke an owned session, its token, and streams. If active, pause
            playback state and clear ownership. You may revoke your current
            session. Another account’s session returns 404.
          </Endpoint>
          <Endpoint path="/v1/me/player">
            Returns the saved snapshot, active device, revision, update time,
            and server time. Initial state has no owner and an empty state
            object.
            <Code>
              {JSON.stringify(
                {
                  device_id: null,
                  revision: 0,
                  state: {},
                  updated_at: 1795900000,
                  server_time: 1795900000,
                },
                null,
                2,
              )}
            </Code>
          </Endpoint>
          <Endpoint method="PUT" path="/v1/me/player">
            Claim unowned playback or update state from the active device. Send
            the last revision read from the server. Required state fields:
            <code> track</code>, <code>youtube_id</code> (11 characters),{" "}
            <code>position_ms</code> (0–86400000), <code>playing</code>{" "}
            (boolean), and <code>queue</code> (up to 100 track snapshots). The
            client resolves queued tracks to YouTube videos. Optional volume
            (0–1), shuffle (boolean), repeat (off/track/context) default to 1,
            false, off; send them on later writes to preserve custom settings.
            <Code>{JSON.stringify(ACCOUNT_PLAYER, null, 2)}</Code>
            Returns a fresh player snapshot with incremented revision. Only the
            active device may write state. Stale revisions or writes from
            another device return <code>409</code>: fetch fresh state instead of
            blindly retrying.
          </Endpoint>
          <Endpoint method="PUT" path="/v1/me/player/device">
            Transfer ownership to an online session belonging to the same
            account, preserving state and position. A device may select itself
            to take over. Returns a fresh snapshot with incremented revision.
            Save position from the active device before transfer; a transfer
            initiated elsewhere uses the last saved position.
            <Code>{ACCOUNT_HANDOFF}</Code>
          </Endpoint>
          <Endpoint path="/v1/me/events">
            Authenticated SSE stream. Use fetch streaming with Authorization,
            not native EventSource (cannot send bearer headers). Never put
            tokens in URLs. Disable reverse-proxy buffering/compression for
            text/event-stream.
            <Code>{`curl -N "${BASE}/v1/me/events" -H 'Authorization: Bearer <local-token>'`}</Code>
            Events: sync (initial/reconnect/overflow), change (account
            mutation), heartbeat (15s), revoked (session invalid, then close),
            retry (storage busy, then close). Data contains user_id and player
            snapshot. Change is an invalidation signal: refetch
            library/profile/devices as needed. Streams are isolated by account.
            Reconnect with backoff and refetch collections; no Last-Event-ID
            replay. Initial sync always contains the authoritative player
            snapshot. Maximum 256 streams per process.
          </Endpoint>
          <Note title="Remote command API retired (410 Gone).">
            GET/POST <code>/v1/me/player/commands</code> and DELETE{" "}
            <code>/v1/me/player/commands/{"{id}"}</code> return 410 for
            authenticated callers. Stop sending, polling, and acknowledging
            commands; SSE no longer includes commands. Select an online playback
            device with <code>PUT /v1/me/player/device</code> instead.
            Play/pause/seek execute locally on the active client, which saves
            its state.
          </Note>
          <ol className="my-4 flex list-decimal flex-col gap-2 pl-6 text-[15px] text-foreground/80">
            <li>
              Login on phone and PC with separate device sessions. Subscribe to
              SSE while the player is open; fallback to polling every 3–5
              seconds and on tab focus.
            </li>
            <li>
              Phone pauses locally, saves its exact position, then transfers
              using the returned revision and PC’s device ID.
            </li>
            <li>
              PC observes ownership, loads/seeks YouTube, and resumes if{" "}
              <code>state.playing</code> is true. Browser autoplay may require a
              user gesture.
            </li>
            <li>
              Clients must pause when ownership changes or the network fails.
              Stop or slow polling when not using the player.
            </li>
          </ol>
          <Note title="Not a server-side audio player.">
            The server stores state and transfers playback ownership but does
            not advance position, stream audio, or execute YouTube commands.
            Client login/library UI, SSE consumption, and YouTube integration
            still need implementing. Network delay and autoplay rules mean
            gapless playback is not guaranteed.
          </Note>
          <p className="text-sm text-muted-foreground">
            Storage: <code>DATABASE_PATH</code> defaults to{" "}
            <code>data/spotifree.db</code>; Docker uses a persistent volume at{" "}
            <code>/data/spotifree.db</code>. Back up using SQLite’s online
            backup or stop the server before copying; copying a live database
            without its WAL is unsafe. Keep the database private and use one
            backend instance.
          </p>
        </Section>
      </div>

      <Section title="Errors">
        <Table>
          <TableHeader>
            <TableRow className="hover:bg-transparent">
              <Th>Status</Th>
              <Th>Body</Th>
              <Th>When</Th>
            </TableRow>
          </TableHeader>
          <TableBody>
            <TableRow>
              <TdMono>400</TdMono>
              <TdMono>{ERROR_BODY}</TdMono>
              <Td>Bad param, or an id that is not a Spotify id</Td>
            </TableRow>
            <TableRow>
              <TdMono>401</TdMono>
              <TdMono>{ERROR_BODY}</TdMono>
              <Td>
                Missing, invalid, revoked, or expired local bearer session
              </Td>
            </TableRow>
            <TableRow>
              <TdMono>403</TdMono>
              <TdMono>{ERROR_BODY}</TdMono>
              <Td>
                Origin not allowed (only when <code>ALLOWED_ORIGIN</code> is
                set)
              </Td>
            </TableRow>
            <TableRow>
              <TdMono>404</TdMono>
              <TdMono>{ERROR_BODY}</TdMono>
              <Td>
                Unknown API path, missing resource, or a playlist not owned by
                this account
              </Td>
            </TableRow>
            <TableRow>
              <TdMono>409</TdMono>
              <TdMono>{ERROR_BODY}</TdMono>
              <Td>
                Username unavailable, stale playback revision, or state write
                from a non-owner device
              </Td>
            </TableRow>
            <TableRow>
              <TdMono>429</TdMono>
              <TdMono>{ERROR_BODY}</TdMono>
              <Td>
                Per-IP/per-username auth budget or bounded storage work exhausted;
                wait before retrying
              </Td>
            </TableRow>
            <TableRow>
              <TdMono>500 / 503</TdMono>
              <TdMono>{ERROR_BODY}</TdMono>
              <Td>Storage failure or unavailable storage worker</Td>
            </TableRow>
            <TableRow>
              <TdMono>502</TdMono>
              <TdMono>{ERROR_BODY}</TdMono>
              <Td>Spotify upstream failed; details stay in the server log</Td>
            </TableRow>
          </TableBody>
        </Table>
      </Section>

      <Section title="Fair use">
        <p className="mb-4.5 text-[15px] text-foreground/80">
          Public catalogue routes have no application login requirement. Local
          account routes require bearer sessions, with per-IP authentication and
          per-username login limits. Use HTTPS, restrict allowed origins, and add edge
          rate limits when hosting publicly. Cache catalogue IDs you already
          have; never cache private account responses.
        </p>
        <p className="text-[15px] text-foreground/80">
          Unofficial and unaffiliated with Spotify. The upstream protocol can
          break at any time, and all traffic spends Spotify's shared anonymous
          session, so abuse can get it throttled.
        </p>
      </Section>
    </main>
  );
}
