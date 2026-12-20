//! Document events: the contract between the book parsers and the page layout of an e-reader.
//!
//! A parser turns its markup into a stream of [`Event`]s: blocks that open and close, runs of
//! words with an inline style, pictures, anchors and page breaks, each tagged with the
//! [`SourcePos`] it comes from. A paginator turns the events into lines and pages. Neither side
//! knows the other: a parser needs no fonts, so it can be tested and fuzzed on its events alone,
//! and every format gets the same page filling.
//!
//! The stream is pulled ([`EventSource::next_event`]) and resumable: a consumer may stop after
//! any event, drop nothing, and pull again later, so a book is laid out in small batches in
//! bounded memory. The text of an event borrows from the source's own buffers and lives until
//! the next pull; a consumer copies what it keeps.
//!
//! A parser does not decode pictures: it hands their bytes to an [`ImageSink`], which the
//! application implements, and emits the [`Image`] the sink returns.
//!
//! ```
//! use std::io;
//! use paperust_doc::{Block, Event, EventSource, InlineStyle, Located, Progress, SourcePos};
//!
//! /// One paragraph of one run, from memory.
//! struct Sentence {
//!     text: &'static str,
//!     step: usize,
//! }
//!
//! impl EventSource for Sentence {
//!     fn next_event(&mut self) -> io::Result<Option<Located<'_>>> {
//!         self.step += 1;
//!         let event = match self.step {
//!             1 => Event::BlockStart(Block::default()),
//!             2 => Event::Run { text: self.text.as_bytes(), style: InlineStyle::REGULAR, glue: false },
//!             3 => Event::BlockEnd,
//!             _ => return Ok(None),
//!         };
//!         let byte = if self.step == 3 { self.text.len() as u32 } else { 0 };
//!         Ok(Some(Located { pos: SourcePos::new(0, byte), event }))
//!     }
//!
//!     fn progress(&self) -> Progress {
//!         Progress { done: self.step.min(3) as u64, total: 3 }
//!     }
//! }
//!
//! let mut source = Sentence { text: "Lorem ipsum dolor", step: 0 };
//! let mut words = 0;
//! while let Some(located) = source.next_event()? {
//!     if let Event::Run { text, .. } = located.event {
//!         words += text.split(|byte| *byte == b' ').filter(|word| !word.is_empty()).count();
//!     }
//! }
//! assert_eq!(words, 3);
//! # Ok::<(), io::Error>(())
//! ```

use std::io;

/// A place in the source of a book: a byte offset in the decoded input of one of its files.
///
/// `spine` numbers the files of a book in reading order (the spine of an EPUB; 0 for a book of
/// one file). `byte` is an offset in the input stream as the parser decodes it: after
/// decompression, transcoding to UTF-8 and whatever normalization the parser applies (each
/// parser documents its stream). A position does not depend on fonts or the screen, which makes
/// it the stable reading position of the reader (architecture review, D5).
///
/// A position is deterministic for one version of the parsers: the same file gives the same
/// positions. A change of a parser that changes its decoded stream changes the version of the
/// parsers; a position saved with an older version is not marked as such, and finds the same
/// offset of the new stream, which is the same place only as far as the stream did not move.
///
/// Positions compare by `spine`, then `byte`. The events of one source never go backwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct SourcePos {
    /// The file of the book, in reading order.
    pub spine: u16,
    /// The offset in that file.
    pub byte: u32,
}

impl SourcePos {
    /// The start of the first file.
    pub const START: Self = Self { spine: 0, byte: 0 };

    /// The position `byte` in file `spine`.
    pub const fn new(spine: u16, byte: u32) -> Self {
        Self { spine, byte }
    }

    /// The position of an offset in a decoded stream. Offsets beyond `u32::MAX` saturate: no
    /// stream of a book file the reader opens is that long.
    pub fn at_offset(spine: u16, offset: u64) -> Self {
        Self { spine, byte: u32::try_from(offset).unwrap_or(u32::MAX) }
    }
}

/// What a block is in the document. The paginator picks spacing, size and alignment by it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Role {
    /// Body text.
    #[default]
    Paragraph,
    /// A heading of a level from 1 (the largest) down.
    Heading(u8),
    /// An item of a list; its marker is a run of its own.
    ListItem,
    /// A block quote.
    Quote,
    /// Text laid out as it is written, such as code. Each line of the source is a run (or runs,
    /// glued) followed by [`Event::LineBreak`]; the spaces to keep are U+00A0, which separates no
    /// words, so that a line breaks only where it is too wide.
    Preformatted,
}

/// How the lines of a block are aligned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Align {
    /// The reader's paragraph setting.
    #[default]
    Default,
    /// Flush left.
    Left,
    /// Centred.
    Center,
    /// Flush right.
    Right,
    /// Justified, the last line flush left.
    Justify,
}

/// The space around the lines of a block, in pixels of the page: the margins and paddings of a
/// style sheet, which a source resolves to pixels with the size of 1em it is given (HTML: the
/// line height of the font). Nested elements add theirs up in the source; blocks themselves do
/// not nest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Insets {
    /// Space above the first line of the block.
    pub top: u16,
    /// Space below the last line of the block, before the space between paragraphs.
    pub bottom: u16,
    /// Space left of the lines.
    pub left: u16,
    /// Space right of the lines.
    pub right: u16,
}

impl Insets {
    /// No space.
    pub const ZERO: Self = Self { top: 0, bottom: 0, left: 0, right: 0 };
}

/// A block as it opens: its role and the style the source gives it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Block {
    /// What the block is.
    pub role: Role,
    /// The alignment the source asks for.
    pub align: Align,
    /// The space around its lines.
    pub insets: Insets,
    /// The first-line indent the source asks for, in pixels of the page (0: none); `None` for
    /// the reader's setting. A centred block is not indented either way.
    pub indent: Option<u16>,
    /// The block starts a page (a style sheet's `break-before: page`), unless the page is still
    /// empty. Unlike [`Event::PageBreak`], it never ends a part of the book.
    pub break_before: bool,
    /// The font size of the block's text in percent of the reader's body text (a style sheet's
    /// `font-size`: 150 for `1.5em` in a paragraph of the body); `None` for the size of its
    /// role, which the paginator picks (a heading's, or the body text's). A paginator draws it
    /// at the size of its font nearest to it.
    pub size: Option<u16>,
    /// The distance between the baselines of its lines in percent of its font size (a style
    /// sheet's `line-height`: 150 for `1.5`); `None` for the line height of its font.
    pub line_height: Option<u16>,
}

impl Block {
    /// A paragraph aligned as the reader's setting says.
    pub const PARAGRAPH: Self = Self::new(Role::Paragraph, Align::Default);

    /// A block of `role` aligned by `align`, without insets, indented by the reader's setting.
    pub const fn new(role: Role, align: Align) -> Self {
        Self { role, align, insets: Insets::ZERO, indent: None, break_before: false, size: None, line_height: None }
    }

    /// The same block with these insets.
    pub const fn with_insets(self, insets: Insets) -> Self {
        Self { insets, ..self }
    }

    /// The same block with this first-line indent (`None`: the reader's setting).
    pub const fn with_indent(self, indent: Option<u16>) -> Self {
        Self { indent, ..self }
    }

    /// The same block, starting a page or not.
    pub const fn with_break_before(self, break_before: bool) -> Self {
        Self { break_before, ..self }
    }

    /// The same block with this font size, in percent of the body text (`None`: its role's).
    pub const fn with_size(self, size: Option<u16>) -> Self {
        Self { size, ..self }
    }

    /// The same block with this line height, in percent of its font size (`None`: its font's).
    pub const fn with_line_height(self, line_height: Option<u16>) -> Self {
        Self { line_height, ..self }
    }
}

impl std::fmt::Debug for Block {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // `indent`, `break_before`, `size` and `line_height` only when they are set, so that a
        // block without them reads as it did before they came, and the digests that sources
        // keep of their events stay as they were.
        let mut block = f.debug_struct("Block");
        block.field("role", &self.role).field("align", &self.align).field("insets", &self.insets);
        if let Some(indent) = self.indent {
            block.field("indent", &indent);
        }
        if self.break_before {
            block.field("break_before", &true);
        }
        if let Some(size) = self.size {
            block.field("size", &size);
        }
        if let Some(line_height) = self.line_height {
            block.field("line_height", &line_height);
        }
        block.finish()
    }
}

/// The style of a run of words.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct InlineStyle {
    /// Bold face.
    pub bold: bool,
    /// Italic face.
    pub italic: bool,
    /// The font size of the run in percent of its block's: 100 is the size of the block (a
    /// style sheet's `font-size` on an element inside the block, `<small>`). A paginator draws
    /// it at the size of its font nearest to it.
    pub size: u16,
    /// Small capitals (a style sheet's `font-variant: small-caps`): lowercase letters are drawn
    /// as capitals of a smaller size.
    pub small_caps: bool,
    /// Raised or lowered from the baseline of the line (`<sup>`, `<sub>`).
    pub baseline: Baseline,
}

/// Where a run sits against the baseline of its line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Baseline {
    /// On the baseline.
    #[default]
    Normal,
    /// Raised, as a superscript.
    Super,
    /// Lowered, as a subscript.
    Sub,
}

impl InlineStyle {
    /// Neither bold nor italic.
    pub const REGULAR: Self =
        Self { bold: false, italic: false, size: 100, small_caps: false, baseline: Baseline::Normal };
    /// Bold.
    pub const BOLD: Self = Self { bold: true, ..Self::REGULAR };
    /// Italic.
    pub const ITALIC: Self = Self { italic: true, ..Self::REGULAR };
    /// Bold and italic.
    pub const BOLD_ITALIC: Self = Self { bold: true, italic: true, ..Self::REGULAR };

    /// Bold, italic or neither, at the size of the block.
    pub const fn new(bold: bool, italic: bool) -> Self {
        Self { bold, italic, ..Self::REGULAR }
    }
}

impl Default for InlineStyle {
    fn default() -> Self {
        Self::REGULAR
    }
}

impl std::fmt::Debug for InlineStyle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // `size`, `small_caps` and `baseline` only when they are not those of the block's text,
        // so that the digests that sources keep of their events stay as they were.
        let mut style = f.debug_struct("InlineStyle");
        style.field("bold", &self.bold).field("italic", &self.italic);
        if self.size != 100 {
            style.field("size", &self.size);
        }
        if self.small_caps {
            style.field("small_caps", &true);
        }
        if self.baseline != Baseline::Normal {
            style.field("baseline", &self.baseline);
        }
        style.finish()
    }
}

/// The direction text runs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Direction {
    /// Left to right.
    Ltr,
    /// Right to left.
    Rtl,
    /// That of the text: a paginator takes each paragraph's from its first strong letter (the
    /// rules P2 and P3 of bidi). What a book has before any `Direction`.
    #[default]
    Auto,
}

/// A picture the source handed to an image sink, which named it by this handle. The paginator
/// passes it on to the page unchanged; only the sink knows what it stands for (a converted file,
/// an entry of a cache). 64 bits, so that a sink can use the hash that names its cached file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ImageHandle(pub u64);

/// A picture in the flow of the text, at the size it is shown, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Image {
    /// The picture, as the image sink named it.
    pub handle: ImageHandle,
    /// Width on the page.
    pub width: u16,
    /// Height on the page.
    pub height: u16,
}

/// The longest text of one [`Event::Run`], in bytes. A source cuts longer text into runs of at
/// most this size, at a character boundary, and tags each piece with its own position, so that
/// the page of any word can be found from its position (architecture review, D5). It also bounds
/// the copy a consumer makes of a run.
pub const MAX_RUN_BYTES: usize = 256;

/// One step of a document.
///
/// Blocks do not nest: a source closes a block before it opens the next. Words live in
/// [`Event::Run`]s, outside of which there is no text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event<'a> {
    /// The language of the text that follows, until the next `Language`, as a BCP 47 tag such
    /// as `en` or `ru-RU`. A source gives it when it knows or guesses it; a paginator may use it
    /// to pick hyphenation patterns.
    Language(&'a str),
    /// The direction of the open block, all of it, and of every later block, until the next
    /// `Direction`.
    Direction(Direction),
    /// A block opens. Its insets apply to its lines: `top` once, before its first line, `left`
    /// and `right` to every line, `bottom` after its last line when it ends.
    BlockStart(Block),
    /// Words in one style, at most [`MAX_RUN_BYTES`] bytes. Words are separated by spaces
    /// (U+0020); leading, trailing and repeated spaces separate nothing more. The end of a run
    /// ends its last word unless the next run has `glue`. The text is NFC: the source
    /// normalizes it. It should be UTF-8; the layout decodes it leniently, so broken bytes are
    /// drawn as replacement characters and never fail.
    Run {
        /// The words, borrowed from the source until the next pull.
        text: &'a [u8],
        /// Their style.
        style: InlineStyle,
        /// The first word of this run continues the last word of the run before, as in
        /// `<b>bold</b>er`. A paginator that cannot lay out words of mixed style breaks there.
        glue: bool,
    },
    /// The next words start a new line of the open block, without the space between blocks.
    LineBreak,
    /// The space below the open block, in pixels, from now on: the `bottom` of its
    /// [`Insets`], as elements that end in it add theirs (HTML: the largest bottom margin and the
    /// sum of the bottom paddings of the elements that ended since the block started).
    SpaceBelow(u16),
    /// A line of the source ends, as a single line break of Markdown does. Inside a block it
    /// separates words as a space does and moves nothing on the page; a paginator that lays out
    /// a long block by its complete lines as the block grows may do so here. Outside a block, or
    /// in one without words, it means nothing. A source may emit it at every line end, also
    /// where the line makes no other event, so that a consumer gets an event per line to poll
    /// for an abort.
    SoftBreak,
    /// A picture between the lines.
    Image(Image),
    /// A target of links and of the table of contents, with the id the document gives it. A
    /// source emits only the ids that something in the book refers to. Ids are unique within
    /// one file of the book only, so a consumer keys an anchor on the `spine` of its position and
    /// its id.
    Anchor(&'a str),
    /// The open block starts a chapter of this title, for the table of contents: the chapter
    /// begins on the page of the block's first line. A block without lines starts no chapter;
    /// outside a block the event means nothing. The title is at most [`MAX_RUN_BYTES`] bytes.
    Chapter(&'a str),
    /// A chapter starts at this point of the flow, whether or not a block follows: on the page
    /// being filled or, when the next event is a [`Event::PageBreak`], on the page that break
    /// opens. If the last chapter starts on that page too, nothing came between them, and they
    /// are one chapter. Its title is empty until a title names it ([`Event::TitleStart`]). For
    /// formats whose chapters are parts of the document rather than headings, such as the
    /// sections of FB2.
    ChapterStart,
    /// A title begins: the words of the runs up to [`Event::TitleEnd`] name the last chapter, if
    /// it has no title now, as far as they fit in the space a title has. Blocks open and close
    /// within a title as anywhere else.
    TitleStart,
    /// The title that [`Event::TitleStart`] began ends.
    TitleEnd,
    /// An empty line in the flow: the next line starts one line lower. The words of the open
    /// block so far are laid out first and the block goes on in a fresh piece, as at a
    /// [`Event::LineBreak`]; a source that means the space between blocks closes the block
    /// before.
    EmptyLine,
    /// One word that a source makes for markup instead of taking it from the text, such as the
    /// placeholder of a picture that cannot be shown (`[Image: alt text]`). It is one word
    /// whatever it holds, spaces included, and at most [`MAX_RUN_BYTES`] bytes.
    Marker {
        /// The word, borrowed from the source until the next pull.
        text: &'a [u8],
        /// Its style.
        style: InlineStyle,
    },
    /// The next content starts on a new page.
    PageBreak,
    /// The open block closes.
    BlockEnd,
}

/// An event with the position in the source it comes from: for a run, its first byte; for the
/// other events, the markup that makes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Located<'a> {
    /// Where in the source the event comes from.
    pub pos: SourcePos,
    /// The event.
    pub event: Event<'a>,
}

/// How much of its input a source has read, as parts of a whole, for a progress bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Progress {
    /// Bytes read so far.
    pub done: u64,
    /// Bytes in all; 0 until the source knows.
    pub total: u64,
}

/// What became of a picture a source handed to an [`ImageSink`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Picture {
    /// The picture is shown, at this size.
    Shown(Image),
    /// Too small to see (a rule, a spacer): left out without a trace.
    TooSmall,
    /// It cannot be shown: the source puts its placeholder in its place.
    Missing,
    /// It could not be converted now, for a reason that may pass (a failing card, a stop): the
    /// source fails with an error and asks for it again at its next pull, so that the pages do
    /// not depend on when it happened.
    Unavailable,
}

/// The bytes of one picture, which only the source can read: an FB2 `<binary>`, an entry of an
/// EPUB archive. An [`ImageSink`] asks for them only when it has to convert the picture, so a
/// picture converted before costs no reading.
pub trait PictureBytes {
    /// Hands the picture, as the file it is (a JPEG, a PNG), to `out` piece by piece, polling
    /// `should_abort` as it goes; an error of `out` ends the writing with that error. An error of
    /// kind [`io::ErrorKind::InvalidData`] says that the picture itself is broken and will never
    /// be read; any other error (a failing card, `Interrupted` after `should_abort`) may pass on a
    /// later try.
    fn write_to(
        &mut self,
        out: &mut dyn FnMut(&[u8]) -> io::Result<()>,
        should_abort: &mut dyn FnMut() -> bool,
    ) -> io::Result<()>;
}

/// Converts the pictures a source finds for the page, so that a parser needs no image decoder:
/// the application implements it (converting and caching the pictures of the book) and builds it
/// with the size of the page, which therefore does not pass through the parser.
pub trait ImageSink {
    /// The picture named `key` within the book (an FB2 binary id, a path in an EPUB), converted
    /// for the page now or found converted before. `bytes` reads it if needed; `should_abort` is
    /// polled while it is converted. A picture that is broken for good is [`Picture::Missing`]; one
    /// that failed for a reason that may pass, a stopped conversion included, is
    /// [`Picture::Unavailable`]. The [`Image::handle`] of a shown picture is
    /// what the sink names it by.
    fn picture(&mut self, key: &[u8], bytes: &mut dyn PictureBytes, should_abort: &mut dyn FnMut() -> bool) -> Picture;

    /// A new part of the book starts (an FB2 section, an EPUB document): a sink that stopped
    /// trying after pictures failed one after another tries again.
    fn start_part(&mut self) {}
}

/// A parser seen from the layout: a resumable, pulled stream of events.
///
/// A source keeps its own place: after any event a consumer may stop pulling, call
/// [`EventSource::pause`] to let the source release files and buffers, and pull again later; the
/// stream then continues where it stopped. `Ok(None)` ends the stream for good.
pub trait EventSource {
    /// The next event, or `None` at the end of the document. An error leaves the source where
    /// it was; the consumer decides whether to give up.
    fn next_event(&mut self) -> io::Result<Option<Located<'_>>>;

    /// Like [`EventSource::next_event`], for a consumer that can be asked to stop. A source whose
    /// next event can take long to make (a picture converted through an [`ImageSink`], a long
    /// stretch of markup that makes no event) polls `should_abort` meanwhile; when it says stop,
    /// the source returns an error of kind [`io::ErrorKind::Interrupted`] and stays where it was,
    /// so that a later pull goes on. The default ignores `should_abort`.
    fn next_event_or_abort(&mut self, should_abort: &mut dyn FnMut() -> bool) -> io::Result<Option<Located<'_>>> {
        let _ = should_abort;
        self.next_event()
    }

    /// The consumer stops pulling for a while: a source may close its file and free its read
    /// buffer, as long as the next pull continues the same stream.
    fn pause(&mut self) {}

    /// How much of its input the source has read.
    fn progress(&self) -> Progress;

    /// Starts the stream at the first file of the book from `spine` on, before the first pull: the
    /// events from then on are those the whole stream gives from the first event of that file
    /// (the first file from `spine` on that has events), except that the state the files before
    /// left (a direction, a style) is not carried over, since each file starts afresh; a source
    /// that has a `Language` for the whole book gives it first. A consumer such as a page layout
    /// that starts each file afresh too (on a new page, with the direction left to right) then
    /// gets from it what it would get from the whole stream, so a book can be laid out again from
    /// a file without the files before it: a checkpoint at the start of a file, which needs no
    /// state of the source. A `spine` past the last file ends the stream.
    ///
    /// The default supports only the start of the book (`spine` 0, before any pull) and is
    /// [`io::ErrorKind::Unsupported`] otherwise: a source whose files depend on each other, or that
    /// has one file, keeps it.
    fn seek_part(&mut self, spine: u16) -> io::Result<()> {
        if spine == 0 { Ok(()) } else { Err(io::Error::from(io::ErrorKind::Unsupported)) }
    }
}

impl<S: EventSource + ?Sized> EventSource for Box<S> {
    fn next_event(&mut self) -> io::Result<Option<Located<'_>>> {
        (**self).next_event()
    }

    fn next_event_or_abort(&mut self, should_abort: &mut dyn FnMut() -> bool) -> io::Result<Option<Located<'_>>> {
        (**self).next_event_or_abort(should_abort)
    }

    fn pause(&mut self) {
        (**self).pause();
    }

    fn progress(&self) -> Progress {
        (**self).progress()
    }

    fn seek_part(&mut self, spine: u16) -> io::Result<()> {
        (**self).seek_part(spine)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_order_by_file_then_byte() {
        assert!(SourcePos::new(0, 9_999) < SourcePos::new(1, 0));
        assert!(SourcePos::new(1, 4) < SourcePos::new(1, 5));
        assert_eq!(SourcePos::default(), SourcePos::START);
    }

    #[test]
    fn a_block_prints_its_indent_and_page_break_only_when_set() {
        let block = Block::new(Role::Quote, Align::Left);
        assert_eq!(
            format!("{block:?}"),
            "Block { role: Quote, align: Left, insets: Insets { top: 0, bottom: 0, left: 0, right: 0 } }"
        );
        let block = block.with_indent(Some(0)).with_break_before(true);
        assert_eq!(
            format!("{block:?}"),
            "Block { role: Quote, align: Left, insets: Insets { top: 0, bottom: 0, left: 0, right: 0 }, \
             indent: 0, break_before: true }"
        );
    }

    /// A block shows its size and line height, a style its size and small capitals, only when
    /// they are set, so that the event digests of before stay.
    #[test]
    fn sizes_print_only_when_set() {
        let block = Block::PARAGRAPH.with_size(Some(150)).with_line_height(Some(120));
        assert!(
            format!("{block:?}")
                .ends_with("insets: Insets { top: 0, bottom: 0, left: 0, right: 0 }, size: 150, line_height: 120 }")
        );
        assert_eq!(format!("{:?}", InlineStyle::BOLD), "InlineStyle { bold: true, italic: false }");
        let style = InlineStyle { size: 80, small_caps: true, ..InlineStyle::ITALIC };
        assert_eq!(format!("{style:?}"), "InlineStyle { bold: false, italic: true, size: 80, small_caps: true }");
        assert_eq!(InlineStyle::default(), InlineStyle::new(false, false));
        assert_eq!(InlineStyle::default().size, 100);
        let raised = InlineStyle { baseline: Baseline::Super, ..InlineStyle::REGULAR };
        assert!(format!("{raised:?}").ends_with("italic: false, baseline: Super }"));
    }

    #[test]
    fn blocks_start_without_insets() {
        assert_eq!(Block::PARAGRAPH.insets, Insets::ZERO);
        assert_eq!(Block::default(), Block::PARAGRAPH);
        let insets = Insets { top: 1, bottom: 2, left: 3, right: 4 };
        let quote = Block::new(Role::Quote, Align::Left).with_insets(insets);
        assert_eq!((quote.role, quote.align, quote.insets), (Role::Quote, Align::Left, insets));
    }

    #[test]
    fn large_offsets_saturate() {
        assert_eq!(SourcePos::at_offset(2, 17), SourcePos::new(2, 17));
        assert_eq!(SourcePos::at_offset(0, u64::from(u32::MAX) + 1), SourcePos::new(0, u32::MAX));
    }

    /// A source that refills one buffer and lends it: the text of each event is gone at the
    /// next pull, and a boxed source behaves the same.
    struct Counting {
        buffer: Vec<u8>,
        left: u32,
    }

    impl EventSource for Counting {
        fn next_event(&mut self) -> io::Result<Option<Located<'_>>> {
            if self.left == 0 {
                return Ok(None);
            }
            self.left -= 1;
            self.buffer.clear();
            self.buffer.extend_from_slice(format!("word{}", self.left).as_bytes());
            let pos = SourcePos::new(0, 10 - self.left);
            let event = Event::Run { text: &self.buffer, style: InlineStyle::ITALIC, glue: false };
            Ok(Some(Located { pos, event }))
        }

        fn progress(&self) -> Progress {
            Progress { done: u64::from(10 - self.left), total: 10 }
        }
    }

    #[test]
    fn events_borrow_until_the_next_pull() {
        let mut source: Box<dyn EventSource> = Box::new(Counting { buffer: Vec::new(), left: 10 });
        let mut words = Vec::new();
        let mut last = SourcePos::START;
        while let Some(Located { pos, event }) = source.next_event().unwrap() {
            assert!(pos > last);
            last = pos;
            let Event::Run { text, style, .. } = event else { panic!("a run") };
            assert!(text.len() <= MAX_RUN_BYTES);
            assert_eq!(style, InlineStyle::ITALIC);
            words.push(String::from_utf8(text.to_vec()).unwrap());
        }
        assert_eq!(words.first().map(String::as_str), Some("word9"));
        assert_eq!(words.len(), 10);
        assert_eq!(source.progress(), Progress { done: 10, total: 10 });
    }

    #[test]
    fn a_source_starts_only_at_the_start_of_the_book_by_default() {
        let mut source: Box<dyn EventSource> = Box::new(Counting { buffer: Vec::new(), left: 2 });
        assert!(source.seek_part(0).is_ok());
        assert_eq!(source.seek_part(1).unwrap_err().kind(), io::ErrorKind::Unsupported);
    }

    #[test]
    fn a_pull_that_can_be_stopped_is_a_plain_pull_by_default() {
        let mut source: Box<dyn EventSource> = Box::new(Counting { buffer: Vec::new(), left: 2 });
        let mut polls = 0;
        let first = source.next_event_or_abort(&mut || {
            polls += 1;
            true
        });
        assert!(matches!(first, Ok(Some(Located { event: Event::Run { text: b"word1", .. }, .. }))));
        assert_eq!(polls, 0, "the default does not poll");
    }

    /// The bytes of a picture, written in two pieces, stopped at the second poll.
    struct Bytes;

    impl PictureBytes for Bytes {
        fn write_to(
            &mut self,
            out: &mut dyn FnMut(&[u8]) -> io::Result<()>,
            should_abort: &mut dyn FnMut() -> bool,
        ) -> io::Result<()> {
            for piece in [b"PNG".as_slice(), b"DATA"] {
                if should_abort() {
                    return Err(io::Error::from(io::ErrorKind::Interrupted));
                }
                out(piece)?;
            }
            Ok(())
        }
    }

    /// A sink that keeps the bytes of every picture: shown if it has seven bytes or more.
    struct Keep(Vec<u8>);

    impl ImageSink for Keep {
        fn picture(
            &mut self,
            key: &[u8],
            bytes: &mut dyn PictureBytes,
            should_abort: &mut dyn FnMut() -> bool,
        ) -> Picture {
            self.0.clear();
            let kept = &mut self.0;
            let mut keep = |piece: &[u8]| {
                kept.extend_from_slice(piece);
                Ok(())
            };
            match bytes.write_to(&mut keep, should_abort) {
                Err(error) if error.kind() == io::ErrorKind::InvalidData => return Picture::Missing,
                Err(_) => return Picture::Unavailable,
                Ok(()) => {}
            }
            match self.0.len() {
                7.. => Picture::Shown(Image { handle: ImageHandle(key.len() as u64), width: 20, height: 30 }),
                _ => Picture::TooSmall,
            }
        }
    }

    #[test]
    fn a_sink_reads_the_bytes_it_needs_and_can_be_stopped() {
        let mut sink: Box<dyn ImageSink> = Box::new(Keep(Vec::new()));
        let shown = sink.picture(b"#cover.png", &mut Bytes, &mut || false);
        assert_eq!(shown, Picture::Shown(Image { handle: ImageHandle(10), width: 20, height: 30 }));
        let mut polls = 0;
        let stopped = sink.picture(b"#cover.png", &mut Bytes, &mut || {
            polls += 1;
            polls > 1
        });
        assert_eq!(stopped, Picture::Unavailable);
        sink.start_part();
    }
}
