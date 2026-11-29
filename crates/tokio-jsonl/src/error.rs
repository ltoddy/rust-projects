//! The crate-wide error type shared by framing, reading, writing and the
//! background appender.

/// Errors produced by framing, reading and writing JSON Lines.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// An I/O failure of the underlying reader or writer.
    #[error("i/o error: {0}")]
    Io(
        /// The original failure from the underlying reader or writer.
        #[from]
        std::io::Error,
    ),

    /// A line that does not parse into the expected type.
    #[error("line {line} at byte {byte_offset} is not valid JSON: {source}")]
    Json {
        /// 1-based number of the failing line.
        line: u64,
        /// Zero-based byte offset of the start of the failing physical line.
        byte_offset: u64,
        /// The underlying `serde_json` error.
        source: serde_json::Error,
    },

    /// A value that could not be serialized.
    #[error("failed to serialize record: {0}")]
    Serialize(
        /// The underlying JSON serialization failure.
        serde_json::Error,
    ),

    /// An operation would exceed the configured total file size.
    #[error("file size limit of {max_bytes} bytes exceeded")]
    FileSizeLimit {
        /// Maximum permitted file size in bytes, including line terminators.
        max_bytes: u64,
    },

    /// The writer has been closed and cannot accept further operations.
    #[error("writer is closed")]
    Closed,

    /// A shared failure retained by a background writer, including its original source.
    #[error("background writer failed: {0}")]
    Background(
        /// The original failure, shared without cloning its underlying I/O error.
        #[source]
        std::sync::Arc<Error>,
    ),
}
