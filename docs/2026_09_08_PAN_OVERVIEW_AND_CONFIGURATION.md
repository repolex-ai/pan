# Pan — overview and configuration

Pan is a media store. It keeps media files, writes what it knows about each
file into the file's own XMP metadata, describes every file in a graph, and
searches by graph pattern and by vector similarity. It can fill in metadata by
calling models (a caption, an embedding, a pose, regions), but it does not
decide what those models should be asked. That comes from configuration and
from the ontologies installed for a store.

Two programs, one crate:

- `pand` — the daemon. One per machine. The only thing that writes to a store.
- `pan` — the command line. A client of `pand`. Never touches a store directly.

Things marked **planned** in this document are designed but not built yet.
Everything else is running today.

## Quick install

```sh
git clone git@github.com:repolex-ai/pan.git && cd pan
cargo install --path . --locked        # installs pand and pan
```

Then `pand start` in a terminal. It runs there and stops with `pand stop`.

## Pan as a solo store

A store is one folder. Media goes in with `pan put <file>` and is copied
into the store's media root. Everything Pan derives sits beside it, by media
kind, then by what the file is.

```
<media root>/                          the store's media, one folder per media kind
└── image/
    ├── img/                               pixels: the pictures and their renditions
    │   ├── original/YYYY/MM/DD/           what arrived, when it was not PNG; kept, never read again
    │   │   └── 20260907-043526-v5ha2dfd.jpg
    │   ├── source/YYYY/MM/DD/             THE image: always PNG, XMP written in, what every stage reads
    │   │   └── 20260907-043526-v5ha2dfd.png
    │   └── jpg/YYYY/MM/DD/                derived JPEG sizes, named by long edge; the thumbnail is _512
    │       └── 20260907-043526-v5ha2dfd_512.jpg
    └── enrichment/                        model output: records about the picture
        ├── caption/YYYY/MM/DD/            one N-Quads record per model run, the raw answer inside
        ├── segment/YYYY/MM/DD/            regions per noun (bbox, polygon, score), plus the server's answer as .json
        ├── pose/YYYY/MM/DD/               keypoints per person, plus an overlay image
        ├── depth/YYYY/MM/DD/              one depth map per image, plus the server's answer as .json
        ├── face/YYYY/MM/DD/               one record per face and one .npy per face, plus the server's answer as .json
        └── embed/YYYY/MM/DD/              one .npy per image, plus the server's answer as .json

<store root>/                          the store itself
├── pan.yml                            the store's own settings (today: its id)
└── _ignore/
    ├── ImageSet/                      one N-Quads file per set
    ├── oxigraph/                      the graph: every fact about every file
    └── hnsw/<model>/                  the vector index, one per embedding model
```

A bare store puts its media root inside `_ignore/media/`. When a media volume
is configured, the media root is `<volume>/_pan/<first 6 chars of the store
id>/pan/` and the folder above is what you find there. The full layout, with
the naming rules, is in `docs/2026_09_21_PAN_FILE_LAYOUT.md`.

The source image is always PNG. A JPEG, WebP, GIF or TIFF that arrives is
converted once, and the bytes as delivered are kept under `img/original/`.

The file name of a stored image is `<local date>-<local time>-<id>.<ext>`.
The id is the last eight characters and is the same id the graph uses:
`<pan/Image/v5ha2dfd>`.

The image's XMP carries everything Pan knows about it under the `pan`
namespace: id, creation time, path, type, the source file it was made from, size, the short and long
descriptions, the scene objects, the scene fields, the thumbnail, and one
reference per model run. What a producer wrote into the file before it
arrived is kept untouched, and its statements load into the graph as written.

Three `pan` fields a producer may write are honoured on arrival; every other
`pan` statement in an arriving file belongs to a previous store and stays
out. `pan:relatedToId` names what the image belongs to, a Moment or a set.
`pan:mediaCreatedDate` says when the media itself was made, and
`pan:renderRequestDate` (pan.ttl 0.4.25, 2026-11-12) when its render was
asked for, the fact that joins a generated image back to the conversation
that requested it however long the render took; each is an RFC3339 date
with its zone, at most one, and a file whose value is not one is refused
whole. A `pan:relatedToId` naming `<pan/ImageSet/id>` that does not exist
yet makes the set, with that id, as the image lands.

A producer can also add statements to an image that is already stored, the
same RDF/XML it would have written into the file before delivery:
`POST /pan/media/{id}/xmp` with the `rdf:Description` elements as the body,
`Content-Type: application/rdf+xml`. They are read with the rules above,
appended to the file's XMP as written beside the Descriptions already there,
and loaded into the graph. Nothing a producer wrote earlier is edited. A
`pan` field a producer may not write is refused by name, so nothing is
dropped in silence; a second `pan:mediaCreatedDate` is refused whole.

## Pan as an indexer of existing media — planned

A store can point at media that already exists, wherever it is, and index it
in place. Nothing is copied or moved. Pan writes XMP into the files it can
(JPEG, PNG, DNG) and a standard `.xmp` sidecar next to the ones it cannot
(camera RAW).

```
/Volumes/photos-2019/                  your folder, untouched
├── IMG_0001.jpg                       gets XMP written in
├── IMG_0002.cr2
├── IMG_0002.xmp                       sidecar for the RAW
└── .pan/                              the store, travelling with the photos
    ├── pan.yml                        media root: ".", stages, prompts, ontologies
    └── _ignore/
        ├── oxigraph/
        ├── hnsw/
        └── derived/                   thumbnails and model records, out of your folders
```

The store lives next to the photos, so the graph and the thumbnails go where
the drive goes. The daemon serves the store while the drive is mounted.

## Pan as part of the Subtexture stack

One `pand` per machine serves every store on it. In Subtexture each agent has
its own store inside its soul repository, and one daemon serves all of them
with one set of model endpoints. Rendering (Horae) delivers finished images
straight into a store with the producer's metadata already in the file.
git-lex reads each store's graph directly, so a soul's own knowledge and its
media answer one query. Syrinx does the same across every store on the
machine.

**Planned:** stores are served in the order they are listed. A stage moves on
to the next store only when the one above it has nothing pending, so the
agents' work comes first and other collections are filled in when the models
are idle.

## Configuration

### File locations

| File | Scope | What it is for |
|---|---|---|
| `~/.config/pan/config.yml` | this machine | the daemon: port, the stores it serves, model endpoints and their auth, concurrency ceilings, backfill floor |
| `~/.config/pan/prompts/<name>` | this machine | prompt text, plain text, one file per stage; the config names the file |
| `~/.config/pan/logs/calls/YYYY-MM-DD.jsonl` | this machine | the model-call log: one JSON line per call, by local day; files older than `log_keep_days` are removed at start and once a day |
| `<store>/pan.yml` | one store | the store's id; **planned:** its media root, which stages run, which prompt file each uses, its backfill floor, which ontologies apply |
| `<store>/_ignore/` | one store | the graph and the vector index; never edited by hand |
| `~/.config/pan/ontology/pan.ttl` | this machine | the ontology the running pand was built with, rewritten at every start; read it, do not edit it |
| `~/.config/pan/ontology/subtexture.ttl` | this machine | the base ontology pan.ttl stands on (Thing, Set, NamedGraph and the universal properties), written beside it at every start since pan.ttl 0.4.27 |
| `~/.pan/logs/pand.log` | this machine | the daemon's log, also printed in the terminal that started it |

### The daemon file, `~/.config/pan/config.yml`

```yaml
stores:                                  # every store this daemon serves, in priority order
  - /Users/me/repos/squad/agent-a        # a soul repo: store at <repo>/.pan, squad/username from its .lex/repo.yml
  - ~/.pan                               # a bare store: id from its own pan.yml
default: ~/.pan                          # where `pan put <file>` lands when no store is named
media_volume: /Volumes/p02/_pan          # media root = <volume>/<6-char id>/pan; omit to keep media in the store
port: 7401
backfill_since: "2026-09-07T04:15:45-07:00"   # images created before this are not sent to models
log_keep_days: 30                        # days of model-call log files kept under logs/calls/
models:
  caption:
    url: http://127.0.0.1:1215/percept/vlm
    model: qwen/qwen3.8-27b              # the provider's own name, sent as written; Pan labels records qwen3-8-27b
    prompt: caption.md                   # a file in ~/.config/pan/prompts/
    extra_body: { ... }                  # provider settings passed through untouched
    enabled: true
  embed:  { url: ..., model: qwen3-vl-embedding-2b }
  pose:   { url: ..., model: rtmw-x-l }
  segment: { url: ..., model: sam3, enabled: false }
```

Every stage is optional. A missing config file means one store at `~/.pan`
and no model stages.

A pass keeps six requests in flight to the stage's one address, sending
the next image as each answer comes back, and rests five seconds only when
nothing is pending. A fixed number, the same for every server; Pan never
asks or learns what a server can take. Pan does not count what the server can take and
has no second address for a stage: a call the server refuses (429, 503, a
timeout) is asked for again on a later pass, and a server that cannot be
reached at all holds the stage for a few seconds before the next try
(goodlux, 2026-10-08).

### The model-call log, `~/.config/pan/logs/calls/`

Every call pand makes to a model writes one JSON line to the file for the
current local day. The line holds what happened, never what was sent or
said: no image bytes, no answer text.

```json
{"time":"2026-09-16T10:42:07.318-07:00","store":"7r1pl3f0rc3/s3lk13","id":"ygjjmvkw","stage":"caption","model":"qwen/qwen3.8-27b","url":"http://127.0.0.1:1215/percept/vlm","request_bytes":812344,"status":200,"latency_ms":9412,"response_bytes":3120,"outcome":"recorded","error":null}
```

- `status` is the HTTP status, or null when no answer came back at all.
- `request_bytes` is the payload (image plus text or JSON body), not the
  wire size.
- `outcome` is one of `recorded` (the answer was written), `unreachable` (the
  server could not be reached, the stage held), `quota` (the provider account is out of credit, the
  stage held), `transient` (asked again later), `terminal` (this image is
  never asked again by this stage).

`log_keep_days` in `config.yml` says how many days of files to keep; absent
means 30, and 0 is refused. A day's cost is one `jq` away:

```sh
jq -r 'select(.outcome=="recorded") | .stage' ~/.config/pan/logs/calls/2026-09-16.jsonl | sort | uniq -c
```

A log write that fails is a warning in the daemon log, once; it never stops
a stage. The daemon's own log, `~/.pan/logs/pand.log`, is unchanged.

### The store file, `<store>/pan.yml`

Today it holds two lines, the store's org and its name; pand addresses the
store as `/pan/{org}/{store}/…`. Each is `default` when not written, so a Pan
set up on its own serves `default/default`. A store a squad shares names the
squad: `org: 7r1pl3f0rc3` and `storage_id: salon`. (A soul's own store needs
no `pan.yml`: its org and name are the `squad:` and `username:` of the soul's
`.lex/repo.yml`.) **Planned** shape for the rest:

```yaml
org: default
storage_id: default
media: in-place                          # or a path; absent = the daemon's media volume
stages: [caption, embed]                 # which of the daemon's stages run on this store
prompts:
  caption: prompts/caption.md            # a file beside this one, or a kit-shipped prompt
backfill_since: none                     # this store wants everything captioned
ontologies: [pan]                        # what vocabulary a model answer may use here
```

A soul store gets its id from the repo and its vocabulary from the kits
installed in the repo, so it needs none of the planned lines.

### Setting facts by hand

Three facts on an image belong to a person, not a model: a star rating, a
pick, and a reject. They are written onto the image like every other pan
fact, into the graph and into the file's XMP, so a rating travels with the
file and needs no second database (goodlux, 2026-09-16).

```sh
pan set   '<pan/Image/k7m2p9x4>' rating=4 isPicked=true
pan unset '<pan/Image/k7m2p9x4>' rating
```

| property | value | meaning |
|---|---|---|
| `rating` | whole number 0 to 5 | star rating |
| `isPicked` | `true` or `false` | a pick |
| `isRejected` | `true` or `false` | a reject |

Setting overwrites: an image has at most one of each. Over HTTP the same
request is `POST /pan/media/{id}/set` with one JSON object keyed by property name,
and `POST /pan/media/{id}/unset` with a list of names. The three above are the
usual ones, but any property pan.ttl declares on an image can be set the
same way, including the captions and scene fields the caption stage writes
and the facts pand records at ingest. pand checks every key against pan.ttl
before writing anything: a name the ontology does not declare is refused
with the list of what it does declare, and a value outside the declared
range (a rating of 6, a pick of `yes`) is refused naming the expected type.
A new field is declared in pan.ttl first; the command reads the list from
the ontology.

One key on these commands is a link rather than a value: `relatedToId`.
Its value is a reference to another thing in the same store, written the
way a file writes it, `<pan/ImageSet/id>`, `<pan/Image/id>` or
`<pan/Video/id>`. Setting it adds the link and leaves the links already
there, because an image holds several: one per set it is in, one per image
it was made from. A link to a set is set membership, the same edge
`pan imageset add` writes, with the same rules (the set exists, the media is
an image). Unsetting names the one link to drop; bare `relatedToId` is
refused, since it would take the image out of every set at once (goodlux,
2026-11-12).

```sh
pan set   '<pan/Image/k7m2p9x4>' relatedToId='<pan/ImageSet/4f0a9e2c>'
pan set   '<pan/Image/k7m2p9x4>' relatedToId='<pan/Image/b3d81c0e>'   # made from this one
pan unset '<pan/Image/k7m2p9x4>' relatedToId='<pan/Image/b3d81c0e>'
```

A reference outside Pan, such as Horae's `<copia/Moment/id>`, is the
producer's to write: in the file's XMP before delivery, or afterwards with
`POST /pan/media/{id}/xmp`. The set route refuses it and says so.

Since pan.ttl 0.4.24 (2026-11-11) the prompt that asked for a generated
image or clip has its own field, `pan:renderPrompt`, set like any other and
written into the file. It is for the prompt as a person or agent gave it;
`pan:renderRequestInformation` stays the generator's own request record,
verbatim, when the file carries one. A producer that hands over a bare file
sets both the file and its fields in one command:

```
pan put photo.jpg renderPrompt="a 50mm medium shot of ..." renderRequestDate=2026-11-12T09:14:02-08:00 description="..."
```

`renderRequestDate` (pan.ttl 0.4.25) is when the render was asked for, as
an RFC3339 date with its zone. It is the fact that maps a generated image
or clip back to the conversational moment that requested it, and it is
distinct from `mediaCreatedDate` (when the file was made) and
`createdDate` (when it reached Pan), because the lag between asking,
rendering and delivery can be long. A producer may also write it into the
file's XMP, like `mediaCreatedDate`.

The file goes in first, then the fields; a JPEG's own XMP is not read on
the way in (the file is converted to PNG and only a PNG's packet is
loaded), so this is the way a bare JPEG's prompt reaches Pan.

### Running one stage again for one image

```sh
pan redo '<pan/Image/k7m2p9x4>' embed
```

forgets that stage's result for that image: the reference, its records,
the files they name (record, server reply, vector, depth map, overlays,
masks), the vector index entries for embed and face, and the completion date. The
image's XMP is rewritten without the reference, and the stage picks the
image up again on its next pass. The caption's own fields stay on the image
when the embed stage is redone; redoing caption replaces them when the new
caption lands. Over HTTP: `POST /pan/media/{id}/redo` with `{"stage": "embed"}`;
stages are caption, embed, segment, pose, depth, face.

### Searching

`POST /pan/search` ranks images by how close their embedding is to a query, and
takes the query in one of three forms: `vector` (floats in the index's own
space), `like` (a stored image, `<pan/Image/x>` or its bare id, whose own
vector is the query; it is left out of its own hits), or `text` (pand sends
the words, and no image, to the configured embed endpoint and searches with
the vector that comes back, so a client only ever talks to pand). `where` is
optional SPARQL constraining `?s`, the image, with `pan:`, `copia:` and
`git-lex:` declared; it runs first and the ranking happens among the images
it admits, so `"where": "?s pan:relatedToId <https://repolex.ai/pan/ImageSet/x> ."`
searches inside one set, and `FILTER NOT EXISTS` searches everything else.
Without `where` there is no graph pass at all. `k` is how many hits (default
10); `index` names the embedding model (default the one pand is configured
with). The answer is `{"hits": [{"id": "<pan/Image/x>", "score": 0.93}]}`,
score being cosine similarity. Only images that already have a vector can be
hits; the others are simply absent. The query's own pattern is run before
the `?s a pan:Image` check: the query engine joins in written order, and the
other order cost a scan of every image on a 203k-image store (goodlux,
2026-11-04). A search by text fails with 503 while the embed endpoint is
down, since the vector has to come from the same model as the index.

`GET /pan/media/{id}/embedding` returns one image's stored vector as the `.npy`
file pand wrote (float32, shape `(dim,)`), `?index=` naming another
embedding model's index when a store has more than one.

`GET /pan/{org}/{store}/embeddings` returns every vector in a store's index, one
line per image (`application/x-ndjson`): `{"id": "<pan/Image/x>",
"vector": [floats]}`. The `X-Pan-Dim` and `X-Pan-Count` headers say the
vector length and how many lines follow. `?index=` picks the model as
above. `?since=2026-11-04T08:00:00-08:00` (RFC3339 with a zone) returns
only the images whose embedding record was produced at or after that
instant: new images, and images embedded again. So a client takes the whole
index once, keeps the time it asked, and then asks with `since` for what
changed; the same lines come back in the same shape, and it overwrites by
id. The snapshot is taken in memory and released before the first byte goes
out, so a reader on a slow link does not stall search. The lUX store's
70,800 vectors are 1.8 GB as text, 9 s over loopback.

Over a network the same route has three cheaper forms. `Accept-Encoding:
gzip` (or `zstd`) compresses the text about 3.5 times. `?format=f32` and
`?format=f16` send binary instead: a stream of records, each one byte of id
length, the bare id in UTF-8, then `dim` little-endian floats (`X-Pan-Dtype`
says `float32` or `float16`; the half floats are converted from the stored
values at send time, so `f32` is exact and `f16` is for a client that will
reduce them anyway). Floats barely compress, so the binary forms are sent
as they are. Every form carries `X-Pan-Snapshot`, the server's own RFC3339
instant the copy was taken, and a client sends that back as its next
`?since=` rather than its own clock, so two machines whose clocks disagree
neither drop rows nor repeat them. These routes are what a client on
another machine uses instead of reading the store's files (asked for by
pan-ui, 2026-11-04).

### Faces like this one

The face stage (pan.ttl 0.4.21, 2026-11-09) writes one `pan:Face` record per
face the model found, reached from the image through `pan:faceData` and
`pan:item` like every other stage's records. Each record carries the box,
the five landmarks, the head pose, the score and the path of its identity
vector; the vector itself sits in a second index, named after the face model
(`buffalo-l`), under the Face record's id rather than the image's, because an
image has many faces. `GET /pan/faces/{id}/similar?k=10` takes a Face id in any
form and answers with the nearest other faces, each with the image it is in
and a cosine score; the model's own rough line for "same person" is about
0.4. A Face is not a person: nothing in the graph says whose face it is.

### Video

An MP4 or MOV delivered to `POST /pan/media` with `Content-Type: video/mp4`
or `video/quicktime` becomes a `pan:Video` (pan.ttl 0.4.22), IRI
`<pan/Video/id>`, stored as delivered under `video/img/source/`: nothing is
converted. pand reads the file's own header for `pan:duration` (seconds)
and `pan:frameRate` (frames per second), and the picture size for
`pan:width` and `pan:height`; a producer never sends those. The thumbnail
is the first frame, taken with ffmpeg, which is the one outside tool video
needs on the machine. A file that calls itself video and does not begin
like an MP4 or MOV is refused whole.

Pan's XMP block goes into the video as the last box of the file, in the
`uuid` box every XMP reader looks for, so exiftool and the like read it the
same way they read a PNG's. Setting a rating, a flag, a description or a
`relatedToId` to the image the clip was made from rewrites that one box in
place: a 200 MB film changes by a few kilobytes at its tail and the picture
data is never touched. Whatever XMP the file arrived with stays beside
Pan's block and its facts land in the graph, as for images. One shape is
refused: a file whose XMP box sits before other boxes, since growing it
would move the picture data and every offset in the header with it; move
the box to the end (exiftool does) and deliver again.

`GET /pan/media/{id}` streams the file and honours a `Range` header, which is
how a browser's player seeks, answering `206` with `Content-Range`. The
image stages never see a video: caption, embedding, pose, segment, depth
and face are declared on images. A video embedding is its own stage when
its model exists.

### Rebuilding a vector index

Each vector index is two files under `<store>/.pan/_ignore/hnsw/<name>/`:
`index.usearch` and `keymap.json`. Since 2026-11-10 a save writes each one
beside its target as `.index.usearch.partial` and `.keymap.json.partial`
and renames it into place, so stopping pand at any moment leaves the pair
on disk whole. Before that the file was written in place, and a `pand stop`
during a save cut the lUX face index short; every face write on that store
then failed with the index library's own words. A damaged index now fails
its first write with the file's path and this:

```
POST /pan/7r1pl3f0rc3/s3lk13/indexes/buffalo-l/rebuild
```

That reads every record in the graph whose `pan:model` is the index name
and that carries a `pan:vectorPath`, loads each `.npy`, builds the index
again and saves it over the damaged one. An image embedding is keyed by its
image, a face by its Face record, the same as when the stage wrote them.
Nothing is written to any index while it runs. The answer says how many
vectors went in and names, up to twenty, any record whose `.npy` is no
longer on disk; those stay out until the stage runs again for their image.
An index name the graph knows nothing about is refused rather than written
empty.

pand saves a changed index every thirty seconds and when it stops, not
after every write: a save rewrites the whole file, and doing it per image
(as pand did until 2026-11-11) wrote the disk at about 500 MB/s and held
the face stage to one image a second. A `pand stop` or `pand restart`
saves on the way out. A kill that does not (`kill -9`, a power cut) can
lose the last thirty seconds of vectors from the index and from nowhere
else; the rebuild above puts them back.

### What changed since

Every record carries `pan:updatedDate`: when its own file was last written,
by any route (a rating or flag set or unset, a stage's result, a producer's
XMP add, a set's creation). It equals `pan:createdDate` at ingest and pand
moves it on every rewrite of the file. A producer never sends it. A record
from before pan.ttl 0.4.20 (2026-11-06) carries it from the first time it is
written after that; nothing is backfilled.

A reader that caches a store's images asks what changed:

```
GET /pan/7r1pl3f0rc3/s3lk13/images?since=2026-11-06T08:00:00-08:00
```

The answer is one JSON object: `snapshot`, pand's instant to send back as
the next `since`, and `images`, the images whose file was written at or
after `since`, oldest first, each as `id`, `updated_date`, `rating` (0 when
unrated), `is_picked` and `is_rejected` (false when absent). A cleared mark
is a row like any other, so a reader learns a pick was removed. Without
`since`, every image carrying the date. The snapshot is taken before the
read and never later than a write still in flight, so a change landing
during the call comes again next time rather than never; a reader keeps the
newest state it has seen per image. `gzip` and `zstd` when `Accept-Encoding`
asks. Adding an image to a set rewrites the image's file, so membership
changes appear here as rows for the image; a set's own `updated_date` is on
`GET /pan/imagesets`.

Videos have their own sets, `pan:VideoSet`, since pan.ttl 0.4.26
(2026-11-12): the clips of one film, say. `pan videoset create|list|show|
add|remove|delete` are the same six commands as `pan imageset`, over
`/videosets` instead of `/imagesets`, and a clip's membership is
`pan:relatedToId <pan/VideoSet/id>` on the clip, written into its file. A
VideoSet takes videos only and an ImageSet images only; every door checks,
including `relatedToId=` on `pan set` and a file that arrives naming the
set. A clip's link to the still it was made from is a plain
`relatedToId='<pan/Image/id>'`, set the same way.

A set's id is its readable name (goodlux, 2026-11-13: the identifier itself
is the clear name, for both kinds). `pan videoset create
20261104-uncharted-style-prudhon-chalk "Uncharted, Prudhon chalk style"`
makes `<pan/VideoSet/20261104-uncharted-style-prudhon-chalk>`; over HTTP
the same is `{"id": "...", "description": "..."}` to `POST /pan/videosets` or
`POST /pan/{org}/{store}/videosets`, and `/imagesets` the same way. The id is
letters, digits, `-` and `_`, 1 to 200 characters, and must not already be
a media id or a set of either kind: a taken id is answered 409, a malformed
one 400, and nothing is written. Without an id the set gets a random
eight-character one. On the command line a store comes first, `pan videoset
create <org/store> <id> "<description>"`; a store in the id's place is refused
by name.

A set is destroyed with `pan imageset delete '<pan/ImageSet/id>'`, or
`DELETE /pan/imagesets/{id}` over HTTP. Every member's link to the set is
removed, in the graph and in the member's file, and the set's node and file
are deleted; the answer lists the members that were unlinked. There is no
undo, so the command says what it is about to do and asks for the set id
to be typed back before it does it (goodlux, 2026-11-12). Each unlinked
member rewrites its file, so a deletion shows up in the change feed above
as one row per member.

### Moving facts from one namespace to another

A producer's facts are loaded as written, so a producer that changes the
spelling of its namespace leaves a store with the same field under two
IRIs. `POST /pan/{org}/{store}/rename-namespace` with `{"from": "…", "to": "…"}`
moves every fact in that store whose predicate (or IRI value) sits under
`from` to the same name under `to`, in the graph and in each image's XMP,
one image at a time. The answer says how many images were rewritten and how
many facts moved; running it again does nothing. An image whose file cannot
be rewritten has its facts put back and the call stops there, so no image
disagrees with its own file. Added for the copia facts that arrived under
`https://repolex.ai/ontology/kit/copia/` before the namespace settled on
`https://repolex.ai/ontology/copia/` (goodlux, 2026-10-03).

### How a model answer becomes metadata

The caption prompt asks the model for one JSON object whose keys are Pan
property names: `shortCaption`, `longCaption`, `sceneObjects` (a
list), and the twelve scene fields (`sceneCamera` … `sceneLocation`). Pan
writes them onto the image, in the graph and in the XMP, and refuses the
whole answer if a key is not declared in pan.ttl. The prompt is the schema.
The model's raw answer is kept verbatim in the caption record beside the
image.

The order of the stages follows from the data. Segmentation is prompted with
`sceneObjects`, and the embedding is built from the image together with its
two captions and the render request the file arrived with (the scene fields,
scores and critiques stay out of it), so both wait until the caption stage
has written its fields.
Pose needs nothing and runs at once.

## Dates are xsd:dateTime

A date in the graph is an `xsd:dateTime`, never text (goodlux, 2026-11-15).
Text orders by its characters, so two dates either side of a clock change
come out in the wrong order, and a text value and a typed value of the same
property sort apart. Since that day all six date properties are typed by
every route and in every file pand writes: the producer's
`pan:mediaCreatedDate` and `pan:renderRequestDate` (from a file's XMP,
`POST /pan/media/{id}/xmp` and `POST /pan/media/{id}/set`) and Pan's own
`createdDate`, `updatedDate`, `producedDate` and `enrichmentCompleteDate`.
XMP itself still carries a date as plain text; pand puts the type on as it
reads. The JSON routes return the same strings as before. A SPARQL query
that compares one of these against a plain string literal matches nothing:
compare against `"..."^^xsd:dateTime`. A store that held text values from
before is brought into line with `POST /pan/{org}/{store}/retype-dates`, which
changes the graph only, reports per property how many values it retyped,
and names any value that is not an RFC3339 date with a zone instead of
touching it.

## Changing a set, and queries nobody waits for

A set's creation date and description can be changed after it is made
(goodlux, 2026-11-15): `pan imageset set '<pan/ImageSet/id>'
createdDate=2026-11-04T18:30:00-08:00 description="..."`, the same under
`pan videoset`, or `POST /pan/imagesets/{id}/set` and `/videosets/{id}/set`
with `{"createdDate": "...", "description": "..."}`, either key or both. The
date is RFC3339 with a zone and says when the grouping was made; the
members are not touched and the id does not change. An empty description
removes it. Any other key is refused.

## Titles

Since pan.ttl 0.4.28 (2026-11-16) anything Pan stores can carry a title:
one short line of text, any characters, naming the thing for a person. It
is `pan:title`, Pan's spelling of the base ontology's `subtexture:title`.
It is never required and pand never makes one up.

- On an image or a video: `pan set '<pan/Image/id>' title="Low tide, north
  jetty"`, or `title` in the body of `POST /pan/media/{id}/set`. It is written
  into the file's XMP like every other field.
- On a set: `title` in the body of `POST /pan/imagesets` and `POST /pan/videosets`
  when the set is made, or later with `pan imageset set '<pan/ImageSet/id>'
  title="..."` and `POST /pan/imagesets/{id}/set` (the same under `videoset`).
  An empty title removes it. A set's title is one line; a line break is
  refused. `pan imageset list` shows a titled set as `title | description`.

A title does not replace the id. The id is still the set's address; the
title is what a person reads.

## Deleting, and the trash

Deleting an image or a video moves it to its store's trash (2026-11-17).
From outside it is gone at once: `GET /pan/media/{id}` answers 404, and no
search, query or set finds it. On disk it waits in
`<store>/_ignore/trash/<id>/` for 30 days, and can be brought back.

| to | command | route |
|---|---|---|
| see what a delete would move, changing nothing | `pan delete-plan '<pan/Image/id>' …` | `GET /pan/media/{id}/delete-plan` |
| delete | `pan delete '<pan/Image/id>' …` | `DELETE /pan/media/{id}` |
| see what is in the trash | `pan trash list [<org/store>]` | `GET /pan/{org}/{store}/trash` |
| bring one back | `pan trash restore '<pan/Image/id>' …` | `POST /pan/trash/{id}/restore` |
| remove a store's trash from disk now | `pan trash empty <org/store>` | `DELETE /pan/{org}/{store}/trash` |

**What a delete takes.** Everything that exists only because of that one
media object: the file, the file as it arrived when Pan converted it to
PNG (`img/original/`), the thumbnail, every file a stage wrote (captions,
vectors, pose, depth, regions, faces), every statement in the graph about
it and its records, its set memberships, and its entries in the search
indexes. When pand knows who is calling, the trash notes who asked.

**What it does not touch.** Anything else that points at the deleted
object: another image's `pan:relatedToId` to it, or a reference held
outside Pan. Those keep pointing, at something that now answers 404.

**When it is really gone.** After `trash_keep_days` (a line in
`config.yml`, 30 when absent) pand removes it from disk, at start and once
a day. `pan trash empty` does the same for a whole store at once and asks
for the store's name back first. Either way every file goes; nothing is kept.

**Restoring** is a recovery, like restoring from a backup. The object's
own files, statements and search entries come back as they were. Nothing
is repaired around it: if a set it belonged to was deleted meanwhile, the
answer names that set under `missing_sets` and the link leads nowhere.
Restore is refused, with nothing changed, if the id or a file's place is
in use again.

A deleted object's trash folder holds `trashed.json` (what it was, when,
who), `statements.nq` (its statements), `files/` (each file at the path it
had) and `vectors/` (its search vectors). The trash is not in the graph.

## Who is calling

Pan does not need to know who is calling it, and by default it does not
ask. With no `identity:` block in `config.yml`, pand reads no identity from
any request. That is Pan installed on its own.

To have pand learn who each caller is, name an identity provider
(2026-11-16):

```yaml
identity:
  provider: subtexture
  # keys: ~/.lex/identity/jwks.json   # the default; where git-lex keeps it
```

`subtexture` is the one provider built. An agent sends its token in the
standard header, `Authorization: Bearer <token>`; pand checks the signature
against the machine's list of agents' public keys and then knows which
agent is calling. Any other provider name stops pand at start and says so.
A new provider is added in `src/daemon/identity.rs`, in one place; nothing
else in pand knows which provider is in use.

What pand does with a request is the same for every provider:

| the request carries | pand |
|---|---|
| no `Authorization` header | answers as always; the caller is unknown |
| a token that checks out | answers as always; the caller is known |
| a token that fails its check | `401`, `WWW-Authenticate: Bearer error="invalid_token"`, and the reason |
| a token, but no key list on this machine to check it with | answers as always; the caller is unknown |

`GET /pan/whoami` says which provider is configured and who pand takes the
caller to be.

A server that sends requests for someone, such as a UI, does not hold that
person's key. It has a key of its own and a **grant** the person signed,
and it sends a service's token (2026-11-17). pand checks the grant against
the person's listed key, checks that the grant is still on the machine's
list of grants (`grants.json`, beside the key list; read at every request,
so a grant that is ended stops working at once), and checks the token
against the key the grant names. It then knows two things, and `/whoami`
gives both:

```json
{ "identity": "subtexture",
  "caller": "https://repolex.ai/soul/Soul/<first commit hash>",
  "actor": "subtexture-ui" }
```

`caller` is who the request is for. `actor` is the service acting for
them, and is absent when someone calls with their own token. A delete
records both in the trash note (`trashed_by`, `trashed_through`).

A grant also lists what the service may do (its scope). pand does not read
that list yet: a service with any grant in force is served like every other
caller.

Knowing the caller changes nothing else yet. pand refuses nobody for who
they are and records no author on anything. Which callers may read or
write which store has not been decided.

A SPARQL query stops when its caller goes away. `/pan/{org}/{store}/sparql` runs
the query on a blocking thread, and when the HTTP connection closes pand
cancels it at its next step. Before 2026-11-15 an abandoned query ran to
its end, and one held a restart open for minutes.
