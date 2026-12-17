#![cfg(feature = "about")]

//! Album descriptions against a local server standing in for every service,
//! which answers by path and records what it was asked.

use std::sync::{Arc, Mutex};

use sift::about::{Album, Bases, DiscogsId, Item, Source, Sources};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const GROUP: &str = "d622ed70-ccc3-4658-8a0a-b7a2d577c28d";
const OTHER: &str = "0d70de7c-b0e2-446b-9201-929fa261e9dc";

type Asked = Arc<Mutex<Vec<String>>>;

/// Answers the first route whose text is in the request, else 404.
async fn serve(routes: Vec<(&'static str, u16, &'static str)>) -> (Bases, Asked) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let asked: Asked = Arc::default();
    let log = asked.clone();
    tokio::spawn(async move {
        loop {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 8192];
            let mut req = String::new();
            loop {
                let read = sock.read(&mut buf).await.unwrap();
                req.push_str(&String::from_utf8_lossy(&buf[..read]));
                let Some((head, body)) = req.split_once("\r\n\r\n") else {
                    continue;
                };
                let length = head
                    .lines()
                    .find_map(|l| {
                        l.to_lowercase()
                            .strip_prefix("content-length: ")?
                            .parse()
                            .ok()
                    })
                    .unwrap_or(0);
                if read == 0 || body.len() >= length {
                    break;
                }
            }
            let (status, body) = routes
                .iter()
                .find(|(needle, ..)| req.contains(needle))
                .map_or((404, "{}"), |(_, status, body)| (*status, *body));
            log.lock().unwrap().push(req);
            let resp = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });
    let bases = Bases {
        wikidata: format!("{base}/wikidata"),
        wikipedia: format!("{base}/wikipedia"),
        lastfm: format!("{base}/lastfm"),
        discogs: format!("{base}/discogs"),
    };
    (bases, asked)
}

fn sources(bases: Bases) -> Sources {
    Sources::with_bases("test", bases)
        .with_lastfm("key")
        .with_discogs("token")
}

fn album() -> Album<'static> {
    Album {
        item: Item {
            article: Some("Ants from Up There".into()),
            discogs_master: Some(2486344),
        },
        artist: "Black Country, New Road",
        title: "Ants From Up There",
        discogs: None,
    }
}

const ARTICLE: &str = r#"{"query":{"pages":[{"extract":"The second album.","fullurl":"https://en.wikipedia.org/wiki/Ants_from_Up_There"}]}}"#;
const NO_ARTICLE: &str = r#"{"query":{"pages":[{"missing":true}]}}"#;
const LASTFM: &str = r#"{"album":{"name":"Ants from up there","artist":"Black Country, New Road","url":"https://www.last.fm/music/x","wiki":{"content":"From Last.fm. <a href=\"https://www.last.fm/music/x\">Read more on Last.fm</a>."}}}"#;
const DISCOGS: &str =
    r#"{"notes":"Recorded at Chale Abbey.","uri":"https://www.discogs.com/master/2486344"}"#;

#[tokio::test]
async fn release_groups_are_looked_up_together() {
    let (bases, asked) = serve(vec![
        (
            "action=query",
            200,
            r#"{"query":{"search":[{"title":"Q1"}]}}"#,
        ),
        (
            "action=wbgetentities",
            200,
            r#"{"entities":{"Q1":{
                "sitelinks":{"enwiki":{"title":"Ants from Up There"}},
                "claims":{
                    "P436":[{"mainsnak":{"datavalue":{"value":"d622ed70-ccc3-4658-8a0a-b7a2d577c28d"}}}],
                    "P1954":[{"mainsnak":{"datavalue":{"value":"2486344"}}}]
                }}}}"#,
        ),
    ])
    .await;
    let found = sources(bases)
        .items(&[GROUP, OTHER, "not|an id"])
        .await
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[GROUP], album().item);
    let asked = asked.lock().unwrap();
    assert_eq!(asked.len(), 2);
    assert!(asked[0].contains(GROUP) && asked[0].contains(OTHER));
    assert!(!asked[0].contains("not"), "{}", asked[0]);
}

#[tokio::test]
async fn wikipedia_is_preferred_and_ends_the_lookup() {
    let (bases, asked) = serve(vec![("/wikipedia", 200, ARTICLE)]).await;
    let found = sources(bases).about(&album()).await;
    let about = found.about.unwrap();
    assert_eq!(about.source, Source::Wikipedia);
    assert_eq!(about.text, "The second album.");
    assert_eq!(asked.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn lastfm_then_discogs_answer_for_what_wikipedia_lacks() {
    let (bases, _) = serve(vec![
        ("/wikipedia", 200, NO_ARTICLE),
        ("/lastfm", 200, LASTFM),
    ])
    .await;
    let about = sources(bases).about(&album()).await.about.unwrap();
    assert_eq!(
        (about.source, about.text.as_str()),
        (Source::Lastfm, "From Last.fm.")
    );

    let (bases, _) = serve(vec![
        ("/wikipedia", 200, NO_ARTICLE),
        ("/lastfm", 200, r#"{"error":6,"message":"Album not found"}"#),
        ("/discogs/masters/2486344", 200, DISCOGS),
    ])
    .await;
    let found = sources(bases).about(&album()).await;
    assert_eq!(found.about.unwrap().source, Source::Discogs);
    assert!(found.problems.is_empty());
}

#[tokio::test]
async fn a_lastfm_page_for_another_album_is_not_used() {
    let (bases, _) = serve(vec![("/lastfm", 200, LASTFM)]).await;
    let found = sources(bases).lastfm("Hazard", "Land").await.unwrap();
    assert_eq!(found, None);
}

#[tokio::test]
async fn a_failing_source_is_reported_and_the_next_asked() {
    let (bases, _) = serve(vec![
        ("/wikipedia", 503, "busy"),
        (
            "/lastfm",
            403,
            r#"{"error":10,"message":"Invalid API key"}"#,
        ),
        ("/discogs", 200, DISCOGS),
    ])
    .await;
    let found = sources(bases).about(&album()).await;
    assert_eq!(found.about.unwrap().source, Source::Discogs);
    let transient: Vec<bool> = found.problems.iter().map(|p| p.is_transient()).collect();
    assert_eq!(transient, [true, false]);
}

#[tokio::test]
async fn a_failed_request_does_not_give_the_key_away() {
    let bases = Bases {
        lastfm: "http://127.0.0.1:1/".into(),
        ..Bases::default()
    };
    let error = Sources::with_bases("test", bases)
        .with_lastfm("sekrit")
        .lastfm("a", "b")
        .await
        .unwrap_err();
    assert!(!format!("{error} {error:?}").contains("sekrit"));
}

#[tokio::test]
async fn sources_without_credentials_are_not_asked() {
    let (bases, asked) = serve(vec![]).await;
    let sources = Sources::with_bases("test", bases)
        .with_lastfm(" ")
        .with_discogs("");
    let album = Album {
        item: Item::default(),
        discogs: Some(DiscogsId::Release(1)),
        ..album()
    };
    let found = sources.about(&album).await;
    assert!(found.about.is_none() && found.problems.is_empty());
    assert!(asked.lock().unwrap().is_empty());
}
