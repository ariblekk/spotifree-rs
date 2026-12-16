//! Lyrics enrichment.
//!
//! Spotify's own lyrics endpoint (`color-lyrics/v2`) answers `400` to anonymous
//! server-side callers, so lyrics come from public, keyless sources:
//!
//! lrc.red, BiniLyrics, BetterLyrics and LyricsPlus run concurrently, in that
//! priority order: prefer word-sync, then line-sync. LRCLIB remains the fallback.
//! Provider results without valid synced lyrics are discarded.
//! TTML and structured word timings are normalized to enhanced LRC, preserving
//! the existing response contract. Published lyrics are handled before this client.
//!
//! Either way a miss degrades to `None`, never an error.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

const LRC_RED_SONG: &str = "https://lrc.red/s";
const LRCLIB_GET: &str = "https://lrclib.net/api/get";
const LRCLIB_SEARCH: &str = "https://lrclib.net/api/search";
const USER_AGENT: &str = "spotifree-rs/0.1.0 (+https://github.com/ariblekk/spotifree-rs)";

/// Seconds of slack allowed when matching an LRCLIB duration.
const DURATION_TOLERANCE: f64 = 4.0;

/// What `GET /v1/track/{id}/lyrics` returns.
#[derive(Debug, Clone, Default, Serialize)]
pub struct TrackExtras {
    /// From Spotify's protobuf metadata; `None` when unavailable.
    pub isrc: Option<String>,
    pub lyrics: Option<Lyrics>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Lyrics {
    /// `plain`, `synced` or `instrumental`.
    pub kind: String,
    /// Provider name, e.g. `lrc.red`.
    pub source: String,
    pub instrumental: bool,
    /// Plain lyrics with the original line breaks.
    pub plain: Option<String>,
    /// LRC document when the provider has time-synced lyrics.
    pub synced: Option<String>,
}

impl Lyrics {
    /// Parse an administrator-uploaded UTF-8 text/LRC document.
    pub fn from_local(text: &str, synced: bool) -> Result<Self, &'static str> {
        if text.is_empty() || text.len() > 256 * 1024 || text.contains('\0') {
            return Err("lyrics must be nonempty UTF-8 text up to 256 KiB");
        }
        let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
        if synced && !has_timestamp(&text) {
            return Err("LRC file must contain timestamps such as [00:12.34]");
        }
        let plain = if synced {
            to_plain(&text)
        } else {
            text.trim().to_string()
        };
        if plain.is_empty() {
            return Err("lyrics contain no text");
        }
        Ok(Self {
            kind: if synced { "synced" } else { "plain" }.into(),
            source: "upload".into(),
            instrumental: false,
            plain: Some(plain),
            synced: synced.then_some(text),
        })
    }

    /// True when there is nothing to render.
    pub fn is_empty(&self) -> bool {
        self.instrumental || (self.plain.is_none() && self.synced.is_none())
    }
}

/// Track hints used to build the provider query.
#[derive(Debug, Clone, Default)]
pub struct TrackHints {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_secs: Option<u64>,
    /// Enables the exact, ISRC-keyed lrc.red lookup.
    pub isrc: Option<String>,
}

impl TrackHints {
    /// Build hints from a pathfinder payload. Accepts either the `trackUnion`
    /// itself or the surrounding `{ "trackUnion": ... }` object.
    pub fn from_track_union(union: &Value) -> Self {
        let union = union.get("trackUnion").unwrap_or(union);

        let artist = union
            .pointer("/firstArtist/items/0/profile/name")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_default();

        let duration_secs = union
            .pointer("/duration/totalMilliseconds")
            .and_then(Value::as_u64)
            .map(|ms| ms.div_ceil(1000));

        Self {
            title: union
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            artist,
            album: union
                .pointer("/albumOfTrack/name")
                .and_then(Value::as_str)
                .map(str::to_string),
            duration_secs,
            isrc: None,
        }
    }

    /// Same hints, but able to use the ISRC-keyed provider.
    pub fn with_isrc(mut self, isrc: Option<String>) -> Self {
        self.isrc = isrc;
        self
    }

    fn is_usable(&self) -> bool {
        !self.title.trim().is_empty() && !self.artist.trim().is_empty()
    }
}

/// Lyrics client. Cheap to clone: the inner `reqwest::Client` owns the pool.
#[derive(Clone)]
pub struct Provider {
    http: reqwest::Client,
}

impl Provider {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .gzip(true)
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                let url = attempt.url();
                // BiniLyrics currently redirects to lrc.red/api/v1. No arbitrary hosts.
                if attempt.previous().len() < 3
                    && url.scheme() == "https"
                    && url.host_str() == Some("lrc.red")
                    && url.port_or_known_default() == Some(443)
                    && url.username().is_empty()
                    && url.password().is_none()
                {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }))
            .timeout(Duration::from_secs(4))
            .build()
            .unwrap_or_default();

        Self { http }
    }

    /// Four bounded parallel lookups; quality first, provider order breaks ties.
    pub async fn lyrics(&self, hints: &TrackHints) -> Option<Lyrics> {
        let (red, bini, better, plus) = tokio::join!(
            tokio::time::timeout(Duration::from_secs(10), self.lrc_red(hints)),
            tokio::time::timeout(Duration::from_secs(10), self.bini(hints)),
            tokio::time::timeout(Duration::from_secs(10), self.better(hints)),
            tokio::time::timeout(Duration::from_secs(10), self.lyrics_plus(hints)),
        );
        let results = [
            red.ok().flatten(),
            bini.ok().flatten(),
            better.ok().flatten(),
            plus.ok().flatten(),
        ];
        if let Some(found) = best_synced(&results) {
            return Some(found.clone());
        }
        self.lrclib(hints).await
    }

    async fn bini(&self, hints: &TrackHints) -> Option<Lyrics> {
        if !hints.is_usable() {
            return None;
        }
        let mut request = self
            .http
            .get("https://lyrics-api.binimum.org/")
            .query(&[("track", &hints.title), ("artist", &hints.artist)]);
        if let Some(duration) = hints.duration_secs {
            request = request.query(&[("duration", duration)]);
        }
        let payload = self.get_json(request).await?;
        let mut hits: Vec<_> = payload
            .get("results")?
            .as_array()?
            .iter()
            .filter(|hit| matches_hit(hit, hints, "track_name", "artist_name"))
            .collect();
        hits.sort_by_key(|hit| {
            (
                hit.get("timing_type").and_then(Value::as_str) != Some("word"),
                (duration_delta(hit, hints) * 1000.0) as u64,
            )
        });
        for hit in hits.into_iter().take(2) {
            // Do not fetch arbitrary lyricsUrl values from an upstream response (SSRF).
            let isrc = hit
                .get("isrc")
                .or_else(|| hit.get("id"))
                .and_then(Value::as_str);
            if let Some(isrc) = isrc.filter(|value| is_isrc(value))
                && let Some(found) = self.red_document(isrc, "BiniLyrics").await
            {
                return Some(found);
            }
        }
        None
    }

    async fn better(&self, hints: &TrackHints) -> Option<Lyrics> {
        if !hints.is_usable() {
            return None;
        }
        for (url, source) in [
            ("https://lyrics-api.boidu.dev/getLyrics", "BetterLyrics"),
            (
                "https://lyrics-api.boidu.dev/qq/getLyrics",
                "BetterLyrics Portato",
            ),
        ] {
            let mut request = self
                .http
                .get(url)
                .query(&[("s", &hints.title), ("a", &hints.artist)]);
            if let Some(duration) = hints.duration_secs {
                request = request.query(&[("d", duration)]);
            }
            if let Some(text) = self.request_text(request).await
                && let Some(found) = provider_document(&text, source)
            {
                return Some(found);
            }
        }
        None
    }

    async fn lyrics_plus(&self, hints: &TrackHints) -> Option<Lyrics> {
        if !hints.is_usable() {
            return None;
        }
        for mirror in [
            "https://lyricsplus.binimum.org",
            "https://lyricsplus.prjktla.my.id",
            "https://lyricsplus.atomix.one",
            "https://lyricsplus.prjktla.workers.dev",
            "https://lyricsplus-seven.vercel.app",
        ] {
            let request = self
                .http
                .get(format!("{mirror}/v2/lyrics/get"))
                .query(&[("title", &hints.title), ("artist", &hints.artist)]);
            if let Some(payload) = self.get_json(request).await
                && let Some(found) = plus_document(&payload)
            {
                return Some(found);
            }
        }
        None
    }

    async fn red_document(&self, isrc: &str, source: &str) -> Option<Lyrics> {
        for extension in ["ttml", "lrc"] {
            if let Some(text) = self
                .get_text(&format!("{LRC_RED_SONG}/{isrc}.{extension}"))
                .await
                && let Some(found) = provider_document(&text, source)
            {
                return Some(found);
            }
        }
        None
    }

    async fn get_json(&self, request: reqwest::RequestBuilder) -> Option<Value> {
        serde_json::from_str(&self.request_text(request).await?).ok()
    }

    /// LRCLIB's two-step lookup: exact match first, then a fuzzy search.
    async fn lrclib(&self, hints: &TrackHints) -> Option<Lyrics> {
        if !hints.is_usable() {
            return None;
        }

        if let Some(found) = self.lrclib_get(hints).await {
            return Some(found);
        }

        self.lrclib_search(hints).await
    }

    /// Prefer exact ISRC; search with validated metadata when unavailable.
    async fn lrc_red(&self, hints: &TrackHints) -> Option<Lyrics> {
        if let Some(isrc) = hints.isrc.as_deref().filter(|value| is_isrc(value))
            && let Some(found) = self.red_document(isrc, "lrc.red").await
        {
            return Some(found);
        }
        if !hints.is_usable() {
            return None;
        }
        let request = self
            .http
            .get("https://lrc.red/search.json")
            .query(&[("q", format!("{} {}", hints.title, hints.artist))]);
        if let Some(payload) = self.get_json(request).await
            && let Some(hits) = payload.get("hits").and_then(Value::as_array)
        {
            for hit in hits
                .iter()
                .take(5)
                .filter(|hit| matches_hit(hit, hints, "title", "artist"))
            {
                if let Some(isrc) = hit
                    .get("isrc")
                    .and_then(Value::as_str)
                    .filter(|value| is_isrc(value))
                    && let Some(found) = self.red_document(isrc, "lrc.red").await
                {
                    return Some(found);
                }
            }
        }
        None
    }

    async fn get_text(&self, url: &str) -> Option<String> {
        self.request_text(self.http.get(url)).await
    }

    async fn request_text(&self, request: reqwest::RequestBuilder) -> Option<String> {
        let mut response = request.send().await.ok()?;
        if !response.status().is_success() {
            return None;
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if bytes.len() + chunk.len() > 1024 * 1024 {
                return None;
            }
            bytes.extend_from_slice(&chunk);
        }
        String::from_utf8(bytes)
            .ok()
            .filter(|body| !body.trim().is_empty())
    }

    /// `GET /api/get` — exact match on artist + title + album + duration.
    async fn lrclib_get(&self, hints: &TrackHints) -> Option<Lyrics> {
        let mut request = self.http.get(LRCLIB_GET).query(&[
            ("artist_name", hints.artist.as_str()),
            ("track_name", hints.title.as_str()),
        ]);

        if let Some(album) = hints.album.as_deref().filter(|album| !album.is_empty()) {
            request = request.query(&[("album_name", album)]);
        }
        if let Some(seconds) = hints.duration_secs {
            request = request.query(&[("duration", seconds.to_string())]);
        }

        let response = request.send().await.ok()?;
        if !response.status().is_success() {
            return None;
        }

        let record: LrcLibRecord = response.json().await.ok()?;
        record.into_lyrics()
    }

    /// `GET /api/search` — closest duration wins. The records must still be the
    /// same song: same artist, and either the same title or the same duration,
    /// otherwise a cover by another singer would be served.
    async fn lrclib_search(&self, hints: &TrackHints) -> Option<Lyrics> {
        let mut request = self.http.get(LRCLIB_SEARCH).query(&[
            ("track_name", hints.title.as_str()),
            ("artist_name", hints.artist.as_str()),
        ]);

        if let Some(album) = hints.album.as_deref().filter(|album| !album.is_empty()) {
            request = request.query(&[("album_name", album)]);
        }

        let response = request.send().await.ok()?;
        if !response.status().is_success() {
            return None;
        }

        let mut records: Vec<LrcLibRecord> = response.json().await.ok()?;
        records.retain(|record| record.agrees_with(hints));
        if records.is_empty() {
            return None;
        }

        records.sort_by_key(|record| match (hints.duration_secs, record.duration) {
            (Some(wanted), Some(found)) => (1000.0 * (found - wanted as f64).abs()) as u64,
            _ => 0,
        });

        records.into_iter().find_map(LrcLibRecord::into_lyrics)
    }
}

impl Default for Provider {
    fn default() -> Self {
        Self::new()
    }
}

fn best_synced(results: &[Option<Lyrics>]) -> Option<&Lyrics> {
    results
        .iter()
        .flatten()
        .find(|lyrics| {
            lyrics.synced.as_deref().is_some_and(|text| {
                text.lines().any(|line| {
                    line.split('<').skip(1).any(|part| {
                        part.split_once('>')
                            .is_some_and(|(time, _)| is_timestamp(time))
                    })
                })
            })
        })
        .or_else(|| {
            results
                .iter()
                .flatten()
                .find(|lyrics| lyrics.synced.is_some())
        })
}

fn duration_delta(hit: &Value, hints: &TrackHints) -> f64 {
    match (
        hit.get("duration").and_then(Value::as_f64),
        hints.duration_secs,
    ) {
        (Some(found), Some(wanted)) if found > 0.0 => (found - wanted as f64).abs(),
        _ => 0.0,
    }
}

fn matches_hit(hit: &Value, hints: &TrackHints, title: &str, artist: &str) -> bool {
    normalize(hit.get(title).and_then(Value::as_str).unwrap_or_default()) == normalize(&hints.title)
        && normalize(hit.get(artist).and_then(Value::as_str).unwrap_or_default())
            == normalize(&hints.artist)
        && duration_delta(hit, hints) <= 8.0
}

fn provider_document(text: &str, source: &str) -> Option<Lyrics> {
    let text = text.trim().trim_start_matches('\u{feff}');
    let payload: Value;
    let text = if text.starts_with('{') || text.starts_with('[') && !has_timestamp(text) {
        payload = serde_json::from_str(text).ok()?;
        payload
            .get("ttml")
            .or_else(|| payload.get("lyrics"))?
            .as_str()?
            .trim()
    } else {
        text
    };
    let converted;
    let text = if text.starts_with('<') {
        converted = ttml_to_lrc(text)?;
        converted.as_str()
    } else {
        text
    };
    let plain = to_plain(text);
    if plain.is_empty() || plain.contains('\0') || !has_timestamp(text) {
        return None;
    }
    Some(Lyrics {
        kind: "synced".into(),
        source: source.into(),
        instrumental: false,
        plain: Some(plain),
        synced: Some(text.to_string()),
    })
}

fn lrc_time(ms: u64) -> String {
    format!(
        "{:02}:{:02}.{:03}",
        ms / 60_000,
        (ms / 1000) % 60,
        ms % 1000
    )
}

fn time_ms(value: &str) -> Option<u64> {
    let seconds = if let Some(ms) = value.strip_suffix("ms") {
        ms.parse::<f64>().ok()? / 1000.0
    } else {
        value
            .trim_end_matches('s')
            .split(':')
            .try_fold(0.0, |total, part| {
                let part: f64 = part.parse().ok()?;
                (part.is_finite() && part >= 0.0).then_some(total * 60.0 + part)
            })?
    };
    (seconds.is_finite() && (0.0..86_400.0).contains(&seconds))
        .then(|| (seconds * 1000.0).round() as u64)
}

fn ttml_to_lrc(text: &str) -> Option<String> {
    let doc = roxmltree::Document::parse(text).ok()?;
    if doc.root_element().tag_name().name() != "tt" {
        return None;
    }
    // ponytail: absolute TTML clock times only; add inherited/relative timing if a provider needs it.
    let mut lines = Vec::new();
    for line in doc.descendants().filter(|node| node.has_tag_name("p")) {
        let start = line.attribute("begin").and_then(time_ms).or_else(|| {
            line.descendants()
                .filter(|node| node.has_tag_name("span"))
                .find_map(|node| node.attribute("begin").and_then(time_ms))
        });
        let Some(start) = start else { continue };
        let mut out = format!("[{}]", lrc_time(start));
        for node in line.descendants().skip(1) {
            if node.has_tag_name("span") {
                if let Some(time) = node.attribute("begin").and_then(time_ms) {
                    out.push_str(&format!("<{}>", lrc_time(time)));
                }
            } else if node.has_tag_name("br") {
                out.push(' ');
            } else if node.is_text() {
                out.push_str(&node.text().unwrap_or_default().replace(['\r', '\n'], " "));
            }
        }
        if !to_plain(&out).is_empty() {
            lines.push(out);
        }
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

fn plus_document(payload: &Value) -> Option<Lyrics> {
    let mut lines = Vec::new();
    for line in payload.get("lyrics")?.as_array()? {
        let Some(time) = line
            .get("time")
            .and_then(Value::as_u64)
            .filter(|ms| *ms < 86_400_000)
        else {
            continue;
        };
        let mut out = format!("[{}]", lrc_time(time));
        if let Some(words) = line
            .get("syllabus")
            .and_then(Value::as_array)
            .filter(|words| !words.is_empty())
        {
            for word in words {
                let Some(text) = word.get("text").and_then(Value::as_str) else {
                    continue;
                };
                let time = word
                    .get("time")
                    .and_then(Value::as_u64)
                    .filter(|ms| *ms < 86_400_000)
                    .unwrap_or(time);
                out.push_str(&format!(
                    "<{}>{}",
                    lrc_time(time),
                    text.replace(['\r', '\n'], " ")
                ));
            }
        } else {
            out.push_str(
                &line
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .replace(['\r', '\n'], " "),
            );
        }
        if !to_plain(&out).is_empty() {
            lines.push(out);
        }
    }
    provider_document(&lines.join("\n"), "LyricsPlus")
}

fn is_isrc(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 12
        && bytes[0].is_ascii_uppercase()
        && bytes[1].is_ascii_uppercase()
        && bytes[2..5]
            .iter()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
        && bytes[5..].iter().all(u8::is_ascii_digit)
}

/// True when a document carries at least one `[mm:ss.xx]` marker.
fn has_timestamp(text: &str) -> bool {
    text.lines().any(|line| {
        let line = line.trim_start();
        line.starts_with('[')
            && line
                .find(']')
                .is_some_and(|end| is_timestamp(&line[1..end]))
    })
}

/// Drop `[mm:ss.xx]` prefixes, LRC header tags (`[ti:…]`) and enhanced-LRC
/// word markers (`<mm:ss.xx>`) so lyrics can be rendered as plain text.
fn to_plain(text: &str) -> String {
    text.lines()
        .map(|line| {
            let mut rest = line.trim_start();
            while rest.starts_with('[') {
                match rest.find(']') {
                    Some(end) if is_timestamp(&rest[1..end]) || is_tag(&rest[1..end]) => {
                        rest = rest[end + 1..].trim_start()
                    }
                    _ => break,
                }
            }

            drop_word_markers(rest).trim().to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

/// Enhanced LRC splits a line into per-word `<mm:ss.xx>` segments; keep only
/// the words.
fn drop_word_markers(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;

    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        match rest[start..].find('>') {
            Some(end) if is_timestamp(&rest[start + 1..start + end]) => {
                rest = &rest[start + end + 1..]
            }
            _ => {
                out.push('<');
                rest = &rest[start + 1..];
            }
        }
    }

    out.push_str(rest);
    out
}

fn is_timestamp(field: &str) -> bool {
    !field.is_empty()
        && field.contains(':')
        && field
            .chars()
            .all(|ch| ch.is_ascii_digit() || ch == ':' || ch == '.')
}

/// LRC header tag such as `ti:Title` or `offset:0`.
fn is_tag(field: &str) -> bool {
    field.split_once(':').is_some_and(|(key, _)| {
        !key.is_empty() && key.chars().all(|ch| ch.is_ascii_alphabetic() || ch == '_')
    })
}

#[derive(Debug, Deserialize)]
struct LrcLibRecord {
    #[serde(rename = "trackName")]
    track: Option<String>,
    #[serde(rename = "artistName")]
    artist: Option<String>,
    #[serde(rename = "plainLyrics")]
    plain: Option<String>,
    #[serde(rename = "syncedLyrics")]
    synced: Option<String>,
    #[serde(default)]
    instrumental: bool,
    duration: Option<f64>,
}

impl LrcLibRecord {
    /// The same recording, or close enough to trust the lyrics.
    fn agrees_with(&self, hints: &TrackHints) -> bool {
        let artist = self.artist.as_deref().unwrap_or_default();
        if normalize(artist) != normalize(&hints.artist) {
            return false;
        }

        let title_matches =
            normalize(self.track.as_deref().unwrap_or_default()) == normalize(&hints.title);

        let duration_matches = match (hints.duration_secs, self.duration) {
            (Some(wanted), Some(found)) => (found - wanted as f64).abs() <= DURATION_TOLERANCE,
            _ => false,
        };

        title_matches || duration_matches
    }

    fn into_lyrics(self) -> Option<Lyrics> {
        if self.instrumental {
            return None;
        }
        let mut lyrics = provider_document(self.synced.as_deref()?, "LRCLIB")?;
        if let Some(plain) = self
            .plain
            .filter(|text| !text.trim().is_empty() && !text.contains('\0'))
        {
            lyrics.plain = Some(plain);
        }
        Some(lyrics)
    }
}

/// Lowercase, drop a trailing `(feat. …)` and keep only alphanumerics, so
/// `Menua Bersamamu (feat. Alma Ghinaya)` matches `menua bersamamu`.
fn normalize(value: &str) -> String {
    let lowered = value.to_lowercase();
    let base = match lowered.find('(') {
        Some(index) => &lowered[..index],
        None => lowered.as_str(),
    };

    base.chars()
        .filter(|ch| ch.is_alphanumeric())
        .collect::<String>()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn synced_selection_prefers_words_then_provider_order() {
        let line = || provider_document("[00:01.00]Hello world", "first");
        let word = |source| provider_document("[00:01.00]<00:01.00>Hello <00:01.50>world", source);
        assert_eq!(
            best_synced(&[line(), word("second"), word("third")])
                .unwrap()
                .source,
            "second"
        );
        assert_eq!(
            best_synced(&[None, line(), word("third")]).unwrap().source,
            "third"
        );
        assert_eq!(best_synced(&[line(), line()]).unwrap().source, "first");
        assert!(best_synced(&[provider_document("plain", "first"), None]).is_none());
    }

    #[test]
    fn ttml_preserves_word_times_and_decodes_xml() {
        let text = r#"<tt xmlns="http://www.w3.org/ns/ttml"><body><div><p begin="1:02.345"><span begin="62.345">Hello</span> <span begin="62500ms">&amp; world</span></p><p begin="65s">Next line</p></div></body></tt>"#;
        let lyrics = provider_document(text, "BiniLyrics").unwrap();
        assert_eq!(lyrics.plain.as_deref(), Some("Hello & world\nNext line"));
        assert_eq!(
            lyrics.synced.as_deref(),
            Some("[01:02.345]<01:02.345>Hello <01:02.500>& world\n[01:05.000]Next line")
        );
        assert_eq!(lyrics.kind, "synced");
        assert!(provider_document("<html><p>Error</p></html>", "test").is_none());
        assert!(provider_document("<!DOCTYPE html>bad gateway", "test").is_none());
        assert!(provider_document("{\"error\":\"not found\"}", "test").is_none());
        assert_eq!(time_ms("1:02:03.456"), Some(3_723_456));
        assert!(time_ms("NaN").is_none());
        assert!(time_ms("-1").is_none());
    }

    #[test]
    fn structured_lyrics_and_json_wrapped_ttml_keep_contract() {
        let payload = json!({"lyrics": [
            {"time": 62000, "text": "Hi there", "syllabus": [
                {"time": 62000, "text": "Hi "}, {"time": 62500, "text": "there"}
            ]},
            {"time": 64000, "text": "Next"},
            {"text": "Missing time is not synced"}
        ]});
        let lyrics = plus_document(&payload).unwrap();
        assert_eq!(lyrics.source, "LyricsPlus");
        assert_eq!(lyrics.plain.as_deref(), Some("Hi there\nNext"));
        assert_eq!(
            lyrics.synced.as_deref(),
            Some("[01:02.000]<01:02.000>Hi <01:02.500>there\n[01:04.000]Next")
        );
        assert!(plus_document(&json!({"lyrics": []})).is_none());
        let wrapped = json!({"ttml": "<tt><body><p begin=\"1s\">Test</p></body></tt>"});
        assert_eq!(
            provider_document(&wrapped.to_string(), "BetterLyrics")
                .unwrap()
                .kind,
            "synced"
        );
    }

    #[test]
    fn provider_search_rejects_wrong_recordings() {
        let hints = TrackHints {
            title: "Yellow".into(),
            artist: "Coldplay".into(),
            duration_secs: Some(269),
            ..Default::default()
        };
        assert!(matches_hit(
            &json!({"title": "Yellow", "artist": "Coldplay", "duration": 267}),
            &hints,
            "title",
            "artist"
        ));
        for hit in [
            json!({"title": "Yellow", "artist": "Cover band", "duration": 269}),
            json!({"title": "Another song", "artist": "Coldplay", "duration": 269}),
            json!({"title": "Yellow", "artist": "Coldplay", "duration": 412}),
        ] {
            assert!(!matches_hit(&hit, &hints, "title", "artist"));
        }
    }

    #[tokio::test]
    #[ignore = "live third-party services; run with cargo test live_word_providers -- --ignored --nocapture"]
    async fn live_word_providers() {
        let hints = TrackHints {
            title: "Yellow".into(),
            artist: "Coldplay".into(),
            duration_secs: Some(269),
            isrc: Some("GBAYE1600170".into()),
            ..Default::default()
        };
        let provider = Provider::new();
        let (red, bini, better, plus) = tokio::join!(
            provider.lrc_red(&hints),
            provider.bini(&hints),
            provider.better(&hints),
            provider.lyrics_plus(&hints)
        );
        for (source, lyrics) in [
            ("BiniLyrics", bini),
            ("lrc.red", red),
            ("BetterLyrics", better),
            ("LyricsPlus", plus),
        ] {
            let lyrics = lyrics.unwrap_or_else(|| panic!("{source}: no lyrics"));
            assert_eq!(lyrics.kind, "synced", "{source}");
            assert!(best_synced(&[Some(lyrics.clone())]).is_some(), "{source}");
            assert!(
                lyrics
                    .plain
                    .as_deref()
                    .is_some_and(|text| text.contains("Look")),
                "{source}"
            );
            println!("{source}: enhanced LRC OK");
        }
    }

    #[test]
    fn hints_come_from_track_union() {
        // The handler passes the full `data` object, so the wrapper is unwrapped.
        let data = json!({
            "trackUnion": {
                "name": "golfing",
                "duration": {"totalMilliseconds": 149495},
                "firstArtist": {"items": [{"profile": {"name": "wester bunny"}}]},
                "albumOfTrack": {"name": "golfing"}
            }
        });

        let hints = TrackHints::from_track_union(&data);
        assert_eq!(hints.title, "golfing");
        assert_eq!(hints.artist, "wester bunny");
        assert_eq!(hints.album.as_deref(), Some("golfing"));
        // 149_495ms rounds up to 150s, same as the web player's display.
        assert_eq!(hints.duration_secs, Some(150));
        assert_eq!(hints.isrc, None);
    }

    #[test]
    fn isrc_accepts_only_the_standard_shape() {
        assert!(is_isrc("IDB832600861"));
        assert!(!is_isrc("idb832600861"));
        assert!(!is_isrc("IDB83260086"));
        assert!(!is_isrc("1DB832600861"));
        assert!(!is_isrc("IDB83260086X"));
    }

    #[test]
    fn timestamps_and_header_tags_leave_plain_lines() {
        let lrc = "[ti:Menua Bersamamu]\n[00:20.75]Maafkan diriku yang salah\n[01:07.93]Takkan pergi\n[03:19.66]\n";

        assert_eq!(to_plain(lrc), "Maafkan diriku yang salah\nTakkan pergi");
        assert!(has_timestamp(lrc));
        assert!(!has_timestamp("[ti:x]\nplain line"));
    }

    #[test]
    fn word_markers_are_dropped_too() {
        let enhanced =
            "[00:33.52]<00:33.52>Look <00:33.84>at <00:34.16>the <00:34.46>stars <00:35.79>\n";
        assert_eq!(to_plain(enhanced), "Look at the stars");
        // A stray `<` that is not a timestamp is kept verbatim.
        assert_eq!(drop_word_markers("a < b"), "a < b");
    }

    #[test]
    fn unsynced_provider_results_are_dropped() {
        for text in [
            "Plain lyrics",
            "[ti:Title]\nPlain lyrics",
            "[00:01.00]",
            "<tt><body><p>No timing</p></body></tt>",
        ] {
            assert!(provider_document(text, "test").is_none());
        }
        for synced in [None, Some("Plain lyrics".into())] {
            assert!(
                LrcLibRecord {
                    track: None,
                    artist: None,
                    plain: Some("Plain lyrics".into()),
                    synced,
                    instrumental: false,
                    duration: None,
                }
                .into_lyrics()
                .is_none()
            );
        }
    }

    #[test]
    fn normalization_ignores_features_and_punctuation() {
        assert_eq!(
            normalize("Menua Bersamamu (feat. Alma Ghinaya)"),
            normalize("Menua Bersamamu")
        );
        assert_eq!(normalize("Yellow"), normalize("yellow"));
    }

    #[test]
    fn lrclib_records_need_the_same_artist() {
        let hints = TrackHints {
            title: "Menua Bersamamu (feat. Alma Ghinaya)".into(),
            artist: "Ari Haryanto".into(),
            duration_secs: Some(213),
            ..TrackHints::default()
        };

        let cover = LrcLibRecord {
            track: Some("Menua Bersamamu".into()),
            artist: Some("Tri Suaka".into()),
            plain: Some("a".into()),
            synced: None,
            instrumental: false,
            duration: Some(252.0),
        };
        assert!(!cover.agrees_with(&hints));

        let same = LrcLibRecord {
            track: Some("Menua Bersamamu".into()),
            artist: Some("Ari Haryanto".into()),
            plain: Some("a".into()),
            synced: None,
            instrumental: false,
            duration: Some(252.0),
        };
        assert!(same.agrees_with(&hints));
    }

    #[test]
    fn records_are_reported_by_kind() {
        let synced = LrcLibRecord {
            track: None,
            artist: None,
            plain: Some("a\nb".into()),
            synced: Some("[00:01.00] a".into()),
            instrumental: false,
            duration: Some(120.0),
        }
        .into_lyrics()
        .expect("synced lyrics are valid");

        assert_eq!(synced.kind, "synced");
        assert!(!synced.is_empty());

        let instrumental = LrcLibRecord {
            track: None,
            artist: None,
            plain: None,
            synced: None,
            instrumental: true,
            duration: Some(120.0),
        }
        .into_lyrics();

        assert!(instrumental.is_none());
    }

    #[test]
    fn records_without_text_are_dropped() {
        let lyrics = LrcLibRecord {
            track: None,
            artist: None,
            plain: Some("   ".into()),
            synced: None,
            instrumental: false,
            duration: None,
        }
        .into_lyrics();

        assert!(lyrics.is_none());
    }
}
