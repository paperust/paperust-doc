# paperust-doc

A resumable stream of document events between book parsers and page layout.

The contract between the book formats and the layout of [Paperust](https://github.com/paperust/paperust),
an independent firmware for Xteink e-paper readers. A parser of
[paperust-formats](https://github.com/paperust/paperust-formats) turns its markup into events; the
`Paginator` of [paperust-layout](https://github.com/paperust/paperust-layout) turns the events into
lines and pages. Neither side knows the other: a parser needs no fonts, so it can be tested and
fuzzed on its events alone, and every format gets the same page filling. The design, and how the
formats move onto it, is in
[docs/DOC_IR.md](https://github.com/paperust/paperust/blob/main/docs/DOC_IR.md) of the paperust
repository.

## Features

- `Event`: `Language` (a BCP 47 tag of the text that follows), `Direction` (`Ltr` and `Rtl`
  as a source says, or `Auto`, each paragraph's from its first strong letter, what a book has
  before any `Direction`), `BlockStart` (a
  `Block` with its `Role`, `Align` and `Insets`: the margins and paddings around its lines, in
  pixels; its first-line `indent` in pixels, or the reader's setting; and `break_before`, a page
  that a style sheet starts before it unless the page is empty; its font `size` in percent of the
  body text, or its role's, and its `line_height` in percent of its size, as a style sheet gives
  them), `Run` (NFC words separated by spaces, in one `InlineStyle`: bold, italic, a `size` in
  percent of the block's, `small_caps` and a `Baseline`, raised or lowered for `sup` and `sub`; at most `MAX_RUN_BYTES`
  (256) bytes, with `glue` to continue the word of the run before), `LineBreak`, `SpaceBelow`
  (the space below the open block from now on, as the elements that end in it add theirs),
  `SoftBreak` (a line of the source ends: inside a block a space to the layout, where a paginator
  may lay out the complete lines of a long block; else nothing), `Image` (an `ImageHandle` and the
  size shown), `Anchor` (an id something refers to, unique within one file),
  `Chapter` (the open block starts a chapter of this title, on the page of its first line),
  `ChapterStart` (a chapter starts here, or on the page a `PageBreak` right after opens; one that
  starts on the page of the last is the same chapter), `TitleStart` and `TitleEnd` (the words
  between them name the last chapter if it has no title yet), `EmptyLine` (the next line starts
  one line lower), `Marker` (one word the source makes, spaces included, such as the placeholder
  of a picture that cannot be shown), `PageBreak`, `BlockEnd`, and the notes: `NoteRef` (the
  words just before are a reference to a note, named by its file and id), `NoteStart` and
  `NoteEnd` (the body of a note between them, which a paginator does not lay out; a source that
  leaves note bodies out of the flow emits the two right after each other, so a consumer still
  learns where each note is), and the links: `LinkStart` (the words up to `LinkEnd` are a link
  to a `Link`: `Internal`, an element of the book by its file and id, or the start of a file
  for an empty id, or `External`, a URL or a file the book does not hold; a link never cuts a
  word, and a `NoteRef` inside it makes it a reference to a note instead), `LinkEnd`, and
  `Target` (an element of the flow with an id, which a link may lead to, whether or not
  anything refers to it), and the tables: `TableStart`, `RowStart`, `CellStart` (a `Cell`
  with the columns and rows it spans and whether it is a header), `CellEnd`, `RowEnd` and
  `TableEnd`; no block opens inside a table, a cell holds runs, markers and line breaks (its
  paragraphs), tables do not nest (a source flattens a table inside a cell into its words) and a
  caption is a block of its own.
- `Located`: an event with the `SourcePos` it comes from, `{ spine: u16, byte: u32 }`: a file of
  the book in reading order and a byte offset in the parser's decoded input of it (after
  transcoding and normalization). Positions never go backwards within a source; they do not
  depend on fonts or the screen, so they are stored as reading positions (the reader keeps the
  start of a page), exact as long as the parsers' version is the same; after a change of a
  parser's decoded stream the same offset finds the place only as well as the stream kept it.
  A source cuts longer text into runs of at most 256 bytes, each with its own position, so the
  page of any word can be found by its position.
- `EventSource`: a pulled stream. `next_event` lends the text of an event until the next pull
  (no copy on the parser's side), `next_event_or_abort` is the same pull for a consumer that can
  be asked to stop (a source polls it while an event takes long and then returns `Interrupted`,
  staying where it was), `pause` lets the source close its file and free its buffers between
  batches, `progress` tells how much of the input is read, and `seek_part` starts the stream at a
  later file of the book before the first pull, for a source whose files each start afresh (the
  documents of an EPUB book): a checkpoint at the start of a file, which needs no state of the
  source, so a layout can go on from a file without those before it. `select_note` makes the
  stream give the body of one note (any element with its id becomes a note body), starting near
  it when an index of the notes knows where it is.
- `NoteId`: a note as a reference names it, the file and the 64-bit FNV-1a hash of its id; the
  same pair names the target of an internal link.
  `NoteEvents`: the events of one note of a stream, as a document of their own (with the
  language and direction before it, without the page breaks and chapters inside it), for a
  reader to lay out and show the note alone.
- `ImageSink`: pictures without an image decoder in the parser. The application implements it
  (converting and caching the pictures of a book for the page size it was built with); a source
  hands it the key of a picture and its `PictureBytes`, which the sink reads only if it has no
  conversion yet, and gets back a `Picture`: `Shown` with the `Image` to emit, `TooSmall`,
  `Missing` (broken for good: the source emits a placeholder) or `Unavailable` (a failure that
  may pass, such as a failing card or a stop: the source fails and asks again at its next pull).

## Limits and security

- The crate holds no data of its own and allocates nothing, but `NoteEvents`, which copies the
  text of each event it lends (at most 256 bytes for a run, an id or a tag as long as the source
  gives it). A run is at most 256 bytes, so a consumer's copy of one is bounded.
- `Run` text is bytes that should be UTF-8; consumers decode it leniently, so a broken parser or
  file never makes them fail.
- `unsafe_code = "forbid"` for the whole workspace (`[workspace.lints]` in `Cargo.toml`). The crate
  builds on `std` and has no dependencies.

## Usage

```rust
use std::io;
use paperust_doc::{Block, Event, EventSource, InlineStyle, Located, Progress, SourcePos};

/// One paragraph of one run, from memory.
struct Sentence {
    text: &'static str,
    step: usize,
}

impl EventSource for Sentence {
    fn next_event(&mut self) -> io::Result<Option<Located<'_>>> {
        self.step += 1;
        let event = match self.step {
            1 => Event::BlockStart(Block::PARAGRAPH),
            2 => Event::Run { text: self.text.as_bytes(), style: InlineStyle::REGULAR, glue: false },
            3 => Event::BlockEnd,
            _ => return Ok(None),
        };
        Ok(Some(Located { pos: SourcePos::START, event }))
    }

    fn progress(&self) -> Progress {
        Progress { done: self.step.min(3) as u64, total: 3 }
    }
}
```

## Building and testing

All tools come from the Nix dev shell (`flake.nix`).

```sh
nix develop -c just check       # cargo fmt --check, clippy -D warnings, tests
nix develop -c just test        # tests only
```

The crate depends on no other Paperust repository, so it builds on its own without the sibling
checkouts. If the shared Cargo configuration is installed as `.cargo/config.toml` in the parent
directory, Cargo loads its patches, and every library repository must then be checked out next to
this one. See [Development setup](https://github.com/paperust/paperust#development-setup) and
[Library repositories](https://paperust-site.paperust.workers.dev/developers/building/#library-repositories).

CI (`.github/workflows/check.yaml`) runs `nix develop -c just check` on every push to `main` and
every pull request, on this checkout alone, without the sibling repositories.

## Test data

None: the unit tests and the example above build their events in memory. The events of real
books are tested where they are made, in paperust-formats, and laid out by the page tests of
[paperust-app](https://github.com/paperust/paperust/tree/main/crates/paperust-app), which pair
the formats with the paginator of paperust-layout.

## Paperust dependencies

None: the crate depends on no other Paperust repository.

Used by [paperust-layout](https://github.com/paperust/paperust-layout) and
[paperust-formats](https://github.com/paperust/paperust-formats).

## Documentation

- [Architecture: repositories](https://paperust-site.paperust.workers.dev/developers/architecture/#repositories)
- [Building: library repositories](https://paperust-site.paperust.workers.dev/developers/building/#library-repositories)

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.
