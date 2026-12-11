# tokio-jsonl

Buffered, append-oriented [JSON Lines](https://jsonlines.org/) for the tokio ecosystem.

Built on [`tokio_util::codec`](https://docs.rs/tokio-util/latest/tokio_util/codec/), the crate adds position-aware
reading with optional malformed-line recovery, plus buffered append-mode writing. Background appenders provide bounded
queues, observable shutdown, durability policies and size-based rotation. `JsonlReader` exposes a safe `ReaderStream`;
the codec can also be used directly with `FramedRead` / `FramedWrite`.

```toml
[dependencies]
tokio-jsonl = "0.2"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
serde = { version = "1", features = ["derive"] }
```

Requires Rust 1.85+ (edition 2024).

## Cargo features

Both features are on by default. With `default-features = false`, `JsonlCodec` is still available, and `JsonlReader`
and `JsonlWriter` still work with a source implementing `AsyncRead + Unpin` or a destination implementing
`AsyncWrite + Unpin`, respectively. These can be sockets, pipes, in-memory buffers, or file handles supplied by the
caller; the `Unpin` bound applies to the I/O type, not the record type.

| Feature      | Adds                                                                                                              | Pulls in                                               |
|--------------|-------------------------------------------------------------------------------------------------------------------|--------------------------------------------------------|
| `fs`         | `JsonlReader::open`, `JsonlWriter::open` / `create` / `sync`, `read_all` / `write_all` / `append_all`             | `tokio/fs`                                             |
| `background` | `spawn_writer`, `spawn_writer_with`, `WriterConfig`, `JsonlHandle`, `SyncPolicy`, `RotationConfig` (implies `fs`) | `tokio/rt`, `tokio/sync`, `tokio/time`, `tokio/macros` |

To build without the file helpers or background writer:

```toml
tokio-jsonl = { version = "0.2", default-features = false }
```

To enable the file helpers without the background writer:

```toml
tokio-jsonl = { version = "0.2", default-features = false, features = ["fs"] }
```

## Appending to a file

`JsonlWriter::open` opens in append mode: an existing file is extended, a missing one is created. Records are buffered,
so a hot loop does not turn every record into a syscall.

Before appending to an existing nonempty file, ensure its last byte is LF (`\n`). `JsonlWriter::open`, `append_all`,
and the background writer do not insert a separator before the first appended record, so without LF it would join the
previous line. This check is not needed for a new file, including when rotation creates a new active file before
writing the record. If rotation is enabled but the record still goes into the existing file, the LF requirement applies.

```rust
use serde::Serialize;

#[derive(Serialize)]
struct Event<'a> {
    level: &'a str,
    msg: &'a str,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut writer = tokio_jsonl::JsonlWriter::<_, Event<'_>>::open("events.jsonl").await?;

    for _ in 0..1_000 {
        writer.write(&Event { level: "info", msg: "tick" }).await?;
    }

    writer.close().await?; // flush + shutdown, consumes the writer
    Ok(())
}
```

Use `JsonlWriter::create` instead if you want to truncate the file, or `JsonlWriter::new(any_async_write)` to write to a
socket, a pipe, or an in-memory buffer.

## Appending from many tasks

`spawn_writer` (the `background` feature) hands the file to a background task and gives you a cheap, cloneable handle.
The task flushes on a timer and applies backpressure through a bounded queue. Each call first reserves a queue slot,
then serializes the whole record on the caller, enqueues encoded bytes (not `T`), and waits
for the worker to accept the record into its buffer. Serialization errors and configured size-limit errors reject only
that record; success is not a durability guarantee.

```rust
use serde::Serialize;

#[derive(Serialize)]
struct Metric {
    name: String,
    value: f64,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let handle = tokio_jsonl::spawn_writer::<Metric>("metrics.jsonl").await?;

    let mut tasks = Vec::new();
    for _ in 0..8 {
        let handle = handle.clone();
        tasks.push(tokio::spawn(async move {
            for _ in 0..1_000 {
                handle
                    .write(Metric { name: "cpu".into(), value: 0.5 })
                    .await
                    .unwrap();
            }
        }));
    }
    for task in tasks {
        task.await?;
    }

    handle.close().await?; // reject new writes on all clones, drain and wait for task exit
    Ok(())
}
```

Tune it with `spawn_writer_with(path, WriterConfig::new().flush_interval(..))`.

`last_error()` returns the original terminal I/O/rotation/task failure as `Option<Arc<Error>>`; later operations return
`Error::Background` sharing that error. Record rejection and serialization errors do not populate it. `close()` rejects
new operations on **all clones**, drains accepted commands, flushes, applies the sync policy, shuts down the file and
waits for task exit. Concurrent or repeated closes share the result. Once polled, cancelling `close()` cancels only the
wait, not shutdown; `wait_closed()` passively waits without requesting shutdown. Keep the creating runtime alive until
close finishes: runtime/supervisor cancellation returns failure, not successful draining or guaranteed worker exit.
Dropping the last handle only initiates best-effort draining and cannot report its result.

## One-shot helpers

For small files the crate mirrors `std::fs`, so a script never has to name the reader or writer types:

```rust
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct Event {
    level: String,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = "one-shot-events.jsonl";
    tokio_jsonl::write_all(path, [Event { level: "info".into() }]).await?; // truncates the file
    tokio_jsonl::append_all(path, [Event { level: "warn".into() }]).await?;

    let events: Vec<Event> = tokio_jsonl::read_all(path).await?;
    for event in events {
        println!("{}", event.level);
    }
    Ok(())
}
```

All three return the crate's `Error`. `read_all` uses the default strict reader: a malformed line fails the call with
its physical line number and byte offset; nothing malformed is silently skipped. It collects every decoded record in
memory — use `JsonlReader` for larger inputs or recovery.

The write helpers are **not atomic or transactional**. `write_all` truncates immediately; either write helper can leave
preceding records or a partial tail on failure. Successful completion flushes and closes but does not call `sync_all`.
After a file write/flush error, stop appending and inspect or repair the tail before resuming. Use `JsonlWriter` /
`spawn_writer` for a long-lived appender rather than repeated `append_all` calls.

## Reading

This example reads the `events.jsonl` file created by the first appending example above.

```rust
use serde::Deserialize;

#[derive(Deserialize)]
struct Event {
    level: String,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut reader = tokio_jsonl::JsonlReader::<_, Event>::open("events.jsonl").await?;

    while let Some(event) = reader.next().await {
        println!("{}", event?.level);
    }

    Ok(())
}
```

### Recovering with positions

Use `JsonlReader::with_config(source, ReaderConfig)` for recovery instead of the default strict policy. For a file, open
a `tokio::fs::File` and pass it as the source; `JsonlReader::open` uses the default strict configuration.

```rust
use tokio_jsonl::{Error, JsonlReader, MalformedLinePolicy, ReaderConfig};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = ReaderConfig::new().malformed_lines(MalformedLinePolicy::Report);
    let mut reader = JsonlReader::<_, u64>::with_config(&b"\nbad\n42\n"[..], config);

    assert!(matches!(reader.next_with_position().await,
        Some(Err(Error::Json { line: 2, byte_offset: 1, .. }))));
    let located = reader.next_with_position().await.expect("recovered record")?;
    assert_eq!((located.record, located.line, located.byte_offset), (42, 3, 5));
    Ok(())
}
```

`next()` returns values; `next_with_position()` returns `LocatedRecord<T> { record, line, byte_offset }`. Line numbers
are one-based physical lines (including blanks and rejected lines); byte offsets are zero-based starts of those lines.
Need `Stream` combinators? `inner()` borrows, and `into_inner()` returns, a `ReaderStream` whose items are
`Result<LocatedRecord<T>, Error>`. It retains recovery, buffered data and permanent termination guarantees, unlike a
bare `FramedRead`.

## Behavior worth knowing

### Durability

- `JsonlWriter::write()` buffers a record and spills bytes at the threshold (64 KiB by default); it does not necessarily
  flush the underlying writer. `JsonlHandle::write()` waits for background buffer admission, not just enqueueing.
- Background `write_confirmed()` waits for the record and its predecessors to be flushed; `write_synced()` waits for
  flushing and `sync_all` on the active file. `flush()` / `sync()` are barriers for commands enqueued before them, not
  concurrent calls that have yet to enqueue.
- For files, successful `flush()` hands bytes to the OS, not necessarily persistent storage. A process crash loses
  userspace buffers but normally leaves OS-cached data available; a machine crash or power loss can also lose that
  cache. `sync()` adds `sync_all` (`fsync`) to request persistence, subject to OS/filesystem/storage guarantees.
- `SyncPolicy::Never` (default) does no automatic sync. `OnFlush` syncs on threshold, timer, explicit and closing
  flushes,
  including the outgoing file during rotation. `EveryRecord` flushes and syncs before acknowledging each record and
  also syncs on flush. Explicit `sync()` / `write_synced()` override `Never` for the active file; they do not
  retroactively sync previously rotated archives.
- **Dropping a direct writer loses its remaining buffer.** Its `close()` consumes it and flushes/shuts down without
  syncing; call `sync()` after the final record and before close for persistence. Background `close()` follows its sync
  policy. The default one-second flush interval is **not a strict loss bound**: scheduling delays, slow I/O, failures
  and runtime teardown can prevent timely flushing, and unsynced OS data is still vulnerable to machine failure.
- `O_APPEND` appends each underlying write without seeking; it does **not** make a record or batch atomic. Short writes
  may split records across multiple writes, which can interleave with another process. Use one writer per file and
  share background handle clones instead of opening competing writers.
- File write/flush errors can leave a prefix or partial tail; internal file buffering may lose an unwritten suffix.
  Stop appending and inspect or repair the tail before resuming. A successful retry cannot prove complete recovery,
  and cancellation does not roll back accepted bytes. Do not blindly retry a record after enqueueing or partial I/O.
  Background terminal failures stop the worker without retrying or attempting a final flush.

### Durability with rotation

```rust
use tokio_jsonl::{RotationConfig, SyncPolicy, WriterConfig};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = WriterConfig::new()
        .sync_policy(SyncPolicy::OnFlush)
        .rotation(RotationConfig { max_bytes: 16 * 1024 * 1024, max_files: 3 });
    let handle = tokio_jsonl::spawn_writer_with::<u64>("rotating-events.jsonl", config).await?;
    handle.write_confirmed(42).await?; // OnFlush also syncs this flush
    handle.close().await?; // drain, flush + sync, and wait for task exit
    Ok(())
}
```

`RotationConfig::max_bytes` limits newly written active files, including LF, at complete record boundaries;
`max_files` must be positive and counts archives, not the active file. Archives are `path.1` (newest) through `path.N`;
rotation removes the oldest and shifts the retained archives. Existing file bytes and buffered records count toward the
limit. An existing oversized file is not truncated: it is archived before the next accepted record. A single record
that cannot fit is rejected without rotating or stopping the worker.

Rotation requires **exclusive ownership of the active and archive paths**. It is nontransactional: a
rename/remove/create
failure can leave partially shifted archives and terminates the worker. File sync follows the policy, but directory
metadata for renames and file creation is **not synced**. Finite retention deletes old records; even with `OnFlush` or
`EveryRecord`, this is not an audit-grade, power-loss-safe rotation protocol or an immutable audit log.

Without rotation, `WriterConfig::max_file_size(Some(bytes))` caps total size including existing data, buffered records
and LF. A record exceeding the remaining capacity returns `Error::FileSizeLimit` to that call without changing the file
or stopping the worker. This cap also requires exclusive path ownership: external writes are not tracked. The default
is `None` (no file cap), and it cannot be combined with rotation.

### Decoding

- Blank and ASCII-whitespace-only lines are skipped; `\r\n` is accepted alongside `\n`. A final line without LF is
  decoded if it is valid.
- There is **no line-length limit** on the read side, and `ReaderConfig` only carries `malformed_lines`. A physical
  line is buffered until its terminating LF arrives, however large it is, so input that never contains a newline keeps
  accumulating in memory. Newline scanning stays incremental and linear, but the buffer itself is not bounded: for
  external or otherwise untrusted input, cap bytes above the reader yourself (for example wrap the source in a
  byte-limited `AsyncRead`) and treat that cap as the real limit.
- An incremental scan cursor keeps newline search linear even for small input fragments; bytes already inspected are
  not re-scanned.
- `MalformedLinePolicy::Stop` (default) reports the first JSON error once, then permanently ends the reader. `Report`
  emits each bad line as an error and continues at the next physical line; `Skip` suppresses and counts those errors.
  I/O errors always end reading. `Error::Json` carries `line` and `byte_offset`.
- `lines_read()` counts consumed physical lines, including blanks. `bytes_read()` counts logically consumed bytes,
  including CR/LF and blanks, but not buffered bytes of an unfinished line. `skipped_lines()` counts only errors
  suppressed by `Skip`, not blanks or errors emitted by `Stop` / `Report`.
- Strict failure, I/O failure and EOF permanently end `JsonlReader` and `ReaderStream`; they do not resume if more data
  later appears. These are not tail-following readers.

## Defaults

| Setting                            | Default          | Configuration / API                                                   |
|------------------------------------|------------------|-----------------------------------------------------------------------|
| Buffered bytes before a write      | 64 KiB           | `JsonlWriter::with_flush_threshold` / `WriterConfig::flush_threshold` |
| Flush interval (background writer) | 1 s              | `WriterConfig::flush_interval`                                        |
| Queue depth before writers wait    | 1024 slots       | `WriterConfig::queue_capacity`                                        |
| Initial reader buffer capacity     | 64 KiB           | `DEFAULT_READ_CAPACITY` (not a line limit)                            |
| Line / record byte limit           | None (unbounded) | none, on either side; cap the source `AsyncRead` if needed            |
| Malformed-line policy              | `Stop`           | `ReaderConfig::malformed_lines`                                       |
| Automatic file sync                | `Never`          | `WriterConfig::sync_policy`                                           |
| Total file size cap                | `None`           | `WriterConfig::max_file_size`                                         |
| Rotation                           | `None`           | `WriterConfig::rotation`                                              |

There is no independent line or record length limit: the reader buffers a whole line and the background writer
serializes a whole record before checking its size. If a serialized record (including LF) exceeds the configured file
limit by itself, the handle rejects it before enqueueing. If it fits on its own but exceeds the active file's remaining
capacity, the worker rotates before writing when rotation is configured; otherwise it rejects the record. In both
rejection cases, the write call returns `Error::FileSizeLimit`.

### Migrating from 0.1 to 0.2

When upgrading from 0.1 to 0.2, check these API changes:

- Line-length limiting is gone on both sides: `DEFAULT_MAX_LINE_LENGTH`, `Error::LineTooLong`,
  `Error::RecordTooLarge`, `JsonlCodec::with_max_line_length`, `ReaderConfig::max_line_length` and
  `WriterConfig::max_record_length` were removed. `ReaderConfig` is now just `malformed_lines`. Enforce your own byte
  cap on the source if you need one.
- `Error::Json` adds `byte_offset`, and there are new error variants. Update exhaustive patterns, or use `..` / a
  wildcard
  where appropriate.
- `WriterConfig` adds `sync_policy`, `max_file_size` and `rotation`. Use builders or
  `..WriterConfig::default()` instead of exhaustive struct literals.
- `JsonlReader::inner()` / `into_inner()` expose `ReaderStream`, not bare `FramedRead`, with positioned
  `Result<LocatedRecord<T>, Error>` items. Use `next()` if only the value is needed.

## Performance (historical baseline)

**Historical measurements from before the reliability changes above, not results for the current implementation.**
Medians from `cargo bench` (`benches/throughput.rs`) on an Apple M3 Pro, release profile, 2,000 records of ~120 bytes
per iteration. File rows appended to a temp file without `fsync` and measured page-cache I/O, not durable writes.
Re-run benchmarks with your limits, sync policy and rotation settings before drawing current performance conclusions.

| Benchmark               | Time / 2,000 records | Throughput   | What it measures                             |
|-------------------------|----------------------|--------------|----------------------------------------------|
| `encode`                | 175 µs               | 11.4 M rec/s | serialization alone, no I/O                  |
| `append_buffered`       | 322 µs               | 6.2 M rec/s  | historical batching and flush path           |
| `append_via_handle`     | 506 µs               | 3.9 M rec/s  | historical background handle path            |
| `append_flush_each`     | 29.3 ms              | 68 K rec/s   | historical per-record flushing               |
| `decode`                | 474 µs               | 4.2 M rec/s  | line framing plus `serde_json`               |
| `decode_serde_baseline` | 336 µs               | 5.9 M rec/s  | the same bytes straight through `serde_json` |

## Using the codec directly

`JsonlCodec` provides the format's `Decoder` / `Encoder` implementation. Its direct decoder emits values (`Item = T`)
and returns malformed-line errors as decoder errors; use `JsonlReader` / `ReaderStream` for recovery and positions.
For this example, declare these direct dependencies in your `Cargo.toml`:

```toml
[dependencies]
tokio-jsonl = { version = "0.2", default-features = false }
bytes = "1"
serde_json = "1"
tokio-util = { version = "0.7", features = ["codec"] }
```

```rust
use bytes::BytesMut;
use serde_json::{Value, json};
use tokio_jsonl::JsonlCodec;
use tokio_util::codec::{Decoder, Encoder};

fn main() -> Result<(), tokio_jsonl::Error> {
    let mut codec = JsonlCodec::<Value>::new();
    let mut buf = BytesMut::new();
    codec.encode(json!({ "level": "info" }), &mut buf)?;
    assert_eq!(&buf[..], b"{\"level\":\"info\"}\n");

    while let Some(value) = codec.decode(&mut buf)? {
        println!("{value}");
    }
    Ok(())
}
```

Pass the codec to `FramedRead` / `FramedWrite` for `Stream` / `Sink` access. For `StreamExt` methods such as `next`,
add `futures-util = "0.3"` or `tokio-stream = "0.1"` to your dependencies. For `SinkExt` methods, enable the
`futures-util` `sink` feature: `futures-util = { version = "0.3", features = ["sink"] }`. `SinkExt::send` flushes
after each record; use `feed` plus periodic `flush` for bulk appends. A bare `FramedRead` does not provide the reader's
`Report` / `Skip` recovery or permanent termination guarantees.
