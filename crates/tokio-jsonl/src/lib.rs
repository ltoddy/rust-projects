// A crate built with `default-features = false` is missing the items the docs
// link to; that is expected, so do not warn about the resulting dead links.
#![cfg_attr(
    any(not(feature = "fs"), not(feature = "background")),
    allow(rustdoc::broken_intra_doc_links)
)]

//! JSON Lines ([jsonl](https://jsonlines.org/)) for the tokio ecosystem.
//!
//! Built on [`tokio_util::codec`], the crate provides position-aware reading
//! and buffered append-mode writing. Background appenders add bounded
//! queues, observable shutdown, durability policies and size-based rotation.
//!
//! # Appending records
//!
//! ```no_run
//! use serde::Serialize;
//!
//! #[derive(Serialize)]
//! struct Event {
//!     level: &'static str,
//!     msg: &'static str,
//! }
//!
//! # #[tokio::main]
//! # async fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # #[cfg(feature = "fs")]
//! # {
//! let mut writer = tokio_jsonl::JsonlWriter::<_, Event>::open("events.jsonl").await?;
//! writer.write(&Event { level: "info", msg: "started" }).await?;
//! writer.close().await?;
//! # }
//! # Ok(())
//! # }
//! ```
//!
//! [`JsonlWriter::open`] opens in append mode, so each run adds to the file
//! instead of replacing it, and records are buffered (64 KiB by default) so a
//! hot loop does not turn every record into a syscall.
//!
//! # Appending from several tasks
//!
//! ```no_run
//! use serde::Serialize;
//!
//! #[derive(Serialize, Clone)]
//! struct Metric {
//!     name: String,
//!     value: f64,
//! }
//!
//! # #[tokio::main]
//! # async fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # #[cfg(feature = "background")]
//! # {
//! let handle = tokio_jsonl::spawn_writer::<Metric>("metrics.jsonl").await?;
//! let worker = handle.clone();
//! let producer = tokio::spawn(async move {
//!     worker
//!         .write(Metric { name: "cpu".into(), value: 0.5 })
//!         .await
//!         .unwrap();
//! });
//! producer.await?;
//! handle.close().await?;
//! # }
//! # Ok(())
//! # }
//! ```
//!
//! The background task owns the file and applies backpressure through a bounded
//! queue. Serialization failures belong to the calling record; terminal I/O
//! failures are retained by [`JsonlHandle::last_error`] and returned by `close`.
//! `write` confirms admission to the buffer, `write_confirmed` confirms flushing,
//! and `write_synced` confirms file sync. `flush` does not guarantee durability.
//! The default one-second flush timer is not a strict data-loss bound.
//!
//! [`SyncPolicy::OnFlush`] syncs on each flush, while `EveryRecord` syncs before
//! acknowledging each record. [`RotationConfig`] bounds active-file size and
//! archive retention. Rotation requires exclusive path ownership; renames are
//! not transactional and directory metadata is not synced. Keep the creating
//! runtime alive until `close` finishes; runtime cancellation is reported as an
//! error, not as successful draining.
//!
//! # Durability with rotation
//!
//! ```no_run
//! # #[tokio::main]
//! # async fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # #[cfg(feature = "background")]
//! # {
//! use tokio_jsonl::{RotationConfig, SyncPolicy, WriterConfig};
//!
//! let config = WriterConfig::new()
//!     .sync_policy(SyncPolicy::OnFlush)
//!     .rotation(RotationConfig { max_bytes: 16 * 1024 * 1024, max_files: 3 });
//! let handle = tokio_jsonl::spawn_writer_with::<u64>("events.jsonl", config).await?;
//! handle.write_confirmed(42).await?; // OnFlush also syncs this flush
//! handle.close().await?; // drain, flush + sync, and wait for task exit
//! # }
//! # Ok(())
//! # }
//! ```
//!
//! # One-shot helpers
//!
//! For small files, [`write_all`], [`append_all`] and [`read_all`] mirror
//! `std::fs`, so a script does not need to touch the reader and writer types:
//!
//! ```no_run
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Serialize, Deserialize)]
//! struct Event {
//!     level: String,
//! }
//!
//! # #[tokio::main]
//! # async fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # #[cfg(feature = "fs")]
//! # {
//! tokio_jsonl::write_all("events.jsonl", vec![Event { level: "info".into() }]).await?;
//! tokio_jsonl::append_all("events.jsonl", vec![Event { level: "warn".into() }]).await?;
//!
//! let all: Vec<Event> = tokio_jsonl::read_all("events.jsonl").await?;
//! assert_eq!(all.len(), 2);
//! # }
//! # Ok(())
//! # }
//! ```
//!
//! [`read_all`] fails on the first malformed line. Write helpers are
//! not transactional: an error can leave preceding records or a partial tail.
//!
//! # Reading
//!
//! ```no_run
//! use serde::Deserialize;
//!
//! #[derive(Deserialize)]
//! struct Event {
//!     level: String,
//! }
//!
//! # #[tokio::main]
//! # async fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # #[cfg(feature = "fs")]
//! # {
//! let mut reader = tokio_jsonl::JsonlReader::<_, Event>::open("events.jsonl").await?;
//! while let Some(event) = reader.next().await {
//!     let event = event?;
//!     println!("{}", event.level);
//! }
//! # }
//! # Ok(())
//! # }
//! ```
//!
//! # Recovering with positions
//!
//! ```no_run
//! use tokio_jsonl::{Error, JsonlReader, LocatedRecord, MalformedLinePolicy, ReaderConfig};
//!
//! # #[tokio::main]
//! # async fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let config = ReaderConfig::new().malformed_lines(MalformedLinePolicy::Report);
//! let mut reader = JsonlReader::<_, u64>::with_config(&b"\nbad\n42\n"[..], config);
//! assert!(matches!(reader.next_with_position().await,
//!     Some(Err(Error::Json { line: 2, byte_offset: 1, .. }))));
//! let located = reader.next_with_position().await.expect("recovered record")?;
//! assert_eq!(located, LocatedRecord { record: 42, line: 3, byte_offset: 5 });
//! assert!(reader.next().await.is_none());
//! # Ok(())
//! # }
//! ```
//!
//! # Format notes
//!
//! Blank lines are skipped, `\r\n` is accepted, and unterminated final lines are
//! returned. Lines have no length limit; newline scanning is linear even for
//! small input fragments, but an unterminated line stays buffered until its
//! terminator or EOF, so bound the source when reading untrusted input.
//!
//! [`ReaderConfig`] selects [`MalformedLinePolicy::Stop`] (default), `Report`
//! (return each bad line as an error and continue) or `Skip` (count and skip bad
//! lines). JSON errors carry physical line numbers and zero-based byte offsets.
//! [`JsonlReader::next_with_position`] returns positions for successful records,
//! and [`JsonlReader::into_inner`] returns a safe [`ReaderStream`] rather than a
//! bare `FramedRead`. Strict failure and EOF permanently end that stream.
//!
//! # Cargo features
//!
//! Everything is on by default. The codec and the in-memory reader / writer
//! need no features at all, so `default-features = false` keeps only
//! `JsonlCodec`, [`JsonlReader`] and [`JsonlWriter`] over any `AsyncRead` /
//! `AsyncWrite`.
//!
//! - `fs`: path-based constructors (`JsonlReader::open`, `JsonlWriter::open`,
//!   `create`, `sync`) and the one-shot [`read_all`] / [`write_all`] /
//!   [`append_all`] helpers. Pulls in `tokio/fs`.
//! - `background`: [`spawn_writer`], `spawn_writer_with`, [`WriterConfig`] and
//!   [`JsonlHandle`]. Implies `fs`, and adds `tokio/rt`, `tokio/sync`,
//!   `tokio/time` and `tokio/macros`.

#[cfg(feature = "background")]
mod background;
mod codec;
mod error;
#[cfg(feature = "fs")]
mod fs;
mod reader;
mod writer;

#[cfg(feature = "background")]
pub use background::{
    JsonlHandle, RotationConfig, SyncPolicy, WriterConfig, spawn_writer, spawn_writer_with,
};
pub use codec::{JsonlCodec, LocatedRecord};
pub use error::Error;
#[cfg(feature = "fs")]
pub use fs::{append_all, read_all, write_all};
pub use reader::{
    DEFAULT_READ_CAPACITY, JsonlReader, MalformedLinePolicy, ReaderConfig, ReaderStream,
};
pub use writer::{DEFAULT_FLUSH_THRESHOLD, JsonlWriter};
