# Changelog

## 0.18.7

### Changed

- **mimalloc is a feature of its own, now at version 3.** The `tagger` feature required mimalloc 0.1, which only the `sift` binary uses, and cargo accepts one version of its native library in a build, so a program using the library could not move to mimalloc 3. The released binaries still use it; `cargo install sift-music` does with `--features mimalloc`.

## 0.18.6

### Fixed

- **`duplicates` tells versions of a song apart.** An instrumental, dub, live or remixed edition with the same track lengths and no MusicBrainz ids was called a copy of the original, and `--bin` moved one of them out of the library. Titles now have to name the same version, and to agree on what they say in brackets or after a dash, guests aside: "Song (2011 Remaster)" is no longer taken for "Song" either.
- **`duplicates` no longer needs to know a version's name to keep it.** Track titles are compared word by word, so "Song (Piano)" or "Song (Bar Remix)" is never taken for "Song" or "Song (Foo Remix)", whatever the word; only a guest credit that names no version, or one letter left out of a longer word before any bracket, may differ. Two editions of an album are compared only when the brackets after its name are about packaging, as "(Deluxe Edition)" is and "(Bar Remix Edition)" is not. Copies whose titles differ by more, such as "Rock 'n' Roll" and "Rock and Roll", are left in place.
- **`duplicates` no longer calls two artists' albums copies of each other.** Two singles of one title and length, or two albums whose tracks shared their titles and lengths, were copies whoever they were by, and `--bin` moved one of them out of the library. Without a MusicBrainz recording id in common, each track now has to name an artist the other also names: "Burial" and "Burial & Four Tet" still match, "Queen" and "Queen Latifah" do not, and "Various Artists" or a missing artist matches nothing.
- **`duplicates` no longer takes words of a title for a guest credit.** "6 Ft. Deep" passed for "6" and "No Small Feat Indeed" for "No Small Feat". "Feat", "ft" and "featuring" now start a credit only in a bracket, or with a full stop and not after a number. "Foo (The-Bar)" is no longer taken for "Foo (Bar)" either.

## 0.18.5

### Fixed

- **`duplicates` no longer takes unrelated music for a copy.** Untagged albums with the same number of tracks were called identical, as were two discs of an album whose tracks have no titles, and `--bin` moved one of them out of the library. A copy now needs a title or MusicBrainz recording id on every track, the same lengths to within 3 seconds, and a disc in common with the album kept. A real copy that falls short of that is no longer reported.

### Internal

- **Cargo dependencies updated.** `tokio`.

## 0.18.4

### Internal

- **Renovate alone updates dependencies.** Dependabot opened the same updates beside it.

## 0.18.3

### Internal

- **Only `main` can publish to crates.io.** The publish job runs in a GitHub environment that no other branch may use.

## 0.18.2

### Changed

- **The files of an album are read eight at once.** On a hard disk, a long album is listed in under half the time.

### Fixed

- **A file with more than 16 MB in its tags is read whichever thread reads it.** The cap was raised for one thread alone, so a scan of the library could refuse such a file.

## 0.18.1

### Internal

- **Git hooks shared from repo-tools.** `hk.pkl` replaces `lefthook.yml` and amends the hooks every Rust repository uses, so a fix to them reaches this one without a pull request. Commits now set unstaged changes aside while formatting, and check staged workflows and scripts with actionlint and shellcheck. Run `mise run setup:hooks` to install them.

## 0.18.0

### Added

- **Joined discs get their totals.** Moving a disc in with the others, or changing an album, disc or track number with `modify`, fills in disc numbers, disc totals and track totals that are absent, and raises totals lower than the highest number the album holds. A total is never lowered, since it may say what is missing. `manage::totals` gives the same changes for tags being edited elsewhere.

## 0.17.1

### Fixed

- **Discs of one album join in one folder.** Moving a disc into the folder that holds the others was refused when both had a file of the same name, usually `cover.jpg`. The second is now kept beside the first as `cover (disc 2).jpg`. Folders that share a disc number, or whose tags name different albums or album artists, are refused as before.

## 0.17.0

### Changed

- **Classical albums are credited to composer and performers.** `albumartist` is "Antonín Dvořák; Philharmonia Orchestra, Antal Doráti" rather than the composer alone, so recordings of one work can be told apart, and its tracks carry the same credit. A track is credited differently only where it is by another composer, orchestra or conductor, or has a performer the album does not name. `ALBUMARTISTS` and `ARTISTS` name each artist in the credit. An artist MusicBrainz names in another script is credited in Latin script: "Pyotr Ilyich Tchaikovsky". Classical albums file under the new credit when next re-imported.

### Internal

- **Pull requests run the checks on Linux and build nothing.** A PR no longer takes a macOS runner, builds the release binaries or dry-runs the crate's publish. Main does all three for any Rust change, and its macOS job now builds and packages the binary as well.
- **Dependencies are updated.** Every crate moves to its newest compatible release that is at least three days old. `cargo audit` now runs on every push to `main`, and a release waits for it.

## 0.16.7

### Fixed

- **Discogs is searched again when the tags as they are find nothing.** It returns only releases holding every word asked for, so a guest credited in the artist or a catalogue number before the album title (`HYPWAX002: The Wrrritalin EP`) found nothing. It is now asked again without those, and then by the catalogue number, which also no longer counts against the release that carries it.

### Internal

- **Shared release tasks.** `changelog`, `release` and a new `unreleased` (what is waiting to be released; exit 1 when nothing is) come from radiosilence/repo-tools at a pinned commit, in place of copies that had drifted.
- **Shared tasks from repo-tools' main.** `changelog`, `unreleased`, `release`, `fmt`, `audit` and `setup:hooks` come from radiosilence/repo-tools as a whole directory, so new shared tasks arrive without a change here; a task of the same name here still wins.
- **README pin moved by the shared release.** The `release:bump` hook that kept the README's dependency line in step is gone; the shared release does it.

## 0.16.6

### Fixed

- **Track numbers give way to titles that contradict them.** A bonus disc ripped on its own and numbered from 1 no longer pairs with the first disc's tracks.

## 0.16.5

### Internal

- **Cargo dependencies updated.** `cargo update` moves 10 crate(s) to their newest releases: `borsh`, `borsh-derive`, `getrandom`, `hyper`, `memchr`, `r-efi`, `serde_json`, `signal-hook-registry`, `simd_cesu8`, `sync_wrapper`.

## 0.16.4

### Fixed

- **A weak Discogs match goes to review again while MusicBrainz is unavailable.** Since 0.15 an import whose MusicBrainz search failed returned the error unless Discogs matched strongly, discarding Discogs' releases, so a caller could only wait out the outage. It now returns `Outcome::Review` with those releases and `musicbrainz_unavailable` set, as 0.13 did; the error is returned only when Discogs has nothing.

## 0.16.3

### Security

- **TLS prefers post-quantum key exchange.** rustls moves to 0.23.48, which always offers the hybrid X25519MLKEM768 group first, so a TLS session with a server that supports it cannot be decrypted later by a quantum computer.

### Internal

- **Cargo dependencies updated.** `cargo update` moves 43 crate(s) to their newest releases: `annotate-snippets`, `anstream`, `anstyle`, `anstyle-parse`, `anstyle-query`, `anstyle-wincon`, `bit-vec`, `bumpalo`, `byteorder`, `cc`, `clap_lex`, `colorchoice`, `crc32fast`, `errno`, `find-msvc-tools`, `flate2`, `form_urlencoded`, `hashbrown`, `http`, `hyper`, `ipnet`, `itoa`, `mio`, `pin-project-lite`, `rand`, `rand_pcg`, `rustc-hash`, `rustls`, `rustls-pki-types`, `rustls-webpki`, `smallvec`, `toml_datetime`, `toml_edit`, `toml_parser`, `url`, `walkdir`, `webpki-root-certs`, `windows-link`, `windows-sys`, `winnow`, `zeroize`, `zlib-rs`, `zune-core`.

## 0.16.2

### Fixed

- **macOS binary on every release.** The notarised macOS tarball is attached to the GitHub release once its build finishes, rather than missed when the release is created first; the Homebrew formula waits for it.

## 0.16.1

### Fixed

- **A credit tagged as one name is split.** `credit_plan` and `credit` treated an `ARTISTS` or `ALBUMARTISTS` list holding the whole joined credit ("A & B") as already credited and left it; such a list now counts as uncredited when its one name splits, and its MusicBrainz ids are removed with it.

## 0.16.0

### Changed

- **Classical releases are credited to their composer and performers.** For a release whose recordings perform composed works and whose credit names a non-performing composer beside its performers (or whose MusicBrainz genres are classical by more than a stray vote), `albumartist` is the composer by their own MusicBrainz name, so every recording of a composer's work files under one folder; `artist` and `ARTISTS` are the recording's soloists, ensembles and conductor; `COMPOSER` and `CONDUCTOR` are written. A recital of several composers keeps the release's credit as album artist. Where the album's folder already holds a different release, it is filed beside it with its year, or a number, appended. Re-importing an album applies it. Other releases are tagged as before.

## 0.15.0

### Changed

- **Discogs is searched beside MusicBrainz for every import.** The two compete on distance, MusicBrainz winning a near tie for its recording and artist ids. While MusicBrainz is unavailable, a strong Discogs match is applied rather than waiting, even for files that name a MusicBrainz release.

## 0.14.1

### Changed

- **mimalloc is the global allocator.** It is faster than musl's allocator under concurrent load and returns freed memory to the system.

### Internal

- **Releases publish to crates.io through trusted publishing.** The publish job exchanges its OIDC identity for a short-lived crates.io token, so no registry credential is stored in the repository.
- **séanced's name.** The documentation names séanced, slsk-mcp's new name, and links its repository at radiosilence/seanced.

## 0.14.0

### Changed

- **`enrich` skips gain already written.** An album whose files all carry album gain is not decoded again, so enriching a library already gained takes lookups rather than hours.

### Fixed

- **As-is imports keep what the files say about the release.** Original date, label, catalogue number, country, media and the MusicBrainz and Discogs identifiers were removed by the rewrite; each now keeps the value the files agree on, so a reissue keeps its original year.
- **Discogs matches file various-artists releases as compilations, and clean their labels.** Discogs' "Various" is credited as Various Artists and flagged as a compilation, as a MusicBrainz match is. Labels lose Discogs' "(2)" suffixes, and its "Not On Label" and "none" placeholders are written as no label and no catalogue number.
- **Imports write the release type.** `RELEASETYPE` (`MusicBrainz Album Type` in ID3 and MP4) holds the release group's primary and secondary types as Picard writes them, so players file singles, EPs, live albums and compilations under their own headings rather than among the albums. Discogs matches take the type from the release's format descriptions; as-is imports and releases that name none are typed by track count and length. `enrich` adds it to albums filed without one, and `modify` edits it as `albumtypes`.

## 0.13.1

### Fixed

- **Tags and art can be written on Windows.** A tag edit flushed its finished copy through a read-only handle before renaming it over the file, which Windows refuses with "Access is denied", so every tag and art edit failed there.
- **Folders are found on Windows.** `Library::albums_in` and `Library::set_added` bounded their range of indexed paths with `/`, so on Windows, where indexed paths use `\`, they matched no files: an album at a known folder was never found, and a re-imported album lost its added date.

## 0.13.0

### Added

- **Covers from the Apple Music catalogue.** An album with no cover from Discogs or the Cover Art Archive, and none in its files, takes the catalogue's cover for the same artist and title, as beets' `itunes` art source does. Many older releases have no art in the archive. An exact title is preferred over a " - Single" or " - EP" listing, and Various Artists compilations are never looked up by name. A `fetchart.sources` list that leaves out `itunes` turns this off.

### Fixed

- **The import log says why an album has no cover.** Each source that was tried and passed over now logs its reason (an HTTP status, a failed Discogs image request, a release with no image, or an image outside the width and ratio limits). Before, an import matched on Discogs while MusicBrainz was unavailable logged only `cover art: none`.

## 0.12.1

### Changed

- **A MusicBrainz outage is asked about less and less often.** After giving up on a refusing service, the client rests for at least 30 seconds, doubling with each give-up in a row up to ten minutes and resetting on the next answer. Before, it rested only through the last wait, often under 15 seconds, so many imports deferred together kept returning to a service that was still refusing. Shed searches rest searches alone on the same schedule, reset by the next answered search.

## 0.12.0

### Changed

- **Discogs stands in for an unavailable MusicBrainz.** When the MusicBrainz part of an import fails transiently after its retries, Discogs is searched in its place: a strong match is applied and a weak one goes to review with its candidates, so an outage on one service no longer holds back an album the other knows. The import is put off only when Discogs is unavailable too or has nothing, or when the files name their MusicBrainz release. `Outcome` carries `musicbrainz_unavailable` with the reason, a breaking change for code that builds or matches it exhaustively.

### Fixed

- **A lone file with no album tag is filed as-is as a single.** Its title names the album, less the artist where the title or file name repeats it, the artist becomes the album artist and it is track 1 of 1. Store singles, Bandcamp's among them, are tagged this way and were refused for having no album tag.

## 0.11.0

### Added

- **Import progress.** `sift::progress::scope` passes each stage an import reaches, including waits on MusicBrainz with their reason and length, to a callback, and `Importer::musicbrainz_stats` gives the requests sent, refused and the rate-limit budget last reported, for embedders that show imports live.

### Changed

- **One Homebrew tap.** Install from `radiosilence/tap`, which holds every radiosilence formula and cask; `brew update` moves installs from the old per-project tap.

### Fixed

- **A refusing MusicBrainz is reported in seconds, not minutes, and shed searches no longer slow the client.** A request used to retry for about six minutes while holding the pacing gate, so every import queued behind an outage waited through its own round. It now retries for up to 45 seconds, honouring `Retry-After`, then fails requests unsent until the requested wait is over; the CLI waits that rest out between albums. A 503 that sheds searches service-wide (`x-ratelimit-zone: search`, `Retry-After: 0`) is retried after a few jittered seconds, leaves the pacing alone and rests only searches, so lookups by id continue.

## 0.10.2

### Fixed

- **Artists are credited on albums whose MusicBrainz id is a Discogs number.** beets' discogs plugin writes the Discogs release number into `MUSICBRAINZ_ALBUMID`; crediting sent it to MusicBrainz and gave up on the album. A bare number there is now read as a Discogs release, and a release that cannot be fetched leaves the credit to be split.

### Internal

- **Builds use the latest stable Rust.** mise installs `rust` at `latest`.

## 0.10.1

### Added

- **Albums matched on Discogs keep their release id.** It is written as `DISCOGS_ALBUMID`, so `mbsync` and a re-import go back to that Discogs release instead of searching again.
- **Untagged folders are identified by their audio.** With the `chroma` plugin and an AcoustID application key, a folder no release matches strongly is fingerprinted and looked up on AcoustID, and the releases its recordings appear on are scored with what the audio says.

### Changed

- **Re-importing an album rewrites only the files that change.** `mbsync` and `import -L` leave a file alone when its tags and front cover already match, so refreshing a library mostly reads.
- **Copying an album into the library writes each track once.** The tags go into the copy before it takes its name, which halves the disk work on filesystems without cloning and keeps a library scan from catching a track untagged.

### Fixed

- **Tag writes can no longer damage audio when interrupted.** Each write edits a copy of the file and renames it over the original, so a crash or a full disk leaves one whole file. Symlinked and hard-linked files, and files in folders that cannot be written, are still written in place. Enriching an album writes each file once instead of up to five times.
- **ReplayGain no longer writes one track's gain into another file.** A track that crashed the decoder used to shift the remaining results onto the wrong files; it now fails the album. `sift bad` reports such a file as damaged instead of dropping it, and one long file no longer leaves the other threads idle.
- **A failed import or move puts the album back.** Copies made before a failure are removed, moved files return to where they were, and a copy set aside for a replacing import is restored. Transfers interrupted by a dropped request no longer leave empty placeholders or temporary files, and the command line now shows the warnings the library logs.
- **The index and the response caches no longer grow without bound.** Check verdicts and lyrics misses follow a moved file and go with a deleted one, so `sift bad` does not decode a whole library again after `sift move`. Scanning one root no longer drops the rows of another whose name it prefixes, and an unreadable folder is reported without its rows being dropped. Cached MusicBrainz and Discogs responses past their lifetime are deleted, and stale scratch copies from interrupted writes are removed during a scan.
- **Library-wide commands no longer redo per-track work.** Planning a move lists each folder once, not once per track; sorting, duplicate detection and the lyrics and gain checks stop repeating work on every comparison or file; and `modify` reads back only the files it changed.
- **Imports decode, copy and wait less.** A cover is decoded only when it must be resized, under a memory limit, and fetched images are capped at 64 MiB. A slow response no longer holds up other MusicBrainz or Discogs requests, an importer reuses one lyrics client, and tag reads and writes during enrichment run off the async runtime.
- **Releases credited differently from the tags are found.** When the usual searches find nothing, MusicBrainz is searched once more by title with any word of the artist, so a credit spelled "x" in the tags and "×" on MusicBrainz no longer leaves an album without candidates.
- **Tag writes keep the Vorbis comments sift does not know.** Writing to a FLAC, Ogg or Opus file no longer deletes fields such as `DISCOGS_ALBUMID`, `ACOUSTID_ID` or custom fields added by other taggers.
- **Rewriting an MP4's cover replaces it.** Every import or `mbsync` write with a cover used to add another copy of it to `.m4a` files.

## 0.10.0

### Added

- **Split credits on a given separator.** `Known::splitting_on` splits each credit on a separator a person names, for collaborations whose artists the library holds nothing else by, which the known-artist split leaves whole.

## 0.9.3

### Added

- **The format engine builds alone.** Everything but `sift::format` is behind the default `tagger` feature, so a program that only formats paths can set `default-features = false` and build none of the tagger's dependencies.

### Security

- **YAML is parsed by serde-saphyr instead of serde_yaml_ng.** serde_yaml_ng depends on the unmaintained `unsafe-libyaml` (RUSTSEC-2024-0449). `ConfigError::Parse` and `ConfigError::Serialize` now carry boxed serde-saphyr errors, and a non-string entry in `replace` is rejected instead of ignored.
- Update tokio and other packages for security

## 0.9.2

### Fixed

- **Files whose lyrics or comments carry an invalid language can be written.** The repair in 0.9.1 had no effect: it worked on the generic tag, which never reaches these ID3v2 frames. Lyrics and comment frames with a language that is not three letters are now set to unknown (`XXX`) on the frames themselves before any write.

## 0.9.1

### Fixed

- **Files whose lyrics or comments carry an invalid language can be written.** Some taggers write ID3v2 lyrics and comment frames with a language of zero bytes, which lofty refuses to write back, so every change to such a file failed. The language is now set to unknown (`XXX`) before saving.

## 0.9.0

### Added

- **Reading, removing and replacing embedded pictures.** `meta::pictures` lists every picture a file's tags carry, with its type, MIME type, size and dimensions; `meta::remove_pictures` removes them all, and `meta::set_cover` makes one image the only picture, as the front cover. Every other tag is left as it was. Callers such as slsk-mcp can correct a filed album's art without retagging it.

### Internal

- **Workflows are linted.** Pull requests that touch `.github/workflows` or `.github/actions` run actionlint, with shellcheck on the `run:` scripts.

## 0.8.1

### Security

- **Dependencies updated for RustSec advisories.** Fixes rustls (RUSTSEC-2026-0346/0347/0348/0349), rustls-webpki (RUSTSEC-2026-0382) and webpki-root-certs (RUSTSEC-2026-0383).

### Internal

- **Releases publish again.** The crates.io, GitHub release and Homebrew jobs no longer skip when the pull-request-only change detection is skipped on main.
- **One CI/CD workflow gated by `Checks`.** `ci.yml` becomes `ci-cd.yml`: each job runs only for the domains a change touches, `Checks` is the one required status, and the release jobs run after it on main, publishing the binaries CI built. The macOS release build starts alongside the checks, and a release cancels pull request runs so it finds the macOS runners free.

## 0.8.0

### Added

- **Retag and edit previews.** `Importer::retag_plan` lists every field re-tagging an album from a release would change in each file, old and new, where each file and the album's other files would go, and whether the cover would be replaced; `Track::apply` and `meta::diff` preview a hand edit; `set` can set or clear `artists` and `albumartists` with their ids.

### Removed

- **Intel macOS binaries.** Releases no longer include `sift-macos-x86_64.tar.gz`, and the Homebrew formula installs on Apple silicon Macs only. Intel Macs can still install with `cargo install sift-music`.

### Fixed

- **A cleared date stays cleared.** Setting or clearing a date, and writing tags, also remove `YEAR`, which reading falls back to.
- **A zero track or disc total reads as none.** A file tagged `TRACKTOTAL=0` or `DISCTOTAL=0`, as taggers write for a number they lack, no longer reads as a total of 0, nor does a track number of 0.

### Internal

- **Release pull requests package the macOS binary.** CI builds and packages it unsigned when a pull request changes the version, so a packaging failure shows before the release; the macOS clippy and test steps report independently.

## 0.7.0

### Added

- **Dry runs for library writes.** `Importer::credit_plan`, `Importer::enrich_plan` and `Importer::rematch` return what `credit`, `enrich` and `reimport` would write, without changing a file, so a front end can preview them. `Library::set_added` lets an album moved by a re-import keep its import date.

### Internal

- **Release script recuts a stale branch.** `scripts/release.sh` deletes a release branch whose PR was closed or merged, locally and on origin, and cuts it again from origin/main; a branch with an open PR still stops it.

## 0.6.0

### Fixed

- **Collaboration credits split more reliably.** "Malcolm X & Robyn", "A (feat. B)", "A;B" and a pair with several albums together are now credited to each artist; as-is imports no longer write back an artist list that an edit made stale.

## 0.5.2

### Added

- **Every artist on a credit is tagged.** Imports write `ARTISTS`, `ALBUMARTISTS` and every MusicBrainz artist id, where only the first artist's id was written before, so a collaboration can be listed under each artist. `Importer::credit`, run by `enrich`, adds them to files already filed: from their MusicBrainz release, or by splitting the credit where every part is an artist the library already holds.

### Changed

- **Artist ids are lists.** `Tags::mb_artist_id` and `mb_album_artist_id` become `mb_artist_ids` and `mb_album_artist_ids`, and `Importer::enrich` takes the library's known artists (`credits::Known`).

### Internal

- **`release.yml` no longer warms the cargo cache.** The step existed only for the offline lockfile update that `just release` has since dropped.
- **`just release` resolves the lockfile online.** It ran `cargo update --workspace --offline`, which fails on a machine whose cargo cache lacks a locked crate; `--workspace` alone already confines the update to the version bump.

## 0.5.1

### Fixed

- **A pregap track is matched by title and position, not length.** MusicBrainz gives a pregap an estimated length that rips rarely share (Belgica lists 134 s for a 103 s file), so the hidden track was refused even with the release named, and a 16-track vinyl release outscored the complete CD.

## 0.5.0

### Added

- **sift reads its own config, `~/.config/sift/config.yaml` or `$SIFT_CONFIG`, before the beets locations.** A setup that no longer runs beets had to keep its config under beets' name and location. The format is the same as the beets config sift already read, `include:` included, with path templates in fb2k syntax; an existing beets config still loads unchanged when there is no sift one.
- **`sift migrate-config`** writes a sift config from a beets one: each file of an `include:` tree under the same relative name, keeping only the keys sift reads and translating `paths` templates to fb2k. It refuses to overwrite an existing file.

### Changed

- **A path template that calls any fb2k function is taken as fb2k and not translated.** Only `$num(` and `$if(` were recognised, so an fb2k template using, say, `$upper(` without either was mangled as if it were beets syntax. Translated templates now load back unchanged, which `migrate-config` relies on.

### Fixed

- **A hidden track before track 1 is matched and filed.** MusicBrainz lists a CD's pregap track (HTOA) apart from the medium's tracks, and sift read only the tracks, so the rip's track 00 paired with nothing and was left behind. The pregap is now part of the release as track 0; it is not counted in the track total, and the tracks after it keep their numbers.

### Internal

- **Releases are cut through a release pull request.** `just release patch|minor|major` (or the Release workflow) bumps the version, turns the changelog fragments in `changelog.d/` into the release and opens the PR; merging it publishes the crate to crates.io, then the GitHub release with the version's changelog section as its notes. The crate now goes out before the GitHub release, so a failed publish leaves nothing released and a manual run of CI retries it. Pull requests add a fragment instead of editing CHANGELOG.md, so they no longer conflict on it, and CI packages the crate on every run, so a packaging problem shows on the pull request rather than during a release.

## 0.4.0

### Changed

- **Published to crates.io as `sift-music`.** `sift` is another crate's name there. The library and binary are still called `sift`, so `use sift::…` and the `sift` command are unchanged; a dependent names the package: `sift = { package = "sift-music", version = "0.4" }`. Each release publishes the crate after the GitHub release.
- **rusqlite 0.40.** Two versions of rusqlite cannot link into one binary, since each bundles SQLite; this is the version koan uses, so koan can depend on sift.

## 0.3.6

### Fixed

- **Working out where an album goes no longer lists the library for every track.** Matching a folder's spelling on disk read the library root and statted every entry in it, for each directory of each track's destination, so planning a re-file of a large library on a USB drive took minutes. On a case-sensitive disk a folder of exactly the name is now checked first, with one stat; a listing is read only when that misses (and always on macOS, where the check cannot tell spellings apart), and only an entry whose name matches is statted. Nothing below a folder that does not exist is looked up.

## 0.3.5

### Changed

- **macOS release binaries are signed with a Developer ID and notarised.** Downloaded through a browser, the ad-hoc signed binaries were quarantined and Gatekeeper refused to run them until the quarantine attribute was cleared.

## 0.3.4

- **`Importer::import_replacing` files a new copy over one already there.** A plain import takes files landing on an existing copy of the same format and length for a repeat and moves nothing, which is right for a retry and wrong for a copy fetched because the filed one is damaged: damage does not change a file's format or stated length. With a bin directory, any folder the new files would land in is moved into the bin first, at its path relative to the library (renamed "… (replaced N)" if the bin already holds one), and the new copy is filed.

## 0.3.3

- **`duplicates` pairs one album tagged two ways.** It matched on the MusicBrainz release id, or on album artist, album and every track title exactly, so an album filed under two artist spellings ("Black Sun Empire" and "Black Sun Empire, State Of Mind, …") or with titles spelled differently ("Dark Thing" / "Dark Ting") went unpaired. Albums with the same title and track count now also pair when each track, in order, is within 3 seconds in length and closely titled; a spare paired this way is reported as "the same album, tagged differently" when the copies are otherwise equal. Two editions with different track lists still do not pair.

## 0.3.2

- **An import files under the folder already there when the names differ only in case.** Tags spell an act "The Squire Of Gothos" on one record and "of" on the next; each spelling made its own artist folder (or, on a case-insensitive disk, a collision). Each directory of the destination now takes the spelling of one already on disk that matches it ignoring case, preferring an exact match, so an artist stays in one folder under the name it was first filed as. Applies to imports and to re-filing alike.

## 0.3.1

- `sift completions <shell>` prints completions for zsh, bash, fish, elvish or PowerShell, without needing a config.
- `-c`/`--config` is given before the command, as in beets. It was global, and after `import` it collided with `-c`/`--copy`.

## 0.3.0

- Discogs is consulted as a second metadata source, as beets' `discogs` plugin does: when MusicBrainz's best match is not close enough to apply, and the `discogs` plugin is enabled with a token (`discogs.user_token` or `DISCOGS_TOKEN`), the same artist and album are searched on Discogs and its releases compete with MusicBrainz's on match distance. A Discogs release id is namespaced `discogs:<number>` (`--search-id discogs:<number>` applies one directly) and carries no MusicBrainz identifiers of its own; its cover art comes from Discogs rather than the Cover Art Archive.

## 0.2.0

- A release with no date of its own (MusicBrainz's placeholder "0000" counts as none) takes its release group's first release date instead, as beets' `yearfixer` plugin does; a release group with no date leaves the release's own date standing in for it. An as-is import whose files carry no date at all now looks the album up by artist and title and uses the release group's date on an exact match, so it is never filed with a year missing that MusicBrainz has.
- beets' `ftintitle` plugin: when the `ftintitle` plugin is listed and `ftintitle.auto` is not `false`, a track artist naming a featured artist beyond the album artist (`"Burial feat. Four Tet"` under album artist `"Burial"`) is filed under the album artist alone, with the featured artist folded into the title. `ftintitle.drop` discards the featured artist instead, and `ftintitle.format` (default `"feat. {0}"`) controls how it is added; a title already crediting a featured artist is left alone.
- Cover art now honours `fetchart`/`embedart`'s `minwidth`, `quality`, `enforce_ratio` and `high_resolution` options. A candidate narrower than `minwidth` or too far from square for `enforce_ratio` (a percentage of the longer side, or a pixel count) is skipped for the next source; one wider than `maxwidth` is resized down and re-encoded as JPEG at `quality`, and `high_resolution` tries the Cover Art Archive's full-size original before its thumbnails. Previously sift ignored these settings and could embed a small, non-square or oversized image unchanged.
- beets' `importadded` plugin: a file's own modification time, not the moment it is scanned, becomes its library `added` time, and moves, copies and tag writes during import preserve a file's mtime instead of resetting it. A re-import or re-file no longer makes an old album look newly added.
- `ImportError::Exists(dir)` for an album whose destinations are already taken by another copy of it, in place of a `Conflict` message carrying the path, so a caller can treat it as already filed.
- Title, album and artist comparison is beets' `string_dist`, ported with its test suite: a leading "the", a bracketed or parenthesised part, a featured artist and a "Pt."/"Part" suffix cost a fraction of an unrelated difference; "(EP)" and "Single" cost nothing; "Song Title, The" equals "The Song Title"; accents are transliterated. It had counted "My Song (Remastered)" as far from "My Song" as any four-letter typo.
- `Importer::enrich(dir)` adds what beets' `replaygain`, `lastgenre` and `lyrics` plugins add after an import: album and track gain, MusicBrainz genres when the album has none, and lyrics for tracks without them. Each writes only its own tags, and a failure in one is reported without stopping the others.
- `sift genres QUERY` sets genres from MusicBrainz on albums that have none (`-f` for all): the release's, else its release group's, else its artist's, most voted first, at most three, and none with under a third of the top genre's votes. MusicBrainz's genre list is curated, so it serves as the whitelist beets' `lastgenre` keeps by hand; names are title-cased with acronyms kept ("UK Garage", "IDM") and "and" written "&" ("Drum & Bass", as other taggers spell it), and joined with "; ". Only the genre tag is written.
- `sift lyrics QUERY` fetches lyrics from LRCLIB (no key needed) for tracks without them, preferring time-synced LRC and writing only the lyrics tag. Tracks looked up without success are not asked for again until they change; `-f` asks again and replaces existing lyrics.
- `sift replaygain QUERY` writes ReplayGain 2.0 track and album gain and sample peak: EBU R128 loudness against -18 LUFS, measured on symphonia's decode with the `ebur128` crate, so no external tool is needed. Albums already carrying album gain are skipped unless `-f`. Only the four ReplayGain fields are written.
- `sift import -L QUERY` re-imports albums already in the library (`--search-id` to apply a given release), as beets' `import -L` does, and `sift mbsync QUERY` refreshes albums from the release they were tagged with, without matching again. `Importer::reimport` retags files that stay where they are in place, moves those the new tags file elsewhere, and takes the album's other files along when its directory changes.
- `sift bad` (alias `badfiles`) decodes matching files and lists those whose audio is damaged: truncated, with corrupt packets, or not matching FLAC's stored MD5. Decoding is symphonia's, so no external tool is needed; Opus, which it cannot decode, is reported as unchecked rather than passed. A verdict is kept until the file changes, so a re-run checks only what is new; the first run over a large library takes an hour or more.
- A file that changes and then cannot be read leaves the index, rather than keeping the row it had before it broke.
- `sift stats` summarises tracks, albums, artists, size, playing time and formats. `sift missing` lists tracks and discs that an album's own track and disc totals say are absent; an album numbered straight through its discs is judged as one sequence. `sift remove QUERY --bin DIR` moves albums out of the library rather than deleting them, since removing a file from the index alone would be undone by the next scan. Output to a reader that stops early (`| head`) ends quietly.
- `sift modify QUERY field=value field!` changes fields on matching files (`-a` for every file of matching albums, `-p` to list them first) and re-files the albums whose path that changes. Only the named fields are written, so a label, catalogue number or MusicBrainz id the index does not hold survives. Beets' `write` has no counterpart: the index never holds a value the files do not.
- Track numbers counted straight through an album pair with the release's tracks by overall position whenever no two files share a number, whichever way discs split it: files 1–8 against a vinyl release whose sides restart at 1, or B-side files tagged disc 2, tracks 5–8, against a single digital medium. Either had matched with half the tracks "missing" and the other half "extra".
- `sift update` builds a library index (SQLite, in sift's data directory, never beets' `library.db`) from the files' tags, re-reading only files whose size or modification time changed. `sift ls` queries it with beets' syntax: `field:value`, `field::regex`, `field:=exact`, numeric ranges (`year:1990..1999`), `^`/`-` negation, `,` alternatives, `field+`/`field-` sorting, `-a` for albums, `-p` for paths and `-f` for a `$field` format. The index holds nothing the files do not, so deleting it loses nothing.
- A file sift cannot read is remembered by size and modification time and not read again until it changes: a broken file can cost tens of MB each time lofty tries it. `Library::with_workers` limits how many files a scan reads at once, for callers short of memory; scans commit in batches of 2,000.
- `sift move` re-files albums where the current path rules put them, with `--pretend` to list the moves first. Every destination is planned before a file moves; an album whose plan collides with anything is left where it is and the reason printed. An album's cover and other files follow it when it changes directory, and directories it empties are removed.
- `sift duplicates` finds albums held more than once (the same MusicBrainz release, or the same artist, album and track titles) and names the copy to keep: lossless over lossy, then more tracks, then higher resolution, then the one filed under the current rules. `--bin DIR` moves the others there, at their paths relative to the library; nothing is deleted. A copy counts only if the kept one has every track it has, so an album split across folders is not mistaken for a duplicate of itself.
- Replacements that describe the edges of a name (`^\.`, `\.$`, `\s+$`) apply to each path component, as in beets, rather than to every field value inside it. "The Vertigo E.P. [MP3]" had been filed as "The Vertigo E.P- [MP3]", and "R.E.M." inside file names as "R.E.M-".
- An original date of `0000`, which beets writes for an unknown date, no longer files an album under "(0000)"; the release year is used instead.
- ALAC in MP4 is `ALAC` rather than `AAC`, so its folder says `[ALAC]` and it counts as lossless.

- Importing an album that is already filed, every file the same recording in the same place, succeeds and moves nothing. A retry, or a second request queued behind the first, used to fail on the first file already present. A partial overlap is still refused, and nothing is ever overwritten.
- `Importer::check_as_is` answers whether an import as-is would be accepted, and why not, without filing anything.
- `Importer::compare` lines a folder up against one release track by track: pairs with title and length differences, and release tracks with no file and files with no track, for deciding a review.
- `Importer::tracks` returns a folder's files and their tags as an import reads them.
- `import_as_is` takes `Edits`, album-wide and per-file corrections applied before the coherence check, so an edit cannot file what the check would refuse. `Outcome::Imported::release` stays `None` for these.
- `sift import --as-is` (`-A`, as beets' `--noautotag`) and `Importer::import_as_is` file an album by the files' own tags, for releases MusicBrainz does not have. They refuse, saying why, unless the tags describe one album: an album and artist every file agrees on, and a title and distinct track number per file, taken from the file name where the tag is missing. Several artists and no album artist make a Various Artists compilation.
- `Outcome::Imported::release` is optional; it is `None` for an import as-is.
- An album artist of `VA`, `V.A.` or `Various` is searched as "Various Artists", which is how MusicBrainz credits every compilation; the abbreviation found nothing.
- Track lengths may differ by 2% of the track (full penalty at 6%) where that exceeds beets' flat 10 s (30 s). Long sides differ by twenty seconds between a trimmed digital release and a vinyl edit, which the flat allowance read as different recordings; tracks under about eight minutes are judged as before.
- The import log breaks the best match's distance into album, artist, title and length, so a review shows what kept the match from being applied.
- A folder holding an album more than once (FLAC beside WAV, `Track (1).flac` beside `Track.flac`) is imported from one copy of each track, FLAC first; the spares are left in place and logged. Matching every copy counted the spares as extra tracks, and filing them split the album across format-named folders.
- MusicBrainz pacing adapts: refusals widen the gap between requests and successes narrow it again, and when the service's global budget (`X-RateLimit-*`) is nearly spent, requests wait for it to reset. MusicBrainz refuses every client when that budget runs out, so a fixed rate alone cannot avoid it.
- 429, 5xx, timeouts and refused connections are retried, matching beets; previously only 503 was.
- Search hits with as many tracks as the folder are looked up first. Popular albums have a dozen pressings that score alike, and the right one could fall past the lookup limit.
- `ImportError::is_transient` tells a caller whether trying later could succeed, so a service can defer an import rather than fail it.
- First version: MusicBrainz matching, tag writing, Cover Art Archive art, beets config compatibility, fb2k-style path templates, `sift import` and `sift match`.
