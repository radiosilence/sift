//! What has been written about an album: the opening of its Wikipedia
//! article, else its Last.fm wiki, else its Discogs notes.
//!
//! An album's Wikipedia article is found by identity: Wikidata records the
//! MusicBrainz release group each album item stands for, and answers for
//! [`BATCH`] release groups in one request, so a whole library is looked up
//! without asking MusicBrainz anything. Text about another record of the same
//! name is worse than none, so no source is searched by title alone. Last.fm
//! keys its pages by artist and album name, and an answer naming any other
//! artist or album is discarded. Discogs notes are read by Discogs id.
//!
//! Wikipedia needs no credentials. Last.fm needs an API key and Discogs a
//! personal access token; a source without its credential is not asked.

use std::collections::HashMap;
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;
use tokio::sync::Mutex;
use tokio::time::Instant;

/// Release groups [`Sources::items`] looks up in one round of requests.
pub const BATCH: usize = 50;

const TIMEOUT: Duration = Duration::from_secs(20);
/// Where text longer than this is cut, at the paragraph that crosses it.
const ENOUGH: usize = 1200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    Wikipedia,
    Lastfm,
    Discogs,
}

impl Source {
    pub fn name(self) -> &'static str {
        match self {
            Self::Wikipedia => "Wikipedia",
            Self::Lastfm => "Last.fm",
            Self::Discogs => "Discogs",
        }
    }
}

/// Plain text about an album, and the page it is from, which Wikipedia's and
/// Last.fm's licence asks to be linked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct About {
    pub text: String,
    pub url: String,
    pub source: Source,
}

/// What Wikidata holds about a release group.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Item {
    /// The English Wikipedia article's title.
    pub article: Option<String>,
    pub discogs_master: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscogsId {
    Master(u64),
    Release(u64),
}

/// An album as [`Sources::about`] looks it up: each source is asked only
/// where what identifies the album to it is known.
#[derive(Debug, Clone, Default)]
pub struct Album<'a> {
    /// As [`Sources::items`] answered for its release group.
    pub item: Item,
    pub artist: &'a str,
    pub title: &'a str,
    /// Used when the item names no Discogs master.
    pub discogs: Option<DiscogsId>,
}

/// What a lookup found. `about` is empty where no source has anything, or
/// where one that might have failed, which `problems` says.
#[derive(Debug, Default)]
pub struct Found {
    pub about: Option<About>,
    pub problems: Vec<AboutError>,
}

#[derive(Debug, thiserror::Error)]
pub enum AboutError {
    #[error("{service} request failed: {error}")]
    Http {
        service: &'static str,
        /// Without its URL, which carries Last.fm's API key.
        error: reqwest::Error,
    },
    #[error("{service} is refusing requests ({reason})")]
    Unavailable {
        service: &'static str,
        reason: String,
    },
    #[error("{service} rejected the request: {reason}")]
    Rejected {
        service: &'static str,
        reason: String,
    },
    #[error("{service} sent something unreadable: {reason}")]
    Decode {
        service: &'static str,
        reason: String,
    },
}

impl AboutError {
    /// Whether trying again later could succeed.
    pub fn is_transient(&self) -> bool {
        matches!(self, Self::Http { .. } | Self::Unavailable { .. })
    }
}

/// Where each service is reached.
#[derive(Debug, Clone)]
pub struct Bases {
    pub wikidata: String,
    pub wikipedia: String,
    pub lastfm: String,
    pub discogs: String,
}

impl Default for Bases {
    fn default() -> Self {
        Self {
            wikidata: "https://www.wikidata.org/w/api.php".into(),
            wikipedia: "https://en.wikipedia.org/w/api.php".into(),
            lastfm: "https://ws.audioscrobbler.com/2.0/".into(),
            discogs: "https://api.discogs.com".into(),
        }
    }
}

/// One service's requests, sent one at a time and no closer than `spacing`.
struct Pace {
    service: &'static str,
    spacing: Duration,
    next: Mutex<Option<Instant>>,
}

impl Pace {
    fn new(service: &'static str, spacing: Duration) -> Self {
        Self {
            service,
            spacing,
            next: Mutex::new(None),
        }
    }

    /// Sends `request`; `None` for a page that is not there.
    async fn send(&self, request: reqwest::RequestBuilder) -> Result<Option<Value>, AboutError> {
        let http = |e: reqwest::Error| AboutError::Http {
            service: self.service,
            error: e.without_url(),
        };
        let response = {
            let mut next = self.next.lock().await;
            if let Some(at) = *next {
                tokio::time::sleep_until(at).await;
            }
            let sent = request.send().await;
            *next = Some(Instant::now() + self.spacing);
            sent.map_err(http)?
        };
        let status = response.status();
        let body = response.bytes().await.map_err(http)?;
        // Last.fm explains its refusals in the body, whatever the status.
        let decoded = serde_json::from_slice::<Value>(&body);
        if let Ok(value) = &decoded
            && value.get("error").is_some()
        {
            return Ok(decoded.ok());
        }
        if status == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
            return Err(AboutError::Unavailable {
                service: self.service,
                reason: status.to_string(),
            });
        }
        if !status.is_success() {
            return Err(AboutError::Rejected {
                service: self.service,
                reason: status.to_string(),
            });
        }
        decoded.map(Some).map_err(|e| AboutError::Decode {
            service: self.service,
            reason: e.to_string(),
        })
    }
}

/// The services, each paced on its own. Reuse one for the process: the pace
/// is kept per instance.
pub struct Sources {
    http: reqwest::Client,
    bases: Bases,
    lastfm_key: Option<String>,
    discogs_token: Option<String>,
    wikidata: Pace,
    wikipedia: Pace,
    lastfm: Pace,
    discogs: Pace,
}

impl Sources {
    /// `user_agent` names the caller and how to reach them, as Wikimedia and
    /// Discogs ask of every client.
    pub fn new(user_agent: &str) -> Self {
        Self::with_bases(user_agent, Bases::default())
    }

    pub fn with_bases(user_agent: &str, bases: Bases) -> Self {
        Self {
            http: reqwest::Client::builder()
                .user_agent(user_agent)
                .timeout(TIMEOUT)
                .build()
                .expect("static client config"),
            bases,
            lastfm_key: None,
            discogs_token: None,
            wikidata: Pace::new("Wikidata", Duration::from_millis(500)),
            wikipedia: Pace::new("Wikipedia", Duration::from_millis(200)),
            lastfm: Pace::new("Last.fm", Duration::from_millis(250)),
            discogs: Pace::new("Discogs", Duration::from_millis(1050)),
        }
    }

    /// A blank key leaves Last.fm unasked.
    pub fn with_lastfm(mut self, api_key: &str) -> Self {
        self.lastfm_key = credential(api_key);
        self
    }

    /// A blank token leaves Discogs unasked.
    pub fn with_discogs(mut self, token: &str) -> Self {
        self.discogs_token = credential(token);
        self
    }

    /// The Wikidata item for each MusicBrainz release group that has one.
    /// Ids that are not UUIDs are passed over.
    pub async fn items(
        &self,
        release_groups: &[&str],
    ) -> Result<HashMap<String, Item>, AboutError> {
        let groups: Vec<String> = release_groups
            .iter()
            .filter(|id| is_uuid(id))
            .map(|id| id.to_ascii_lowercase())
            .collect();
        let mut found = HashMap::new();
        for batch in groups.chunks(BATCH) {
            self.batch(batch, &mut found).await?;
        }
        Ok(found)
    }

    async fn batch(
        &self,
        groups: &[String],
        found: &mut HashMap<String, Item>,
    ) -> Result<(), AboutError> {
        let statements: Vec<String> = groups.iter().map(|id| format!("P436={id}")).collect();
        let search = format!("haswbstatement:{}", statements.join("|"));
        let hits = self
            .wikidata_get(&[
                ("action", "query"),
                ("list", "search"),
                ("srsearch", &search),
                // An album can have more than one item.
                ("srlimit", "100"),
                ("srprop", ""),
            ])
            .await?;
        let ids: Vec<&str> = hits["query"]["search"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|hit| hit["title"].as_str())
            .collect();
        for ids in ids.chunks(BATCH) {
            let body = self
                .wikidata_get(&[
                    ("action", "wbgetentities"),
                    ("ids", &ids.join("|")),
                    ("props", "sitelinks|claims"),
                    ("sitefilter", "enwiki"),
                ])
                .await?;
            for entity in body["entities"]
                .as_object()
                .into_iter()
                .flat_map(|e| e.values())
            {
                let item = Item {
                    article: entity["sitelinks"]["enwiki"]["title"]
                        .as_str()
                        .map(String::from),
                    discogs_master: values(entity, "P1954").find_map(|id| id.parse().ok()),
                };
                for group in values(entity, "P436").map(str::to_ascii_lowercase) {
                    if !groups.contains(&group) {
                        continue;
                    }
                    let held: &mut Item = found.entry(group).or_default();
                    if held.article.is_none() {
                        held.article.clone_from(&item.article);
                    }
                    held.discogs_master = held.discogs_master.or(item.discogs_master);
                }
            }
        }
        Ok(())
    }

    async fn wikidata_get(&self, query: &[(&str, &str)]) -> Result<Value, AboutError> {
        // Posted: fifty release groups make a long address.
        let request = self
            .http
            .post(&self.bases.wikidata)
            .query(&[("format", "json")])
            .form(query);
        wikimedia(self.wikidata.service, self.wikidata.send(request).await?)
    }

    /// The first source with something to say: Wikipedia, Last.fm, Discogs.
    /// A source that fails does not keep the next from being asked.
    pub async fn about(&self, album: &Album<'_>) -> Found {
        let mut problems = Vec::new();
        if let Some(article) = &album.item.article {
            match self.wikipedia(article).await {
                Ok(None) => {}
                Ok(about) => return Found { about, problems },
                Err(e) => problems.push(e),
            }
        }
        match self.lastfm(album.artist, album.title).await {
            Ok(None) => {}
            Ok(about) => return Found { about, problems },
            Err(e) => problems.push(e),
        }
        let master = album.item.discogs_master.map(DiscogsId::Master);
        if let Some(id) = master.or(album.discogs) {
            match self.discogs(id).await {
                Ok(None) => {}
                Ok(about) => return Found { about, problems },
                Err(e) => problems.push(e),
            }
        }
        Found {
            about: None,
            problems,
        }
    }

    /// The opening of a Wikipedia article, by its title.
    pub async fn wikipedia(&self, article: &str) -> Result<Option<About>, AboutError> {
        let request = self.http.get(&self.bases.wikipedia).query(&[
            ("action", "query"),
            ("prop", "extracts|info"),
            ("inprop", "url"),
            ("exintro", "1"),
            ("explaintext", "1"),
            ("redirects", "1"),
            ("format", "json"),
            ("formatversion", "2"),
            ("titles", article),
        ]);
        let body = wikimedia(self.wikipedia.service, self.wikipedia.send(request).await?)?;
        let page = &body["query"]["pages"][0];
        Ok(about(
            page["extract"].as_str().unwrap_or_default(),
            page["fullurl"].as_str(),
            Source::Wikipedia,
        ))
    }

    /// An album's Last.fm wiki; nothing without an API key.
    pub async fn lastfm(&self, artist: &str, title: &str) -> Result<Option<About>, AboutError> {
        let Some(key) = &self.lastfm_key else {
            return Ok(None);
        };
        if artist.trim().is_empty() || title.trim().is_empty() {
            return Ok(None);
        }
        let request = self.http.get(&self.bases.lastfm).query(&[
            ("method", "album.getInfo"),
            ("artist", artist),
            ("album", title),
            ("autocorrect", "0"),
            ("api_key", key),
            ("format", "json"),
        ]);
        let service = self.lastfm.service;
        let Some(body) = self.lastfm.send(request).await? else {
            return Ok(None);
        };
        if let Some(code) = body["error"].as_i64() {
            let reason = body["message"].as_str().unwrap_or_default().to_string();
            return match code {
                // "Album not found".
                6 => Ok(None),
                // Operation failed, offline, try again, rate limited.
                8 | 11 | 16 | 29 => Err(AboutError::Unavailable { service, reason }),
                _ => Err(AboutError::Rejected { service, reason }),
            };
        }
        let album = &body["album"];
        let named = |field: &str, asked: &str| {
            album[field]
                .as_str()
                .is_some_and(|answered| folded(answered) == folded(asked))
        };
        if !named("artist", artist) || !named("name", title) {
            return Ok(None);
        }
        Ok(about(
            &lastfm_text(album["wiki"]["content"].as_str().unwrap_or_default()),
            album["url"].as_str(),
            Source::Lastfm,
        ))
    }

    /// The notes on a Discogs master or release; nothing without a token.
    pub async fn discogs(&self, id: DiscogsId) -> Result<Option<About>, AboutError> {
        #[derive(Deserialize, Default)]
        struct Page {
            #[serde(default)]
            notes: Option<String>,
            #[serde(default)]
            uri: Option<String>,
        }
        let Some(token) = &self.discogs_token else {
            return Ok(None);
        };
        let path = match id {
            DiscogsId::Master(id) => format!("masters/{id}"),
            DiscogsId::Release(id) => format!("releases/{id}"),
        };
        let request = self
            .http
            .get(format!(
                "{}/{path}",
                self.bases.discogs.trim_end_matches('/')
            ))
            .header(
                reqwest::header::AUTHORIZATION,
                format!("Discogs token={token}"),
            );
        let Some(body) = self.discogs.send(request).await? else {
            return Ok(None);
        };
        let page: Page = serde_json::from_value(body).map_err(|e| AboutError::Decode {
            service: self.discogs.service,
            reason: e.to_string(),
        })?;
        let Some(text) = page.notes.as_deref().and_then(discogs_text) else {
            return Ok(None);
        };
        Ok(about(&text, page.uri.as_deref(), Source::Discogs))
    }
}

fn credential(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

/// Wikimedia reports its own errors in a body sent with status 200.
fn wikimedia(service: &'static str, body: Option<Value>) -> Result<Value, AboutError> {
    let Some(body) = body else {
        return Ok(Value::Null);
    };
    let Some(error) = body.get("error") else {
        return Ok(body);
    };
    let reason = error["info"].as_str().unwrap_or("unexplained").to_string();
    Err(match error["code"].as_str() {
        Some("maxlag" | "ratelimited" | "readonly") => AboutError::Unavailable { service, reason },
        Some(code) if code.starts_with("internal_api_error") => {
            AboutError::Unavailable { service, reason }
        }
        _ => AboutError::Rejected { service, reason },
    })
}

/// The string values an entity's claims give a property.
fn values<'a>(entity: &'a Value, property: &str) -> impl Iterator<Item = &'a str> {
    entity["claims"][property]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|claim| claim["mainsnak"]["datavalue"]["value"].as_str())
}

/// Text with a page to credit it to; none where either is missing.
fn about(text: &str, url: Option<&str>, source: Source) -> Option<About> {
    let text = opening(text);
    let url = url.filter(|u| u.starts_with("https://"))?;
    (!text.is_empty()).then(|| About {
        text,
        url: url.to_string(),
        source,
    })
}

/// The paragraphs up to [`ENOUGH`], one to a line.
fn opening(text: &str) -> String {
    let mut out = String::new();
    for paragraph in text.lines().map(str::trim).filter(|p| !p.is_empty()) {
        if !out.is_empty() {
            if out.len() >= ENOUGH {
                break;
            }
            out.push('\n');
        }
        out.push_str(paragraph);
    }
    out
}

fn is_uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

/// Case, punctuation and spacing aside, for telling whether a name answered
/// is the name asked for. A name of punctuation alone keeps it.
fn folded(name: &str) -> String {
    let letters: String = name
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    if letters.is_empty() {
        name.trim().to_string()
    } else {
        letters
    }
}

/// Last.fm's wiki as plain text, without the link and licence notice it ends
/// every one with.
fn lastfm_text(html: &str) -> String {
    let body = html
        .rfind("<a href=\"https://www.last.fm")
        .filter(|at| html[*at..].contains("Read more on Last.fm"))
        .map_or(html, |at| &html[..at]);
    let mut text = String::with_capacity(body.len());
    let mut in_tag = false;
    for c in body.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            c if !in_tag => text.push(c),
            _ => {}
        }
    }
    // `&amp;` last, so that an escaped entity is not unescaped twice.
    text.replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#039;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Discogs notes without their markup. None where they refer to an artist,
/// label or release by number alone: the name is not in the text, which
/// would read with a hole in it.
fn discogs_text(notes: &str) -> Option<String> {
    let mut text = String::with_capacity(notes.len());
    let mut rest = notes;
    while let Some(open) = rest.find('[') {
        text.push_str(&rest[..open]);
        rest = &rest[open..];
        let Some(close) = rest.find(']') else { break };
        let tag = &rest[1..close];
        let lower = tag.to_ascii_lowercase();
        match lower.as_str() {
            "b" | "/b" | "i" | "/i" | "u" | "/u" | "url" | "/url" => {}
            t if t.starts_with("url=") => {}
            t if matches!(t.as_bytes().first(), Some(b'a' | b'l' | b'r' | b'm' | b'g')) => {
                let named = tag[1..].strip_prefix('=');
                let id = named.unwrap_or(&tag[1..]);
                if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                match named {
                    Some(name) => text.push_str(name),
                    None => text.push_str(&rest[..=close]),
                }
            }
            _ => text.push_str(&rest[..=close]),
        }
        rest = &rest[close + 1..];
    }
    text.push_str(rest);
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lastfm_text_loses_its_markup_and_licence_notice() {
        let html = "The <i>debut</i> &amp; only album, rated &lt;3. <a href=\"https://www.last.fm/music/A/B\">Read more on Last.fm</a>. User-contributed text is available under the Creative Commons By-SA License; additional terms may apply.";
        assert_eq!(
            lastfm_text(html).trim(),
            "The debut & only album, rated <3."
        );
    }

    #[test]
    fn discogs_markup_becomes_the_names_it_holds() {
        assert_eq!(
            discogs_text("[b]Recorded[/b] by [a=Steve Albini] for [l=Touch And Go], see [url=https://x.y]here[/url] [sic] [live]")
                .as_deref(),
            Some("Recorded by Steve Albini for Touch And Go, see here [sic] [live]")
        );
    }

    #[test]
    fn discogs_notes_naming_something_by_number_are_passed_over() {
        assert_eq!(discogs_text("Recorded by [a12345]."), None);
        assert_eq!(discogs_text("Reissue of [r=678]."), None);
    }

    #[test]
    fn an_unclosed_bracket_is_text() {
        assert_eq!(discogs_text("odd [b").as_deref(), Some("odd [b"));
    }

    #[test]
    fn names_match_whatever_their_punctuation() {
        assert_eq!(folded("Athen’s, France"), folded("athen's france"));
        assert_ne!(folded("Land"), folded("Landing"));
        assert_ne!(folded("÷"), folded("×"));
        assert_ne!(folded("!!!"), folded("???"));
    }

    #[test]
    fn long_text_ends_with_a_whole_paragraph() {
        let long = "a".repeat(ENOUGH);
        assert_eq!(opening(&format!("{long}\n\nb")), long);
        assert_eq!(opening(" one \n\n two "), "one\ntwo");
    }
}
