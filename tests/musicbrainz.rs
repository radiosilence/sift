#![cfg(feature = "tagger")]

//! The MusicBrainz client against a local server that answers from a script,
//! so retries and pacing are exercised without touching the real service.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use sift::musicbrainz::MusicBrainz;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const EMPTY: &str = r#"{"created":"2026-01-01T00:00:00Z","count":0,"offset":0,"releases":[]}"#;

/// Serves `script` in order, one response per connection, repeating the last
/// entry once it runs out. Returns the base URL and a request counter.
async fn serve(script: Vec<(u16, &'static str, &'static str)>) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/ws/2", listener.local_addr().unwrap());
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    tokio::spawn(async move {
        loop {
            let (mut sock, _) = listener.accept().await.unwrap();
            let n = counter.fetch_add(1, Ordering::SeqCst);
            let (status, headers, body) = script[n.min(script.len() - 1)];
            let mut buf = [0u8; 4096];
            let mut req = Vec::new();
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                let read = sock.read(&mut buf).await.unwrap();
                if read == 0 {
                    break;
                }
                req.extend_from_slice(&buf[..read]);
            }
            let resp = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n{headers}\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });
    (base, hits)
}

#[tokio::test]
async fn refusals_and_server_errors_are_waited_out() {
    let (base, hits) = serve(vec![
        (503, "retry-after: 1\r\n", ""),
        (502, "retry-after: 1\r\n", ""),
        (429, "retry-after: 1\r\n", ""),
        (200, "", EMPTY),
    ])
    .await;
    let mb = MusicBrainz::with_base(&base, "test");
    let started = Instant::now();
    let found = mb.search_releases("a", "b", 5).await.unwrap();
    assert!(found.is_empty());
    assert_eq!(hits.load(Ordering::SeqCst), 4);
    let stats = mb.stats();
    assert_eq!((stats.requests, stats.refused), (4, 3));
    assert!(started.elapsed() >= Duration::from_secs(3));
}

#[tokio::test]
async fn a_long_retry_after_gives_up_and_rests_until_it_is_over() {
    let (base, hits) = serve(vec![(503, "retry-after: 45\r\n", "")]).await;
    let mb = MusicBrainz::with_base(&base, "test");
    let started = Instant::now();
    let err = mb.search_releases("a", "b", 5).await.unwrap_err();
    assert!(err.is_transient());
    assert!(started.elapsed() < Duration::from_secs(5), "not waited out");
    // Every request after it fails at once, unsent, until the 45 seconds
    // the service asked for are over.
    let err = mb.search_releases("a", "c", 5).await.unwrap_err();
    assert!(err.is_transient());
    assert!(err.to_string().contains("not asking it again"), "{err}");
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_wait_on_a_refusal_is_reported_to_the_progress_scope() {
    let (base, _) = serve(vec![(503, "retry-after: 2\r\n", ""), (200, "", EMPTY)]).await;
    let mb = MusicBrainz::with_base(&base, "test");
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = seen.clone();
    sift::progress::scope(
        move |s: &sift::progress::Stage| log.lock().unwrap().push(s.to_string()),
        mb.search_releases("a", "b", 5),
    )
    .await
    .unwrap();
    let seen = seen.lock().unwrap();
    assert!(
        seen.iter()
            .any(|s| s.starts_with("waiting on MusicBrainz (HTTP 503), retrying in")),
        "{seen:?}"
    );
}

const SHED: &str = "x-ratelimit-zone: search\r\nx-ratelimit-who: search-shed\r\nretry-after: 0\r\n";

#[tokio::test]
async fn a_shed_search_is_retried_soon_without_slowing_the_client() {
    let (base, hits) = serve(vec![(503, SHED, ""), (200, "", EMPTY), (200, "", EMPTY)]).await;
    let mb = MusicBrainz::with_base(&base, "test");
    let started = Instant::now();
    mb.search_releases("a", "b", 5).await.unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "seconds, not minutes"
    );
    assert_eq!(hits.load(Ordering::SeqCst), 2);
    // Spacing is as before the shed: the next request is not held back
    // the way an ordinary refusal holds it.
    let started = Instant::now();
    mb.search_releases("a", "c", 5).await.unwrap();
    assert!(started.elapsed() < Duration::from_millis(1500));
}

#[tokio::test]
async fn a_bad_request_is_not_retried() {
    let (base, hits) = serve(vec![(400, "", "{}")]).await;
    let mb = MusicBrainz::with_base(&base, "test");
    let err = mb.search_releases("a", "b", 5).await.unwrap_err();
    assert!(!err.is_transient());
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_refusal_slows_the_requests_after_it() {
    let (base, _) = serve(vec![(503, "retry-after: 1\r\n", ""), (200, "", EMPTY)]).await;
    let mb = MusicBrainz::with_base(&base, "test");
    mb.search_releases("a", "b", 5).await.unwrap();
    // The refusal doubled the spacing and one success only relaxes it a
    // little, so the next request waits well over the usual 1.1 seconds.
    let started = Instant::now();
    mb.search_releases("a", "c", 5).await.unwrap();
    assert!(started.elapsed() >= Duration::from_millis(1800));
}

#[tokio::test]
async fn an_unreachable_service_is_transient() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/ws/2", listener.local_addr().unwrap());
    drop(listener);
    let mb = MusicBrainz::with_base(&base, "test");
    let err = tokio::time::timeout(Duration::from_secs(1), mb.search_releases("a", "b", 5)).await;
    // Still retrying when the timeout fires: a refused connection is waited
    // out, not reported.
    assert!(err.is_err());
}

#[tokio::test]
async fn release_group_year_matches_an_exact_title_and_artist() {
    let body = r#"{"release-groups":[
        {"title":"Geogaddi","first-release-date":"2002-02-18",
         "artist-credit":[{"name":"Boards of Canada","joinphrase":"","artist":{"id":"a","name":"Boards of Canada"}}]}
    ]}"#;
    let (base, _) = serve(vec![(200, "", body)]).await;
    let mb = MusicBrainz::with_base(&base, "test");
    assert_eq!(
        mb.release_group_year("Boards of Canada", "Geogaddi")
            .await
            .unwrap(),
        Some("2002-02-18".into())
    );
}

#[tokio::test]
async fn release_group_year_is_none_without_a_title_match() {
    let body = r#"{"release-groups":[
        {"title":"Geogaddi Remixes","first-release-date":"2010-01-01",
         "artist-credit":[{"name":"Boards of Canada","joinphrase":"","artist":{"id":"a","name":"Boards of Canada"}}]}
    ]}"#;
    let (base, _) = serve(vec![(200, "", body)]).await;
    let mb = MusicBrainz::with_base(&base, "test");
    assert_eq!(
        mb.release_group_year("Boards of Canada", "Geogaddi")
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn genres_come_from_the_release_group_when_the_release_has_none() {
    let body = r#"{"id":"rel","title":"Untrue","genres":[],
        "release-group":{"id":"rg","title":"Untrue","genres":[{"name":"dubstep","count":5},{"name":"future garage","count":4},{"name":"electronic","count":2},{"name":"hauntology","count":1}]},
        "artist-credit":[{"name":"Burial","joinphrase":"","artist":{"id":"a","name":"Burial","genres":[{"name":"ambient","count":9}]}}]}"#;
    let (base, _) = serve(vec![(200, "", body)]).await;
    let mb = MusicBrainz::with_base(&base, "test");
    assert_eq!(
        mb.genres("rel").await.unwrap(),
        ["Dubstep", "Future Garage", "Electronic"],
        "top three, none under a third of the top's votes"
    );
}

#[tokio::test]
async fn a_loose_search_needs_the_title_and_any_telling_word_of_the_artist() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/ws/2", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut req = Vec::new();
        let mut buf = [0u8; 4096];
        while !req.windows(4).any(|w| w == b"\r\n\r\n") {
            let read = sock.read(&mut buf).await.unwrap();
            req.extend_from_slice(&buf[..read]);
        }
        let resp = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{EMPTY}",
            EMPTY.len()
        );
        sock.write_all(resp.as_bytes()).await.unwrap();
        String::from_utf8(req).unwrap()
    });
    let mb = MusicBrainz::with_base(&base, "test");
    mb.search_releases_loosely("The Duchamp x François & the OR Mountains", "Revenant", 5)
        .await
        .unwrap();
    let req = server.await.unwrap();
    let line = req.lines().next().unwrap();
    let query = line
        .split_once("query=")
        .unwrap()
        .1
        .split(['&', ' '])
        .next()
        .unwrap();
    let query = query.replace('+', " ");
    let query: String = percent_decode(&query);
    assert_eq!(
        query,
        "release:\"Revenant\" AND artist:(duchamp francois or mountains)"
    );
}

fn percent_decode(s: &str) -> String {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

#[tokio::test]
async fn a_loose_search_with_no_telling_word_asks_nothing() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/ws/2", listener.local_addr().unwrap());
    drop(listener);
    let mb = MusicBrainz::with_base(&base, "test");
    let found = tokio::time::timeout(
        Duration::from_secs(1),
        mb.search_releases_loosely("The & X", "Album", 5),
    )
    .await
    .expect("no request is made");
    assert!(found.unwrap().is_empty());
}
