//! Buffered, append-oriented writing of JSON Lines.

use bytes::{Buf, BytesMut};
use serde::Serialize;
use tokio::io::{AsyncWrite, AsyncWriteExt};
use tokio_util::codec::Encoder;

use crate::codec::JsonlCodec;
use crate::error::Error;

/// How many encoded bytes are buffered before they are handed to the inner
/// writer (default 64 KiB).
pub const DEFAULT_FLUSH_THRESHOLD: usize = 64 * 1024;

/// Writes `T` values as JSON Lines to an [`AsyncWrite`].
///
/// Records are serialized into an in-memory buffer and only written out when
/// the buffer reaches the flush threshold, or when [`flush`](Self::flush) /
/// [`close`](Self::close) is called. This keeps `write` from doing a syscall
/// per record, which is what matters when appending to a file continuously.
///
/// Because of that buffering, **data buffered but not yet flushed is lost if
/// the writer is dropped**. Await [`close`](Self::close) when shutting down,
/// or [`flush`](Self::flush) if you need to keep using the writer. With the
/// `background` feature, `spawn_writer` flushes on an interval; await the
/// background handle's `close()` to wait for shutdown and observe errors.
/// Dropping handles alone does not guarantee that shutdown has completed.
/// Flushing and closing do not guarantee file durability; use `sync()` for that.
pub struct JsonlWriter<W, T> {
    writer: W,
    codec: JsonlCodec<T>,
    buf: BytesMut,
    flush_threshold: usize,
}

impl<W, T> std::fmt::Debug for JsonlWriter<W, T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JsonlWriter")
            .field("buffered_bytes", &self.buf.len())
            .field("flush_threshold", &self.flush_threshold)
            .finish_non_exhaustive()
    }
}

impl<W: AsyncWrite + Unpin, T: Serialize> JsonlWriter<W, T> {
    /// Wraps `writer`, buffering up to [`DEFAULT_FLUSH_THRESHOLD`] bytes.
    pub fn new(writer: W) -> Self {
        Self {
            writer,
            codec: JsonlCodec::new(),
            buf: BytesMut::with_capacity(DEFAULT_FLUSH_THRESHOLD),
            flush_threshold: DEFAULT_FLUSH_THRESHOLD,
        }
    }

    /// Sets how many buffered bytes trigger an automatic write out.
    ///
    /// A threshold of `1` effectively makes every record hit the inner writer,
    /// while still coalescing nothing.
    pub fn with_flush_threshold(mut self, bytes: usize) -> Self {
        self.flush_threshold = bytes.max(1);
        self
    }

    /// Serializes one record into the buffer. Does no I/O.
    ///
    /// A serialization error leaves the existing buffer unchanged.
    pub fn encode(&mut self, record: &T) -> Result<(), Error> {
        self.codec.encode(record, &mut self.buf)
    }

    /// Writes the buffer out once it reached the flush threshold.
    ///
    /// Split from [`encode`](Self::encode) so a caller can serialize without
    /// holding a borrow across an `.await`, which keeps `write` futures `Send`
    /// for records that are `Send` but not `Sync`. On I/O failure or
    /// cancellation, this layer retains only bytes not yet accepted by the
    /// inner writer and does not replay accepted bytes. `flush` can drain this
    /// layer's remainder even below the threshold, but cannot recover bytes
    /// lost by an internally buffered writer. For files, stop appending after
    /// write/flush errors and inspect or repair the tail; a successful retry
    /// does not prove complete records were recovered. See [`flush`](Self::flush).
    pub async fn spill_if_full(&mut self) -> Result<(), Error> {
        if self.buf.len() >= self.flush_threshold {
            self.spill().await?;
        }
        Ok(())
    }

    /// Serializes one record into the buffer, writing out the buffer once it
    /// has grown past the flush threshold.
    ///
    /// # Errors and cancellation
    ///
    /// Serialization errors leave the buffer unchanged. Once serialization
    /// succeeds, the record is buffered before any I/O is awaited. If this
    /// future fails during I/O or is cancelled after being polled, the record
    /// may already be buffered or partially accepted by the inner writer. Do
    /// not automatically call `write` again with the same record: that could
    /// append a duplicate. `flush` can drain bytes still held by this layer
    /// without replaying accepted bytes; it cannot restore bytes lost by the
    /// inner writer's buffering after an I/O or flush error. For files, stop
    /// appending after such errors and inspect or repair the tail; even a
    /// successful retry does not guarantee complete record recovery. See
    /// [`flush`](Self::flush) for the limits of retrying.
    pub async fn write(&mut self, record: &T) -> Result<(), Error> {
        self.encode(record)?;
        self.spill_if_full().await
    }

    /// Appends an already encoded JSON Lines record, including its newline,
    /// without serializing or validating it, then spills at the threshold.
    ///
    /// As with `write`, once polled the record may already be buffered or
    /// partially accepted on error or cancellation. Do not resubmit the record.
    /// `flush` drains only this layer's remainder, not bytes lost by the inner
    /// writer; the same file error recovery limits apply.
    #[cfg(feature = "background")]
    pub(crate) async fn write_encoded(&mut self, record: &[u8]) -> Result<(), Error> {
        self.buf.extend_from_slice(record);
        self.spill_if_full().await
    }

    /// Writes buffered records to the inner writer without flushing it.
    async fn spill(&mut self) -> Result<(), Error> {
        while !self.buf.is_empty() {
            match self.writer.write(&self.buf).await {
                Ok(0) => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::WriteZero,
                        "failed to write buffered JSON Lines",
                    )
                    .into());
                },
                // Record progress before the next await so an error or
                // cancellation cannot cause an accepted prefix to be replayed.
                Ok(written) => self.buf.advance(written),
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    /// Writes out buffered records and flushes the inner writer.
    ///
    /// On error or cancellation, this layer removes bytes already accepted by
    /// the inner writer from its buffer. Retrying `flush` drains only this
    /// layer's remainder and does not replay that accepted prefix, even if the
    /// inner writer's flush failed. This is a progress guarantee at the
    /// `AsyncWrite` boundary, not a guarantee that accepted bytes reached the
    /// destination or that a retry can recover complete records.
    ///
    /// Internally buffered writers, including `tokio::fs::File`, may accept
    /// bytes into their own buffer and then permanently lose an unwritten
    /// suffix on an I/O or flush error. This layer cannot recover those bytes;
    /// a later successful retry does not prove that the record is complete.
    /// After a file write/flush error, stop appending and inspect or repair the
    /// file tail before resuming. Retrying is appropriate only when the inner
    /// writer's recovery semantics are understood. No generic poison state is
    /// imposed here; callers are responsible for deciding whether to continue.
    ///
    /// Successful flushing is not a durability guarantee (use `sync()` for
    /// files). Cancellation also does not undo bytes already accepted.
    pub async fn flush(&mut self) -> Result<(), Error> {
        self.spill().await?;
        self.writer.flush().await?;
        Ok(())
    }

    /// Flushes and shuts the inner writer down.
    ///
    /// This consumes the writer. On error or cancellation, bytes still buffered
    /// by this layer are lost and shutdown may be incomplete. To retain the
    /// option of retrying this layer's remainder, call [`flush`](Self::flush)
    /// before `close`, subject to the inner writer's recovery semantics.
    /// Accepted bytes are not replayed, but internally buffered writers may
    /// permanently lose bytes on I/O or flush errors. For files, stop appending
    /// and inspect or repair the tail after write/flush errors; a later
    /// successful `flush` or `close` does not prove complete record recovery.
    /// This does not call `fsync`; call `sync()` before `close` if durability
    /// is required.
    pub async fn close(mut self) -> Result<(), Error> {
        self.flush().await?;
        self.writer.shutdown().await?;
        Ok(())
    }

    /// Encoded bytes waiting to be written out.
    pub fn buffered_bytes(&self) -> usize {
        self.buf.len()
    }

    /// The wrapped writer.
    pub fn get_ref(&self) -> &W {
        &self.writer
    }

    /// The wrapped writer, mutably.
    ///
    /// Direct writes bypass the JSON Lines buffer and can reorder records or
    /// interleave with a partially written record. Successfully call
    /// [`flush`](Self::flush) first. Changing the inner writer's position or
    /// state can also corrupt subsequent output.
    pub fn get_mut(&mut self) -> &mut W {
        &mut self.writer
    }

    /// Unwraps the inner writer without flushing or shutting it down.
    ///
    /// Buffered bytes are discarded, potentially leaving a partial record if
    /// an earlier spill failed or was cancelled. Successfully call
    /// [`flush`](Self::flush) before unwrapping to avoid losing those bytes.
    pub fn into_inner(self) -> W {
        self.writer
    }
}

#[cfg(feature = "fs")]
impl<T: Serialize> JsonlWriter<tokio::fs::File, T> {
    /// Creates (or truncates) `path` and writes a new jsonl file.
    pub async fn create(path: impl AsRef<std::path::Path>) -> std::io::Result<Self> {
        let file = tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(path)
            .await?;
        Ok(Self::new(file))
    }

    /// Opens `path` for appending, creating it if it does not exist.
    ///
    /// The file is opened with `O_APPEND`, so each underlying write appends
    /// without an explicit seek. A record or buffered batch can require
    /// multiple underlying writes (for example, after a short write), so this
    /// does not guarantee that complete records cannot interleave with writes
    /// from other processes. Use one writer per file, sharing a background
    /// handle when needed. For durability, call [`sync`](Self::sync); append
    /// mode and [`close`](Self::close) alone do not persist data to storage.
    pub async fn open(path: impl AsRef<std::path::Path>) -> std::io::Result<Self> {
        let file = tokio::fs::OpenOptions::new().create(true).append(true).open(path).await?;
        Ok(Self::new(file))
    }

    /// Flushes buffered records and asks the OS to persist them (`fsync`).
    ///
    /// Unlike [`close`](Self::close), this does not consume or shut down the
    /// writer. It first calls [`flush`](Self::flush), then `sync_all`. This layer
    /// does not replay bytes already accepted by the file, but an I/O error
    /// during writing or flushing can permanently lose a suffix from the file's
    /// internal buffer. After such an error, stop appending and inspect or
    /// repair the tail; a successful retry does not prove complete records
    /// were recovered.
    ///
    /// If flushing succeeded and only `sync_all` failed, that failure alone
    /// does not mean data was lost: durability is unconfirmed. Retry `sync` to
    /// confirm persistence. Sync cannot restore bytes lost by an earlier
    /// write/flush error. Call `sync` after the final record and before `close`
    /// if durability is required; later writes need another sync.
    pub async fn sync(&mut self) -> Result<(), Error> {
        self.flush().await?;
        self.writer.sync_all().await?;
        Ok(())
    }
}
