//! MusicBrainz, over its JSON web service.
//!
//! The service allows one request per second per client and rejects anonymous
//! user agents, so every request goes through one gate and carries a name and
//! contact. It also has a global budget shared by every client, reported in
//! `X-RateLimit-*` headers; when that runs dry everyone is refused, however
//! politely they ask. So the gate paces itself: refusals widen the spacing,
//! successes relax it, and a nearly spent budget is waited out until it
//! resets. Refusals, server errors and dropped connections are retried for a
//! short while; a service still refusing after that is reported unavailable,
//! and the client rests, failing requests at once without asking, until the
//! last wait (its `Retry-After`, when it gave one) has passed, or longer when
//! it has given up again since its last success: each give-up in a row
//! doubles the rest, from half a minute to ten. A caller queueing many
//! requests behind one outage hears about it in seconds rather than each
//! waiting out its own round of retries, and an outage that outlasts a rest
//! is asked about less and less often.
//!
//! Under load MusicBrainz also sheds searches across the whole service: a
//! 503 in its `search` rate-limit zone with `Retry-After: 0`. That says
//! nothing about this client's budget, so it does not widen the spacing, is
//! retried after a few seconds, and rests only searches: lookups by id, which
//! are not shed, go on.

use std::time::Duration;

use serde::Deserialize;
use tokio::sync::Mutex;
use tokio::time::Instant;

pub use crate::progress::Wait;

const BASE: &str = "https://musicbrainz.org/ws/2";
const SPACING: Duration = Duration::from_millis(1100);
const MAX_SPACING: Duration = Duration::from_secs(10);
const ATTEMPTS: u32 = 5;
/// How far after its first attempt a request may still try a refusing
/// service before it is reported unavailable. Longer than the client's
/// timeout, so a request that timed out is tried again.
const PATIENCE: Duration = Duration::from_secs(45);
const TIMEOUT: Duration = Duration::from_secs(30);
/// The longest `Retry-After` taken at its word.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(600);
/// The least rest after giving up, doubled for each give-up in a row.
const REST: Duration = Duration::from_secs(30);
const MAX_REST: Duration = Duration::from_secs(600);

#[derive(Debug, thiserror::Error)]
pub enum MbError {
    #[error("MusicBrainz request failed: {0}")]
    Http(#[from] reqwest::Error),
    #[error("MusicBrainz is refusing requests (HTTP {0}) and did not recover")]
    Unavailable(u16),
    #[error("MusicBrainz sent something unreadable: {0}")]
    Decode(String),
    #[error("MusicBrainz was unavailable moments ago; not asking it again for {0} s")]
    Resting(u64),
}

pub struct MusicBrainz {
    http: reqwest::Client,
    base: String,
    gate: Mutex<Gate>,
    /// Kept apart from the gate, which a request holds through its retries,
    /// so reading them never waits on MusicBrainz.
    stats: std::sync::Mutex<Stats>,
    /// Responses kept on disk. Releases barely change and a retried import
    /// asks for the same ones again, so a cache is most of what stands
    /// between an import and the rate limit.
    cache: Option<crate::cache::Cache>,
}

const RELEASE_TTL: Duration = Duration::from_secs(7 * 24 * 3600);
const SEARCH_TTL: Duration = Duration::from_secs(24 * 3600);

impl MusicBrainz {
    pub fn new(contact: &str) -> Self {
        Self::with_base(BASE, contact)
    }

    pub fn with_base(base: &str, contact: &str) -> Self {
        let agent = format!("sift/{} ( {contact} )", env!("CARGO_PKG_VERSION"));
        Self {
            http: reqwest::Client::builder()
                .user_agent(agent)
                .timeout(TIMEOUT)
                .build()
                .expect("static client config"),
            base: base.trim_end_matches('/').to_string(),
            gate: Mutex::new(Gate::default()),
            stats: std::sync::Mutex::new(Stats::default()),
            cache: None,
        }
    }

    /// What this client has asked of MusicBrainz, and the service's budget
    /// as it last reported it.
    pub fn stats(&self) -> Stats {
        *self.stats.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Keep responses under `dir`.
    pub fn with_cache(mut self, dir: std::path::PathBuf) -> Self {
        self.cache = Some(crate::cache::Cache::new(dir, "mb-", true, RELEASE_TTL));
        self
    }

    async fn get<T: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<T, MbError> {
        let ttl = if path.starts_with("release/") {
            RELEASE_TTL
        } else {
            SEARCH_TTL
        };
        let cached = self.cache.as_ref().map(|c| (c, c.path(path, query)));
        if let Some((cache, file)) = &cached
            && let Some(body) = cache.read(file, ttl).await
            && let Ok(v) = serde_json::from_slice(&body)
        {
            return Ok(v);
        }
        let body: bytes::Bytes = self.fetch(path, query).await?;
        let value = serde_json::from_slice(&body).map_err(|e| MbError::Decode(e.to_string()))?;
        if let Some((cache, file)) = cached {
            cache.write(&file, &body).await;
        }
        Ok(value)
    }

    async fn fetch(&self, path: &str, query: &[(&str, &str)]) -> Result<bytes::Bytes, MbError> {
        // The gate is held from the first wait to the response's headers,
        // retries included, so a refusal slows every request from here and
        // not just this one. The body is read after it is let go: the
        // service counts requests, and a slow body need not hold up the next.
        let resp = self.send(path, query).await?;
        Ok(resp.error_for_status()?.bytes().await?)
    }

    async fn send(&self, path: &str, query: &[(&str, &str)]) -> Result<reqwest::Response, MbError> {
        let search = query.iter().any(|(k, _)| *k == "query");
        let mut gate = self.gate.lock().await;
        if let Some(left) = gate.resting(search) {
            return Err(MbError::Resting(left.as_secs().max(1)));
        }
        let started = Instant::now();
        let mut attempt = 0;
        loop {
            let paused = gate.announce();
            gate.wait().await;
            if paused {
                crate::progress::resume();
            }
            let sent = self
                .http
                .get(format!("{}/{path}", self.base))
                .query(query)
                .query(&[("fmt", "json")])
                .send()
                .await;
            {
                let mut stats = self.stats.lock().unwrap_or_else(|e| e.into_inner());
                stats.requests += 1;
                match &sent {
                    Ok(resp) if retryable(resp.status()) => stats.refused += 1,
                    Ok(resp) => {
                        if let Some(budget) = budget(resp.headers()) {
                            stats.budget = Some(budget);
                        }
                    }
                    Err(_) => stats.refused += 1,
                }
            }
            attempt += 1;
            let backoff = jitter(Duration::from_secs(1u64 << attempt.min(5)));
            let (wait, why, failure) = match sent {
                Ok(resp) if retryable(resp.status()) => {
                    let status = resp.status().as_u16();
                    let headers = resp.headers();
                    let shed = headers
                        .get("x-ratelimit-zone")
                        .is_some_and(|z| z.as_bytes().eq_ignore_ascii_case(b"search"));
                    // `Retry-After: 0` asks for no wait at all; a short,
                    // jittered one keeps clients refused together apart.
                    let wait = match headers
                        .get(reqwest::header::RETRY_AFTER)
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.trim().parse::<u64>().ok())
                    {
                        Some(secs) if secs > 0 => Duration::from_secs(secs),
                        _ => backoff,
                    };
                    let why = if shed {
                        Wait::Shed
                    } else {
                        Wait::Refused(status)
                    };
                    (wait, why, MbError::Unavailable(status))
                }
                Ok(resp) => {
                    gate.succeeded(resp.headers(), search);
                    return Ok(resp);
                }
                Err(e) if e.is_timeout() || e.is_connect() => {
                    (backoff, Wait::Unreachable, MbError::Http(e))
                }
                Err(e) => return Err(e.into()),
            };
            gate.refused(wait.clamp(Duration::from_secs(1), MAX_RETRY_AFTER), why);
            let next_try = gate
                .next
                .map_or(Duration::ZERO, |n| n.saturating_duration_since(started));
            if attempt >= ATTEMPTS || next_try > PATIENCE {
                gate.rest(why == Wait::Shed);
                return Err(failure);
            }
        }
    }

    /// Releases matching an artist and album title, best first.
    pub async fn search_releases(
        &self,
        artist: &str,
        album: &str,
        limit: usize,
    ) -> Result<Vec<ReleaseHit>, MbError> {
        let artist = various(artist);
        let mut query = format!("release:\"{}\"", lucene(album));
        if !artist.is_empty() {
            query.push_str(&format!(" AND artist:\"{}\"", lucene(artist)));
        }
        self.search(&query, limit).await
    }

    /// Releases with this exact title by an artist sharing any word with
    /// `artist`, best first: for a credit the tags spell differently, such
    /// as "x" where MusicBrainz has "×", which the phrase in
    /// [`Self::search_releases`] misses.
    pub async fn search_releases_loosely(
        &self,
        artist: &str,
        album: &str,
        limit: usize,
    ) -> Result<Vec<ReleaseHit>, MbError> {
        // Normalised, so no operator ("AND" is lower-cased) or other Lucene
        // syntax reaches the query; words most credits share would let any
        // artist in, and a credit of nothing else searches nothing.
        let normalised = crate::matching::normalise(various(artist));
        let words: Vec<&str> = normalised
            .split(' ')
            .filter(|w| w.chars().count() > 1 && !matches!(*w, "and" | "of" | "the"))
            .collect();
        if words.is_empty() {
            return Ok(Vec::new());
        }
        let query = format!(
            "release:\"{}\" AND artist:({})",
            lucene(album),
            words.join(" ")
        );
        self.search(&query, limit).await
    }

    async fn search(&self, query: &str, limit: usize) -> Result<Vec<ReleaseHit>, MbError> {
        let limit = limit.to_string();
        let found: SearchResults = self
            .get("release", &[("query", query), ("limit", &limit)])
            .await?;
        Ok(found.releases)
    }

    /// [`Release::genres`] for a release looked up by id.
    pub async fn genres(&self, release_id: &str) -> Result<Vec<String>, MbError> {
        Ok(self.release(release_id).await?.genres())
    }

    /// A release with its tracks, and what [`crate::classical`] needs to
    /// credit it: its genres, each recording's performers and works, and
    /// each work's composers. All of it comes in this one request, so a
    /// release costs one request against the rate limit however it is
    /// credited.
    ///
    /// On a release of more than about 500 tracks MusicBrainz answers
    /// without the recordings' relationships, every track still present, so
    /// such a box set is tagged as any other release. Should the full lookup
    /// time out or come back unreadable, the release is asked for again
    /// without the relationships, so the import goes ahead uncredited.
    pub async fn release(&self, id: &str) -> Result<Release, MbError> {
        const LEAN: &str = "recordings+artist-credits+release-groups+media+labels+genres";
        let path = format!("release/{id}");
        let full = format!("{LEAN}+recording-level-rels+work-rels+work-level-rels+artist-rels");
        match self.get(&path, &[("inc", &full)]).await {
            Err(MbError::Decode(_)) => self.get(&path, &[("inc", LEAN)]).await,
            Err(MbError::Http(e)) if e.is_timeout() => self.get(&path, &[("inc", LEAN)]).await,
            found => found,
        }
    }

    /// The year of the release group MusicBrainz has for an artist and
    /// album, for an as-is import whose own files carry no date: the first
    /// result whose title and artist credit match exactly, else none.
    pub async fn release_group_year(
        &self,
        artist: &str,
        album: &str,
    ) -> Result<Option<String>, MbError> {
        let query = format!(
            "releasegroup:\"{}\" AND artist:\"{}\"",
            lucene(album),
            lucene(artist)
        );
        let found: ReleaseGroupSearchResults = self
            .get("release-group", &[("query", &query), ("limit", "5")])
            .await?;
        let norm = |s: &str| s.trim().to_lowercase();
        Ok(found
            .release_groups
            .into_iter()
            .find(|g| {
                norm(&g.title) == norm(album)
                    && norm(&credit_name(&g.artist_credit)) == norm(artist)
            })
            .and_then(|g| g.first_release_date))
    }
}

/// "future garage" as "Future Garage", keeping the acronyms genre names
/// use in capitals ("UK Garage", "IDM"), and "drum and bass" as "Drum &
/// Bass", the spelling libraries tagged by other tools already use.
fn title_case(name: &str) -> String {
    const UPPER: &[&str] = &["uk", "us", "idm", "ebm", "edm", "dnb", "r&b", "rnb", "ost"];
    name.split(' ')
        .enumerate()
        .map(|(i, w)| {
            if w == "and" {
                "&".to_string()
            } else if i > 0 && ["of", "the", "n"].contains(&w) {
                w.to_string()
            } else if UPPER.contains(&w) {
                w.to_uppercase()
            } else {
                w.split('-')
                    .map(|p| {
                        let mut c = p.chars();
                        c.next()
                            .map(|f| f.to_uppercase().chain(c).collect())
                            .unwrap_or_default()
                    })
                    .collect::<Vec<String>>()
                    .join("-")
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Debug)]
struct Gate {
    next: Option<Instant>,
    spacing: Duration,
    /// Until when requests fail without being sent, after one gave up.
    resting: Option<Instant>,
    /// The same for searches alone, after a shed search gave up.
    resting_searches: Option<Instant>,
    /// Give-ups since the last success, and of shed searches since the last
    /// search answered: each lengthens the next rest.
    gave_up: u32,
    gave_up_searches: u32,
    /// Why the gate holds the next request back.
    why: Wait,
}

impl Default for Gate {
    fn default() -> Self {
        Self {
            next: None,
            spacing: SPACING,
            resting: None,
            resting_searches: None,
            gave_up: 0,
            gave_up_searches: 0,
            why: Wait::Pacing,
        }
    }
}

impl Gate {
    /// Report the wait before the next request when it is long enough to
    /// notice; whether it did.
    fn announce(&self) -> bool {
        let Some(left) = self
            .next
            .and_then(|n| n.checked_duration_since(Instant::now()))
            .filter(|left| *left >= Duration::from_secs(2))
        else {
            return false;
        };
        crate::progress::waiting(crate::progress::Stage::WaitingOnMusicBrainz {
            why: self.why,
            retry_in: left,
        });
        true
    }

    async fn wait(&self) {
        if let Some(t) = self.next {
            tokio::time::sleep_until(t).await;
        }
    }

    fn succeeded(&mut self, headers: &reqwest::header::HeaderMap, search: bool) {
        self.gave_up = 0;
        if search {
            self.gave_up_searches = 0;
        }
        self.spacing = self.spacing.mul_f64(0.9).max(SPACING);
        self.why = Wait::Pacing;
        let mut next = Instant::now() + self.spacing;
        if let Some(reset) = budget_reset(headers) {
            next = next.max(Instant::now() + reset);
        }
        self.next = Some(next);
    }

    /// A refusal widens the spacing, unless it was a shed search, which
    /// says nothing about this client's pace.
    fn refused(&mut self, wait: Duration, why: Wait) {
        if why != Wait::Shed {
            self.spacing = (self.spacing * 2).min(MAX_SPACING);
        }
        self.why = why;
        self.next = Some(Instant::now() + wait.max(self.spacing));
    }

    /// Fail requests unsent, or only searches, until the wait the last
    /// refusal set is over, or for [`REST`] doubled for each earlier
    /// give-up in a row, whichever is longer.
    fn rest(&mut self, searches: bool) {
        let (until, gave_up) = if searches {
            (&mut self.resting_searches, &mut self.gave_up_searches)
        } else {
            (&mut self.resting, &mut self.gave_up)
        };
        let rest = REST.saturating_mul(1 << (*gave_up).min(5)).min(MAX_REST);
        *gave_up += 1;
        let end = Instant::now() + rest;
        *until = Some(self.next.map_or(end, |n| n.max(end)));
    }

    /// How much of a rest is left for a request, a search or not.
    fn resting(&self, search: bool) -> Option<Duration> {
        let now = Instant::now();
        let left = |t: Option<Instant>| t.and_then(|t| t.checked_duration_since(now));
        let left = left(self.resting).max(left(self.resting_searches).filter(|_| search))?;
        (!left.is_zero()).then_some(left)
    }
}

/// `d` give or take a quarter, so clients refused together do not all
/// return together.
fn jitter(d: Duration) -> Duration {
    use std::hash::BuildHasher;
    let r = std::collections::hash_map::RandomState::new().hash_one(std::time::SystemTime::now());
    d.mul_f64(0.75 + (r % 1000) as f64 / 2000.0)
}

fn retryable(status: reqwest::StatusCode) -> bool {
    status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.is_server_error()
}

/// Counts of what a client has sent, for a caller showing them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    /// Requests sent, retries included; answers from the cache are not.
    pub requests: u64,
    /// Of those, refused or never answered.
    pub refused: u64,
    /// `(remaining, limit)` of the service's rate-limit budget, as the last
    /// answer that reported one gave it.
    pub budget: Option<(u64, u64)>,
}

fn budget(headers: &reqwest::header::HeaderMap) -> Option<(u64, u64)> {
    let num = |name: &str| -> Option<u64> { headers.get(name)?.to_str().ok()?.trim().parse().ok() };
    Some((num("x-ratelimit-remaining")?, num("x-ratelimit-limit")?))
}

/// How long until the global budget resets, when less than a twentieth of it
/// is left.
fn budget_reset(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let num = |name: &str| -> Option<u64> { headers.get(name)?.to_str().ok()?.trim().parse().ok() };
    let limit = num("x-ratelimit-limit")?;
    let remaining = num("x-ratelimit-remaining")?;
    let reset = num("x-ratelimit-reset")?;
    if remaining.saturating_mul(20) >= limit {
        return None;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    Some(Duration::from_secs(reset.saturating_sub(now).min(60)))
}

impl MbError {
    /// How long the client will refuse to ask, when this is a rest.
    pub fn resting_for(&self) -> Option<Duration> {
        match self {
            Self::Resting(secs) => Some(Duration::from_secs(*secs)),
            _ => None,
        }
    }

    /// Whether trying again later could succeed: the service was busy or
    /// unreachable, not wrong about what was asked.
    pub fn is_transient(&self) -> bool {
        match self {
            Self::Unavailable(_) | Self::Resting(_) => true,
            Self::Http(e) => e.is_timeout() || e.is_connect() || e.status().is_some_and(retryable),
            Self::Decode(_) => false,
        }
    }
}

/// Taggers abbreviate; MusicBrainz credits every compilation to one artist
/// spelled in full.
pub(crate) fn various(artist: &str) -> &str {
    match crate::matching::normalise(artist).as_str() {
        "va" | "v a" | "various" | "various artist" => "Various Artists",
        _ => artist,
    }
}

/// Escape the characters Lucene gives meaning to, so a title like
/// `AC/DC: Live!` is a phrase rather than syntax.
fn lucene(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if "+-&|!(){}[]^\"~*?:\\/".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[derive(Debug, Deserialize)]
struct SearchResults {
    #[serde(default)]
    releases: Vec<ReleaseHit>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ReleaseHit {
    pub id: String,
    #[serde(default)]
    pub score: u32,
    pub title: String,
    #[serde(default, rename = "track-count")]
    pub track_count: usize,
}

#[derive(Debug, Deserialize)]
struct ReleaseGroupSearchResults {
    #[serde(default, rename = "release-groups")]
    release_groups: Vec<ReleaseGroupHit>,
}

#[derive(Debug, Clone, Deserialize)]
struct ReleaseGroupHit {
    title: String,
    #[serde(rename = "first-release-date")]
    first_release_date: Option<String>,
    #[serde(rename = "artist-credit", default)]
    artist_credit: Vec<ArtistCredit>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ArtistCredit {
    pub name: String,
    #[serde(default)]
    pub joinphrase: String,
    pub artist: Artist,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Artist {
    pub id: String,
    pub name: String,
    /// "Tchaikovsky, Pyotr Ilyich": in Latin script whatever `name` is in.
    #[serde(rename = "sort-name", default)]
    pub sort_name: Option<String>,
    /// "Person", "Orchestra", "Choir"…, given on a relationship's artist.
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    /// Given on a release's credited artists.
    #[serde(default)]
    pub genres: Vec<Genre>,
}

impl Artist {
    /// The artist's name in Latin script: "Pyotr Ilyich Tchaikovsky", whom
    /// MusicBrainz names "Пётр Ильич Чайковский". `name` where it is in Latin
    /// script already, or no other is given.
    pub fn latin_name(&self) -> String {
        let latin = |s: &str| s.chars().any(|c| c.is_ascii_alphabetic());
        match self.sort_name.as_deref() {
            Some(sort) if !latin(&self.name) && latin(sort) => match sort.split_once(", ") {
                Some((family, given)) => format!("{given} {family}"),
                None => sort.to_string(),
            },
            _ => self.name.clone(),
        }
    }
}

/// "Artist A feat. Artist B", as the credit reads.
pub fn credit_name(credits: &[ArtistCredit]) -> String {
    credits
        .iter()
        .map(|c| format!("{}{}", c.name, c.joinphrase))
        .collect()
}

/// Each artist a credit names, by their own name rather than as credited
/// ("Frànçois & the Atlas Mountains" however the sleeve spells it), with
/// their id. The names are what files written by different releases agree
/// on.
pub fn credited(credits: &[ArtistCredit]) -> impl Iterator<Item = (String, String)> + '_ {
    credits
        .iter()
        .map(|c| (c.artist.name.clone(), c.artist.id.clone()))
}

#[derive(Debug, Clone, Deserialize)]
pub struct Release {
    pub id: String,
    pub title: String,
    pub date: Option<String>,
    pub country: Option<String>,
    pub status: Option<String>,
    pub disambiguation: Option<String>,
    #[serde(rename = "artist-credit", default)]
    pub artist_credit: Vec<ArtistCredit>,
    #[serde(rename = "release-group")]
    pub release_group: Option<ReleaseGroup>,
    #[serde(rename = "label-info", default)]
    pub label_info: Vec<LabelInfo>,
    #[serde(default)]
    pub media: Vec<Medium>,
    #[serde(default)]
    pub genres: Vec<Genre>,
    /// Discogs' own cover image, for a `discogs:`-sourced release; a
    /// MusicBrainz release has none, and its art comes from the Cover Art
    /// Archive instead.
    #[serde(default)]
    pub cover_url: Option<String>,
}

impl Release {
    /// Genres for the release, most voted first: its own, else its release
    /// group's (where MusicBrainz users mostly tag albums), else the
    /// credited artist's. At most three, and none with under a third of the
    /// top genre's votes ([`voted`]).
    pub fn genres(&self) -> Vec<String> {
        let group = self.release_group.as_ref().map(|g| g.genres.as_slice());
        let artist = self
            .artist_credit
            .first()
            .map(|c| c.artist.genres.as_slice());
        [Some(self.genres.as_slice()), group, artist]
            .into_iter()
            .flatten()
            .find(|g| !g.is_empty())
            .map(|g| {
                voted(g)
                    .into_iter()
                    .take(3)
                    .map(|g| title_case(&g.name))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The release group's types ([`ReleaseGroup::types`]), or, where it
    /// names none, the one its track lengths suggest ([`type_by_length`]).
    pub fn types(&self) -> Vec<String> {
        let types = self
            .release_group
            .as_ref()
            .map(ReleaseGroup::types)
            .unwrap_or_default();
        if !types.is_empty() {
            return types;
        }
        let lengths: Vec<_> = self
            .tracks()
            .map(|(_, t)| {
                std::time::Duration::from_millis(t.length.or(t.recording.length).unwrap_or(0))
            })
            .collect();
        vec![type_by_length(&lengths).to_string()]
    }

    pub fn artist(&self) -> String {
        credit_name(&self.artist_credit)
    }

    pub fn track_count(&self) -> usize {
        self.media
            .iter()
            .map(|m| m.tracks.len() + usize::from(m.pregap.is_some()))
            .sum()
    }

    /// Every track in order, each medium's pregap (position 0) first.
    pub fn tracks(&self) -> impl Iterator<Item = (&Medium, &ReleaseTrack)> {
        self.media
            .iter()
            .flat_map(|m| m.pregap.iter().chain(m.tracks.iter()).map(move |t| (m, t)))
    }

    /// The track's number counted through the whole release: a pregap is
    /// 0 and is not counted, so the tracks after it keep their numbers.
    pub fn overall_number(&self, index: usize) -> u32 {
        let mut n = 0;
        for (i, (_, t)) in self.tracks().enumerate() {
            if t.position != 0 {
                n += 1;
            }
            if i == index {
                return if t.position == 0 { 0 } else { n };
            }
        }
        n
    }

    pub fn is_compilation(&self) -> bool {
        self.artist_credit
            .first()
            .is_some_and(|c| c.artist.id == VARIOUS_ARTISTS)
    }
}

pub const VARIOUS_ARTISTS: &str = "89ad4ac3-39f7-470e-963a-56509c546377";

#[derive(Debug, Clone, Deserialize)]
pub struct ReleaseGroup {
    pub id: String,
    #[serde(rename = "first-release-date")]
    pub first_release_date: Option<String>,
    #[serde(rename = "primary-type")]
    pub primary_type: Option<String>,
    #[serde(rename = "secondary-types", default)]
    pub secondary_types: Vec<String>,
    #[serde(default)]
    pub genres: Vec<Genre>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Genre {
    pub name: String,
    /// How many MusicBrainz users tagged it.
    #[serde(default)]
    pub count: u32,
}

/// `genres` most voted first, without any that has under a third of the top
/// genre's votes, so one stray tag does not count.
pub fn voted(genres: &[Genre]) -> Vec<&Genre> {
    let mut sorted: Vec<&Genre> = genres.iter().collect();
    sorted.sort_by(|a, b| b.count.cmp(&a.count).then(a.name.cmp(&b.name)));
    let top = sorted.first().map_or(0, |g| g.count);
    sorted.retain(|g| g.count * 3 >= top);
    sorted
}

impl ReleaseGroup {
    /// The group's types as Picard writes them to `RELEASETYPE`: lower
    /// case, the primary type first. Empty when MusicBrainz gives no primary
    /// type.
    pub fn types(&self) -> Vec<String> {
        release_types(self.primary_type.as_deref(), &self.secondary_types)
    }
}

fn release_types(primary: Option<&str>, secondary: &[String]) -> Vec<String> {
    let Some(primary) = primary else {
        return Vec::new();
    };
    std::iter::once(primary)
        .chain(secondary.iter().map(String::as_str))
        .map(str::to_lowercase)
        .collect()
}

/// The type a release with no type of its own is taken to be, from its
/// tracks' lengths, by the rule the stores use: up to three tracks, none
/// over ten minutes and under half an hour in all, is a single; up to six
/// under half an hour is an EP; anything longer is an album.
pub fn type_by_length(lengths: &[std::time::Duration]) -> &'static str {
    let total: std::time::Duration = lengths.iter().sum();
    let half_hour = std::time::Duration::from_secs(30 * 60);
    let longest = lengths.iter().max().copied().unwrap_or_default();
    match lengths.len() {
        1..=3 if total < half_hour && longest < std::time::Duration::from_secs(10 * 60) => "single",
        1..=6 if total < half_hour => "ep",
        _ => "album",
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct LabelInfo {
    #[serde(rename = "catalog-number")]
    pub catalog_number: Option<String>,
    pub label: Option<Label>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Label {
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Medium {
    pub position: u32,
    pub format: Option<String>,
    /// A hidden track before track 1 (HTOA), which MusicBrainz lists
    /// apart from `tracks`, at position 0.
    #[serde(default)]
    pub pregap: Option<ReleaseTrack>,
    #[serde(default)]
    pub tracks: Vec<ReleaseTrack>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ReleaseTrack {
    pub id: String,
    pub position: u32,
    pub title: String,
    /// Milliseconds.
    pub length: Option<u64>,
    #[serde(rename = "artist-credit", default)]
    pub artist_credit: Vec<ArtistCredit>,
    pub recording: Recording,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Recording {
    pub id: String,
    pub length: Option<u64>,
    /// Its performers and the works it performs, when looked up with them.
    #[serde(default)]
    pub relations: Vec<Relation>,
}

/// A relationship to an artist or a work. Only the parts
/// [`crate::classical`] reads are kept.
#[derive(Debug, Clone, Deserialize)]
pub struct Relation {
    /// "performer", "instrument", "conductor", "performance", "composer"…
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub attributes: Vec<String>,
    pub artist: Option<Artist>,
    pub work: Option<Work>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Work {
    pub id: String,
    /// The work's own relationships: its composers among them.
    #[serde(default)]
    pub relations: Vec<Relation>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untyped_releases_are_typed_by_length() {
        let mins = |m: &[u64]| -> Vec<_> {
            m.iter()
                .map(|m| std::time::Duration::from_secs(m * 60))
                .collect()
        };
        assert_eq!(type_by_length(&mins(&[3])), "single");
        assert_eq!(type_by_length(&mins(&[4, 4, 5])), "single");
        assert_eq!(type_by_length(&mins(&[12])), "ep");
        assert_eq!(type_by_length(&mins(&[4, 4, 4, 4, 4])), "ep");
        assert_eq!(type_by_length(&mins(&[4; 7])), "album");
        assert_eq!(type_by_length(&mins(&[40])), "album");
    }

    #[test]
    fn group_types_read_as_picard_writes_them() {
        let g: ReleaseGroup = serde_json::from_str(
            r#"{"id":"x","primary-type":"Album","secondary-types":["Live","Compilation"]}"#,
        )
        .unwrap();
        assert_eq!(g.types(), ["album", "live", "compilation"]);
    }

    #[test]
    fn genre_names_are_title_cased_with_acronyms_kept() {
        assert_eq!(title_case("future garage"), "Future Garage");
        assert_eq!(title_case("uk garage"), "UK Garage");
        assert_eq!(title_case("lo-fi house"), "Lo-Fi House");
        assert_eq!(title_case("idm"), "IDM");
        assert_eq!(title_case("drum and bass"), "Drum & Bass");
        assert_eq!(title_case("music of the andes"), "Music of the Andes");
    }

    #[test]
    fn a_nearly_spent_budget_is_waited_out() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let headers = |remaining: u64| {
            let mut h = reqwest::header::HeaderMap::new();
            h.insert("x-ratelimit-limit", "1900".parse().unwrap());
            h.insert(
                "x-ratelimit-remaining",
                remaining.to_string().parse().unwrap(),
            );
            h.insert("x-ratelimit-reset", (now + 5).to_string().parse().unwrap());
            h
        };
        assert_eq!(budget_reset(&headers(1800)), None);
        let wait = budget_reset(&headers(10)).unwrap();
        assert!(wait <= Duration::from_secs(5) && wait >= Duration::from_secs(4));
        assert_eq!(budget_reset(&reqwest::header::HeaderMap::new()), None);
    }

    #[test]
    fn spacing_widens_on_refusal_and_relaxes_on_success() {
        let mut gate = Gate::default();
        for _ in 0..10 {
            gate.refused(Duration::from_secs(1), Wait::Shed);
        }
        assert_eq!(
            gate.spacing, SPACING,
            "a shed search is not this client's pace"
        );
        for _ in 0..10 {
            gate.refused(Duration::from_secs(1), Wait::Refused(503));
        }
        assert_eq!(gate.spacing, MAX_SPACING);
        for _ in 0..100 {
            gate.succeeded(&reqwest::header::HeaderMap::new(), false);
        }
        assert_eq!(gate.spacing, SPACING);
    }

    #[test]
    fn a_shed_search_rests_searches_and_not_lookups() {
        let mut gate = Gate::default();
        gate.refused(Duration::from_secs(5), Wait::Shed);
        gate.rest(true);
        assert!(gate.resting(true).is_some());
        assert!(gate.resting(false).is_none());
        gate.refused(Duration::from_secs(5), Wait::Refused(503));
        gate.rest(false);
        assert!(gate.resting(false).is_some());
    }

    fn secs(d: Option<Duration>) -> u64 {
        d.unwrap().as_secs_f64().round() as u64
    }

    #[test]
    fn each_give_up_in_a_row_rests_longer_until_a_success() {
        let mut gate = Gate::default();
        let rests: Vec<u64> = (0..7)
            .map(|_| {
                gate.refused(Duration::from_secs(1), Wait::Refused(503));
                gate.rest(false);
                secs(gate.resting(false))
            })
            .collect();
        assert_eq!(rests, [30, 60, 120, 240, 480, 600, 600]);
        gate.succeeded(&reqwest::header::HeaderMap::new(), false);
        gate.refused(Duration::from_secs(1), Wait::Refused(503));
        gate.rest(false);
        assert_eq!(secs(gate.resting(false)), 30);
    }

    #[test]
    fn a_long_retry_after_outlasts_the_rest() {
        let mut gate = Gate::default();
        gate.refused(Duration::from_secs(300), Wait::Refused(503));
        gate.rest(false);
        assert_eq!(secs(gate.resting(false)), 300);
    }

    #[test]
    fn a_lookup_answered_does_not_forgive_shed_searches() {
        let mut gate = Gate::default();
        gate.refused(Duration::from_secs(1), Wait::Shed);
        gate.rest(true);
        gate.succeeded(&reqwest::header::HeaderMap::new(), false);
        gate.refused(Duration::from_secs(1), Wait::Shed);
        gate.rest(true);
        assert_eq!(secs(gate.resting(true)), 60);
    }

    #[test]
    fn escapes_lucene_syntax() {
        assert_eq!(lucene("AC/DC: Live!"), "AC\\/DC\\: Live\\!");
    }

    #[test]
    fn decodes_a_release_lookup() {
        let json = r#"{"id":"r1","title":"Geogaddi","date":"2002-02-18","country":"GB",
          "artist-credit":[{"name":"Boards of Canada","joinphrase":"","artist":{"id":"a1","name":"Boards of Canada"}}],
          "release-group":{"id":"g1","first-release-date":"2002-02-18","primary-type":"Album"},
          "label-info":[{"catalog-number":"WARPCD101","label":{"name":"Warp"}}],
          "media":[{"position":1,"format":"CD","tracks":[
            {"id":"t1","position":1,"title":"Ready Lets Go","length":59000,"artist-credit":[],"recording":{"id":"rec1","length":59000}}]}]}"#;
        let r: Release = serde_json::from_str(json).unwrap();
        assert_eq!(r.artist(), "Boards of Canada");
        assert_eq!(r.track_count(), 1);
        assert_eq!(r.label_info[0].catalog_number.as_deref(), Some("WARPCD101"));
    }
}
