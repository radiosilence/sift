//! Prints what has been written about albums, given each as a MusicBrainz
//! release group id, an artist and a title:
//!
//! ```sh
//! cargo run --example about --features about -- \
//!     d622ed70-ccc3-4658-8a0a-b7a2d577c28d "Black Country, New Road" "Ants From Up There"
//! ```
//!
//! Last.fm and Discogs are asked where `LASTFM_API_KEY` and `DISCOGS_TOKEN`
//! are set.

use sift::about::{Album, Sources};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let var = |name| std::env::var(name).unwrap_or_default();
    let sources = Sources::new("sift-example/1.0 (https://github.com/radiosilence/sift)")
        .with_lastfm(&var("LASTFM_API_KEY"))
        .with_discogs(&var("DISCOGS_TOKEN"));
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (albums, _) = args.as_chunks::<3>();
    let groups: Vec<&str> = albums.iter().map(|[group, ..]| group.as_str()).collect();
    let mut items = sources.items(&groups).await?;
    for [group, artist, title] in albums {
        let found = sources
            .about(&Album {
                item: items.remove(group).unwrap_or_default(),
                artist,
                title,
                discogs: None,
            })
            .await;
        match found.about {
            Some(about) => println!(
                "{} ({})\n{}\n{}\n",
                title,
                about.source.name(),
                about.text,
                about.url
            ),
            None => println!("{}: nothing found\n", title),
        }
        for problem in found.problems {
            eprintln!("{problem}");
        }
    }
    Ok(())
}
