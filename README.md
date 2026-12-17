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

- `Event`: `Language` (a BCP 47 tag for the hyphenation patterns), `Direction`, `BlockStart` (a
  `Block` with its `Role` and `Align`), `Run` (words separated by spaces, in one `InlineStyle`),
  `Image` (an `ImageHandle` and the size shown), `Anchor`, `PageBreak` and `BlockEnd`.
- `Located`: an event with the `SourcePos` it comes from, `{ spine: u16, byte: u32 }`: a file of
  the book in reading order and a byte offset in it, before any decoding of the text. Positions
  never go backwards within a source; they do not depend on fonts or the screen, so they can be
  stored as reading positions.
- `EventSource`: a pulled stream. `next_event` lends the text of an event until the next pull
  (no copy on the parser's side), `pause` lets the source close its file and free its buffers
  between batches, and `progress` tells how much of the input is read.

## Limits and security

- The crate holds no data of its own and allocates nothing; the size of a run is the source's
  choice. The parsers of paperust-formats keep runs to one word of at most a few hundred bytes.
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
            2 => Event::Run { text: self.text.as_bytes(), style: InlineStyle::REGULAR },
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
books are tested where they are made, in paperust-formats, and laid out in paperust-layout.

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
