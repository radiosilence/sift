# sift

Matches a folder of music against MusicBrainz, writes its tags, embeds cover
art and files it into a library. A library and a CLI; the CLI reads its own
config or an existing beets `config.yaml`, so it can stand in for `beet import`.

The library is published to crates.io as `sift-music`, since `sift` was taken;
it is still imported as `sift`:

```toml
sift = { package = "sift-music", version = "0.18" }
```

The `tagger` feature, on by default, is everything but `sift::format`, the
fb2k-style template engine. A program that only formats paths can turn it off
and build none of the tagger's dependencies:

```toml
sift = { package = "sift-music", version = "0.18", default-features = false }
```

The released binaries allocate with mimalloc, through the `mimalloc` feature.
It is off by default, since cargo accepts one version of mimalloc's native
library in a build and a library that required it would hold its callers to
that version. `cargo install sift-music --features mimalloc` builds the binary
as released.

```console
$ mise use -g github:radiosilence/sift        # or brew install radiosilence/tap/sift,
                                              # or a static binary from the releases
                                              # (macOS: Apple silicon only)
$ sift migrate-config                         # ~/.config/beets → ~/.config/sift
$ sift import ~/Downloads/some-album          # uses ~/.config/sift/config.yaml
$ sift match ~/Downloads/some-album           # show candidates, change nothing
$ sift import --search-id <mbid> <dir>        # apply a specific release
$ sift update                                 # index the library
$ sift ls -a year:1990..1999 format:FLAC      # beets query syntax
$ sift move --pretend                         # what re-filing would change
$ sift duplicates --bin ~/music-bin           # spare copies out of the library
$ sift modify -a album:untru album=Untrue      # fix tags, re-file what moves
$ sift import -L artist:burial                # match library albums again
$ sift mbsync year:2020..                     # refresh from MusicBrainz or Discogs
$ sift missing ; sift bad ; sift stats         # gaps, damaged audio, totals
```

## Using the services politely

MusicBrainz, the Cover Art Archive, Discogs and LRCLIB are run by small
teams and volunteers, and are shared by every tagger that calls them. sift
paces itself against each, but some of that depends on how it is run.

- **Run one sift at a time.** Each process paces MusicBrainz (one request a
  second, slower when refused) and Discogs on its own, so two imports in
  parallel ask twice as fast. Queue folders instead; the service's global
  budget is shared with everyone else.
- **Keep the cache.** Responses are kept under the cache directory
  (`~/Library/Caches/sift` on macOS, `~/.cache/sift` on Linux) for a day
  for searches and a week for releases, and anything older than a week is
  deleted the first time a process uses the cache. Deleting it makes the next
  import of the same albums ask again.
- **Embedding the library:** reuse one `Importer` for the process rather than
  building one per album, since each holds its own pacing gate, and set
  `Config::musicbrainz_contact` to your own project URL or email so
  MusicBrainz can reach whoever is sending the requests.
- **Add what is missing.** An album with no match is usually missing from
  MusicBrainz rather than mismatched. Adding the release there, instead of
  importing with `--as-is`, fixes it for every tagger.

## Why not beets

beets is the reference: the match weights, query syntax, config keys and
path templates follow it, and its distance tests are ported. sift exists
for the places beets does not fit.

- **It is a library first.** koan and séanced file downloads by calling
  sift as a Rust dependency, and expose its commands over GraphQL and MCP.
  From a Rust service, beets is a subprocess: a Python environment and its
  plugins installed beside every deployment, and output to parse.
- **One static binary**, the same on a Mac and a Raspberry Pi, installed
  with mise or Homebrew.
- **The files are the library.** beets keeps metadata in `library.db` and
  queries that, so a tag changed by another tool is invisible until
  `beet update`. sift's index is rebuilt from the files and can be deleted
  at any time.

An existing beets config and library work unchanged, so the two can be run
side by side and beets dropped when sift covers what it was used for.

## Config

sift uses the first of these that exists, unless `-c` names one:

1. `$SIFT_CONFIG`
2. `~/.config/sift/config.yaml`
3. `$BEETSDIR/config.yaml`
4. `~/.config/beets/config.yaml`

sift's own config has the same keys as beets', so a beets config keeps
working as it is. sift reads `directory`, `include`, `import.move`/`import.copy`,
`paths.default` and `paths.comp`, `replace` (in file order), `asciify_paths`,
`original_date`, `per_disc_numbering`, `match.strong_rec_thresh`, the
`plugins` it acts on (`fetchart`, `importadded`, `ftintitle`, `discogs`), the
`fetchart`/`embedart` size, quality and ratio options, whether
`fetchart.sources` names `itunes`, `ftintitle` and
`discogs` options. Everything else is ignored rather than rejected.

`include:` paths are relative to the including file and are read first, so a
tracked base file can hold the shared settings and an untracked per-machine
file the rest:

```yaml
# ~/.config/sift/base.yaml
paths:
  default: "%album artist%/['('%year%') ']%album%/$num(%tracknumber%,2) %title%"
original_date: true
plugins: [fetchart, discogs]
```

```yaml
# ~/.config/sift/config.yaml
include: [./base.yaml]
directory: /Volumes/music
discogs:
  user_token: ...
```

`sift migrate-config` writes a sift config from a beets one (`--from`,
default the beets locations above) into `~/.config/sift` (`--to`): each file
under the same relative name, its `include:` list kept, only the keys sift
reads, and path templates translated to fb2k syntax. Comments are not
carried over, and it refuses to overwrite any file already there.

With `discogs` in the `plugins` list, Discogs is searched beside MusicBrainz
for every import and the two compete on distance. A MusicBrainz release wins
a near tie, since it carries recording and artist ids a Discogs release
lacks. Discogs returns only releases holding every word asked for, so when
the tags find nothing it is asked again without the guests, catalogue number
or edition they name, then by that catalogue number. It is given 20 seconds and left out after that, so its outage
holds nothing up. While MusicBrainz is unavailable, an import goes ahead on
a Discogs match strong enough to apply, even for files that name a
MusicBrainz release; a weaker one is held for review with Discogs'
releases, and with nothing on Discogs it waits for MusicBrainz. It needs a personal access token, from
`discogs.user_token` or the `DISCOGS_TOKEN` environment variable, generated
at <https://www.discogs.com/settings/developers>; `discogs.index_tracks`
(default off) prefixes a medley's sub-tracks with the enclosing index
track's title, as beets' option of the same name does. An album matched on
Discogs carries the release's number in `DISCOGS_ALBUMID`, so
`mbsync` and a re-import go back to that release rather than search again.

With the `chroma` plugin listed and an AcoustID application key in
`acoustid.client` or `ACOUSTID_CLIENT` (registered at
<https://acoustid.org/new-application>; beets' `acoustid.apikey` is a user key
for submissions and does not work for lookups), a folder no candidate
matches strongly is identified by its audio, as beets' `chroma` plugin does.
Each file's first two minutes are fingerprinted, AcoustID names the
MusicBrainz recordings, and the releases most of the files appear on become
candidates. A file heard as a release's track costs nothing for its title,
which is what lets an untagged folder match at all. Lookups are paced at
three a second, so a large box set takes a while, and are kept in the
cache; a failed one leaves that file to its tags.

Path templates are fb2k-style — the template language koan uses, whose engine
this crate carries. A beets template (`$albumartist/%if{$year,($year) }$album`)
is translated on load, so an existing config files albums where beets would
have. `%aunique{}` is dropped: a destination that already exists is refused
instead of disambiguated.

## Decisions

- **Matching** is beets-shaped — a weighted distance over album, artist and
  per-track title and length, with penalties for missing and extra tracks —
  but tracks are paired by disc and track number when the files carry them,
  and by cheapest title-and-length pairing only when they do not. The length
  allowance is beets' 10 s (full penalty at 30 s) or 2% (6%) of the track,
  whichever is larger, since a long side routinely differs by more than ten
  seconds between editions. An album is applied without asking only when it
  is below the threshold *and* complete; otherwise the candidates are
  returned, with what the distance is made of in the log.
- **As-is imports are gated.** Filing by the files' own tags (`--as-is`)
  requires one album and one artist across every file and a title and
  distinct track number for each; otherwise nothing moves and the reason is
  given, since a library filed from bad tags is worse than an album waiting.
  What the files say about the release beyond that (original date, label,
  identifiers) is kept rather than cleared by the rewrite.
- **Every artist on a credit is tagged.** `artist` and `albumartist` keep the
  credit as it reads ("A × B"); `ARTISTS`, `ALBUMARTISTS` and the MusicBrainz
  artist ids hold each artist, as Picard writes them, so a player can list a
  collaboration under both artists without parsing the string. Files tagged
  before this, or by their own tags, are credited by `Importer::credit` (part
  of `enrich`): from the release when MusicBrainz has it, otherwise by
  splitting the credit only where every part is an artist the library
  already holds, since "&", "," and " x " also occur inside band names.
- **Classical releases are credited by their relationships.** MusicBrainz
  credits a classical release as its sleeve does ("Dvořák; Royal
  Philharmonic Orchestra, Antal Doráti") and each track to the composer, so
  taken as they stand no track names who plays it, and one composer goes by
  several names. sift credits album and track alike, "Antonín Dvořák; Royal
  Philharmonic Orchestra, Antal Doráti": the composers, then the performers,
  soloists first, then orchestras, ensembles and choirs, then the conductor,
  all by their own MusicBrainz names, or where those are in another script
  their sort names in natural order ("Pyotr Ilyich Tchaikovsky"). The credit
  tells one recording of a work from another, and `ALBUMARTISTS` and
  `ARTISTS` name each artist in it, so a player that reads them lists every
  Dvořák album under Dvořák. A track is credited differently from its album
  only where it is by another composer, orchestra or conductor, or has a
  performer the album does not name; a movement one of the album's soloists
  sits out is not. Where the release's credit names no performer, the album
  gains those on every track; where it names no composer, it gains one only
  when every track is theirs, so a recital of Chopin, Liszt and Ravel keeps
  the release's own credit and its tracks name the composers. A track with
  no performer relationships takes the album's. `COMPOSER` and `CONDUCTOR`
  are written per track. A release counts as classical when its recordings
  perform works with composers and either its credit names a composer who
  performs on none of them beside an artist who is not a composer, or
  MusicBrainz's genres for it include a classical one with at least a third
  of the top genre's votes, so one stray "classical" tag on a rock album
  does not count. Songs have works too, but their writers perform them, are
  credited alone (a songwriter's session band counts only when the release
  credits it), or are not credited on the release, so popular music is
  credited as before, and its `COMPOSER` is left as the file has it. A
  composer performing their own work (Bernstein conducting Bernstein) is
  recognised only through the genres. Everything comes from the one release
  lookup, so it costs no extra request; re-importing an album applies it.
  MusicBrainz leaves the recordings' relationships out of a release of more
  than about 500 tracks, so such a box set is credited as any other release.
- **Another release of an album goes beside it.** When the folder an album
  would be filed in already holds a different release, as a second
  recording of a work by the same performers does with the default path,
  which has no year, the album is filed as "Album (1959)" by its
  year, or "Album (2)", "Album (3)" where that is taken too. A re-import of
  the release already there still files into its own folder, and a
  replacing import still sets the old copy aside.
- **Every album is typed.** `RELEASETYPE` (`MusicBrainz Album Type` in ID3
  and MP4) holds the release group's types as Picard writes them, lower case
  and primary first, since players sort an artist's singles and EPs apart
  from albums by it. A Discogs match takes its type from the release's format
  descriptions. An as-is import, or a release that names no type, is typed
  by the stores' rule: up to three tracks under half an hour (none over ten
  minutes) is a single, up to six under half an hour an EP, anything longer
  an album. `enrich` types albums filed without one.
- **Library writes can be previewed.** `Importer::credit_plan`,
  `Importer::enrich_plan` and `Importer::rematch` return what `credit`,
  `enrich` and `reimport` would write (each file's credits and their source,
  genres, each track's lyrics, the release a re-import would apply and why it
  might stop for review) without changing a file, so a front end can show a
  change before making it. Gain is the exception: measuring it decodes every
  file, so it is only done to write it, and `enrich` skips it for an album
  whose files all carry album gain. `Importer::retag_plan` lists every
  field a re-tag from a chosen release would change in each file, where each
  file and the album's other files would go, and whether the cover would be
  replaced. A hand edit is previewed with `Track::apply` and `meta::diff`.
  `Library::set_added` restamps an album a re-import moved, so it keeps the
  date it first arrived.
- **One copy of each track.** A folder holding an album in two formats, or
  with `(1)` duplicates, is imported from the best copy of each track.
- **Nothing is overwritten.** Every destination is planned and checked before
  any file changes, including case-insensitive collisions on macOS. Each file
  claims its name with `create_new` before it moves, and a move across
  filesystems goes through a synced, length-checked temporary file.
- **Untrusted tags** cannot escape the library: a slash in a value never
  becomes a directory, empty or relative components are refused rather than
  dropped, and the final path is checked against the library root.
- **Copying leaves the source byte-identical**; tags are written to the copy.
- **MusicBrainz** is called at most once a second with an identifying user
  agent. The service also has a global budget shared by every client, and
  refuses everyone when it runs out, so pacing adapts: refusals slow requests
  down, successes speed them back up, and a nearly spent budget is waited out.
  Refusals, server errors and dropped connections are retried for up to 45
  seconds, honouring `Retry-After`. A request still refused then reports
  MusicBrainz unavailable, and requests after it fail at once, without being
  sent, for whichever is longer of the service's last requested wait and a
  rest of half a minute that doubles with each give-up in a row up to ten
  minutes: an
  embedder queueing many imports learns of an outage in seconds and can put
  them off, rather than each import sitting through its own minutes of
  retries, and a long outage is asked about less and less often. The CLI waits
  such a rest out between albums. Under load MusicBrainz sheds searches
  across the whole service (a 503 in its `search` rate-limit zone with
  `Retry-After: 0`); that is retried after a few jittered seconds without
  slowing the client, and a search that still gives up rests only searches,
  on the same doubling rest, until a search is answered, so lookups by id
  carry on.
  Responses are cached on disk so a retried import asks for nothing twice.
  Cover art comes from the Cover Art Archive's own thumbnails, so no image is
  decoded or re-encoded here. The Apple Music catalogue is searched only for
  an album neither its release (on Discogs or the Cover Art Archive) nor its
  files have a cover for, once per import, and never for a Various Artists
  compilation.
- **Progress.** An embedder that shows imports as they run wraps the call in
  `sift::progress::scope`, which hands it each stage the import reaches
  (searching MusicBrainz, comparing candidates, a wait on MusicBrainz with
  its reason and length, fingerprinting, Discogs, cover art, writing tags,
  moving into the library, ReplayGain, genres, lyrics), so a slow step can be
  told from a stuck one.

- **The library index is derived, never authoritative.** `sift update`
  reads the files into SQLite so queries are milliseconds instead of a read
  of every file; it holds nothing the files do not, and beets' own
  `library.db` is never read or written, since its schema is beets'
  internals. Queries are evaluated in Rust rather than translated to SQL, so
  their semantics are beets' exactly. The one thing a scan writes to the
  library is a deletion: hidden `.sift-*.tmp` copies more than an hour old,
  left by a tag write or move that was interrupted.
- **Changing the library is album-at-a-time and planned first.** `move` and
  `duplicates --bin` check every destination before any file moves and leave
  an album alone rather than move part of it. Duplicates are moved to a bin,
  not deleted, and an album is one only when the copy kept has each of its
  tracks at the same length, by MusicBrainz recording id or by title and
  artist. Titles are compared word by word, guest credits and a dropped letter
  aside, and any word only one of them has makes it another version, since no
  list of such words ("dub", "live", "en vivo") is complete; an album's title
  may differ only by a bracket about its packaging, such as "(Deluxe
  Edition)". Artists may differ by the names one credit adds, "Burial" and
  "Burial & Four Tet", and a file that names none matches nothing. A real copy
  left in place costs less than music binned by mistake. Discs of one album
  filed in separate folders join when their tags name one album and artist and
  no disc is in both; a cover whose name is taken is kept as
  `cover (disc 2).jpg`. Joining, and changing an album, disc or track number
  with `modify`, fills in disc and track totals that are absent or too low.

Many of these came from koan, where each was a bug first.

## Development

`mise run setup:hooks` installs a pre-commit hook that formats; `mise run check` runs what
CI runs. A change adds a changelog fragment under `changelog.d/unreleased/`
(see `changelog.d/README.md`) rather than editing CHANGELOG.md, which is
generated, so open pull requests do not conflict on it.

CI and the release are one workflow, `.github/workflows/ci-cd.yml`. Its
`changes` job reads the diff (against the base for a pull request, against
the last main commit whose run passed for a push) and says which domains it
touches: `rust` (code, manifests, toolchain), `dist` (the Linux release
binaries) and `apple` (the macOS job). A pull request runs the checks on Linux
and builds nothing: `dist`, `apple` and the crate's packaging run on main.
Each job runs only for its domain, so most jobs skip on a documentation
change; that is expected. The ruleset requires one status, `Checks`, which
passes when every job either passed or was skipped. Changes under `.github/`
count for every domain, and Markdown counts for none. To add a domain, give
`changes` an output and an allowlist of paths for it, put the new job under
that output's `if:`, and add the job to `Checks`'s `needs`.

`mise run release patch|minor|major` opens a release pull request with the
version bumped and the changelog written; the Release workflow does the same
from GitHub. Merging it publishes `sift-music` to crates.io, then the GitHub
release with the Linux binaries, then the notarised macOS binary once its
slower build finishes, then the Homebrew formula. CI creates the tag;
tags are never pushed by hand. If a publish fails, running CI on main by hand
retries whatever is not yet released. A macOS build that fails after the
release is out is retried by re-running the release run's failed jobs
(`gh run rerun <id> --failed`).
