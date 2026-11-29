//! Reading JSON Lines from an [`AsyncRead`].

use std::pin::Pin;
use std::task::{Context, Poll};

use bytes::BytesMut;
use serde::de::DeserializeOwned;
use tokio::io::AsyncRead;
use tokio_stream::{Stream, StreamExt};
use tokio_util::codec::{Decoder, FramedRead};

use crate::codec::{JsonlCodec, LocatedRecord};
use crate::error::Error;

/// Read buffer size used by the file constructors (64 KiB).
pub const DEFAULT_READ_CAPACITY: usize = 64 * 1024;

/// How a reader handles malformed JSON lines.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MalformedLinePolicy {
    /// Report the first bad line once, then permanently end the reader.
    #[default]
    Stop,
    /// Report each bad line as an error item and continue with the next line.
    Report,
    /// Silently skip bad lines and continue, counting them in `skipped_lines`.
    Skip,
}

/// Malformed-line handling for a JSON Lines reader.
///
/// There is no line length limit; bound the source when reading untrusted input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReaderConfig {
    /// Policy for invalid JSON; I/O errors always end reading.
    pub malformed_lines: MalformedLinePolicy,
}

impl Default for ReaderConfig {
    fn default() -> Self {
        Self { malformed_lines: MalformedLinePolicy::Stop }
    }
}

impl ReaderConfig {
    /// Creates the default strict configuration.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets how malformed JSON is handled.
    pub fn malformed_lines(mut self, malformed_lines: MalformedLinePolicy) -> Self {
        self.malformed_lines = malformed_lines;
        self
    }
}

// Private adapter: framing failures are items so Report/Skip can recover.
// Only ReaderStream may expose it, since FramedRead is not permanently fused.
struct ReaderCodec<T> {
    codec: JsonlCodec<T>,
    policy: MalformedLinePolicy,
    skipped_lines: u64,
}

impl<T> std::fmt::Debug for ReaderCodec<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReaderCodec")
            .field("codec", &self.codec)
            .field("policy", &self.policy)
            .field("skipped_lines", &self.skipped_lines)
            .finish()
    }
}

impl<T> ReaderCodec<T> {
    fn new(config: ReaderConfig) -> Self {
        Self { codec: JsonlCodec::new(), policy: config.malformed_lines, skipped_lines: 0 }
    }

    fn decode_item(
        &mut self,
        src: &mut BytesMut,
        eof: bool,
    ) -> Option<Result<LocatedRecord<T>, Error>>
    where
        T: DeserializeOwned,
    {
        loop {
            match self.codec.decode_record(src, eof) {
                Some(Err(_)) if self.policy == MalformedLinePolicy::Skip => {
                    self.skipped_lines += 1;
                },
                item => return item,
            }
        }
    }
}

impl<T: DeserializeOwned> Decoder for ReaderCodec<T> {
    type Item = Result<LocatedRecord<T>, Error>;
    type Error = Error;

    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<Self::Item>, Self::Error> {
        Ok(self.decode_item(src, false))
    }

    fn decode_eof(&mut self, src: &mut BytesMut) -> Result<Option<Self::Item>, Self::Error> {
        Ok(self.decode_item(src, true))
    }
}

/// A position-aware JSON Lines stream that permanently stops polling on termination.
///
/// Items are `Result<LocatedRecord<T>, Error>`. Stop-policy errors and I/O errors
/// are emitted once, then every poll returns `None` without polling the source.
/// EOF is also permanent, even if the source later supplies more bytes. Report
/// emits malformed-line errors as items and continues; Skip suppresses them.
///
/// The internal frame and adapter cannot be unwrapped or mutated. This preserves
/// termination guarantees when using stream combinators or extracting the stream
/// from a [`JsonlReader`]. `T` need not be `Unpin`.
pub struct ReaderStream<R, T> {
    inner: FramedRead<R, ReaderCodec<T>>,
    finished: bool,
}

impl<R, T> std::fmt::Debug for ReaderStream<R, T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReaderStream")
            .field("codec", self.inner.decoder())
            .field("finished", &self.finished)
            .finish_non_exhaustive()
    }
}

impl<R, T> ReaderStream<R, T> {
    /// Wraps a source with the supplied malformed-line policy.
    ///
    /// Lines are not length-limited: an unterminated line keeps buffering until
    /// its terminator or EOF arrives. Bound the source for untrusted input.
    pub fn new(reader: R, config: ReaderConfig) -> Self {
        Self {
            inner: FramedRead::with_capacity(
                reader,
                ReaderCodec::new(config),
                DEFAULT_READ_CAPACITY,
            ),
            finished: false,
        }
    }

    /// Returns a shared reference to the source, not to the internal frame.
    pub fn get_ref(&self) -> &R {
        self.inner.get_ref()
    }

    /// Number of malformed lines suppressed by the Skip policy.
    ///
    /// Blank lines are excluded, as are errors reported by Stop or Report.
    pub fn skipped_lines(&self) -> u64 {
        self.inner.decoder().skipped_lines
    }

    /// Number of physical lines consumed, including blank lines.
    pub fn lines_read(&self) -> u64 {
        self.inner.decoder().codec.lines_read()
    }

    /// Number of logically consumed bytes, including blanks and CR/LF.
    ///
    /// Does not include bytes buffered for an unfinished line.
    pub fn bytes_read(&self) -> u64 {
        self.inner.decoder().codec.bytes_read()
    }
}

impl<R: AsyncRead + Unpin, T: DeserializeOwned> Stream for ReaderStream<R, T> {
    type Item = Result<LocatedRecord<T>, Error>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        // JsonlCodec uses PhantomData<fn() -> T>, so this does not require T: Unpin.
        let this = self.get_mut();
        if this.finished {
            return Poll::Ready(None);
        }
        match Pin::new(&mut this.inner).poll_next(cx) {
            Poll::Ready(Some(Ok(item))) => {
                if item.is_err() && this.inner.decoder().policy == MalformedLinePolicy::Stop {
                    this.finished = true;
                }
                Poll::Ready(Some(item))
            },
            Poll::Ready(Some(Err(error))) => {
                this.finished = true;
                Poll::Ready(Some(Err(error)))
            },
            Poll::Ready(None) => {
                this.finished = true;
                Poll::Ready(None)
            },
            Poll::Pending => Poll::Pending,
        }
    }
}

/// Reads `T` values out of an [`AsyncRead`].
///
/// Physical lines are not length-limited, so an unterminated line keeps buffering
/// until its terminator or EOF; bound the source for untrusted input. The default
/// configuration reports the first malformed line and then ends permanently.
/// Report and Skip modes recover at the next physical line. Once either `next`
/// method returns `None`, this reader never resumes, even for an underlying
/// source that supplies more data after EOF.
pub struct JsonlReader<R, T> {
    inner: ReaderStream<R, T>,
}

impl<R, T> std::fmt::Debug for JsonlReader<R, T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JsonlReader").field("inner", &self.inner).finish()
    }
}

impl<R: AsyncRead + Unpin, T: DeserializeOwned> JsonlReader<R, T> {
    /// Wraps `reader` using the default strict policy.
    pub fn new(reader: R) -> Self {
        Self::with_config(reader, ReaderConfig::default())
    }

    /// Wraps `reader` with a malformed-line recovery policy.
    pub fn with_config(reader: R, config: ReaderConfig) -> Self {
        Self { inner: ReaderStream::new(reader, config) }
    }

    /// Returns the next record, or `None` when reading has permanently ended.
    ///
    /// I/O failures and Stop-policy errors are reported once, followed only by
    /// `None`. Report-policy errors are items and do not prevent recovery.
    /// Cancelling this future does not lose buffered records or partial lines.
    pub async fn next(&mut self) -> Option<Result<T, Error>> {
        self.next_with_position().await.map(|item| item.map(|located| located.record))
    }

    /// Returns the next record with its physical line number and byte offset.
    ///
    /// Has the same error, permanent-EOF and cancellation semantics as [`Self::next`].
    pub async fn next_with_position(&mut self) -> Option<Result<LocatedRecord<T>, Error>> {
        StreamExt::next(&mut self.inner).await
    }
}

impl<R, T> JsonlReader<R, T> {
    /// Number of malformed lines suppressed by the Skip policy.
    ///
    /// Blank lines are excluded, as are errors reported by Stop or Report.
    pub fn skipped_lines(&self) -> u64 {
        self.inner.skipped_lines()
    }

    /// Number of physical lines consumed, including blank lines.
    pub fn lines_read(&self) -> u64 {
        self.inner.lines_read()
    }

    /// Number of logically consumed bytes, including blanks and CR/LF.
    ///
    /// Does not include bytes buffered for an unfinished line.
    pub fn bytes_read(&self) -> u64 {
        self.inner.bytes_read()
    }

    /// Access to the safe, position-aware stream and its source via `get_ref`.
    ///
    /// **API change:** returns [`ReaderStream<R, T>`], not a bare [`FramedRead`].
    /// The internal frame cannot be unwrapped or mutated to bypass termination.
    pub fn inner(&self) -> &ReaderStream<R, T> {
        &self.inner
    }

    /// Returns the safe stream, retaining buffered data, positions and termination.
    ///
    /// **API change:** returns [`ReaderStream<R, T>`], not a bare [`FramedRead`].
    /// Its items are `Result<LocatedRecord<T>, Error>`. After strict failure, I/O
    /// failure or EOF, stream polling returns `None` without polling the source.
    pub fn into_inner(self) -> ReaderStream<R, T> {
        self.inner
    }
}

#[cfg(feature = "fs")]
impl<T: DeserializeOwned> JsonlReader<tokio::fs::File, T> {
    /// Opens `path` for buffered reading with the default strict configuration.
    pub async fn open(path: impl AsRef<std::path::Path>) -> std::io::Result<Self> {
        let file = tokio::fs::File::open(path).await?;
        Ok(Self::new(file))
    }
}
