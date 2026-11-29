//! Bounded, supervised background appenders. File paths must have one writer.

use std::future::Future;
use std::io;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use serde::Serialize;
use tokio::fs::{self, File, OpenOptions};
use tokio::io::{AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{self, Instant};

use crate::codec::encode_record;
use crate::error::Error;
use crate::writer::{DEFAULT_FLUSH_THRESHOLD, JsonlWriter};

/// Automatic file durability policy. Explicit `sync` always overrides this.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SyncPolicy {
    /// Flush to the OS only; do not automatically call `sync_all`.
    #[default]
    Never,
    /// Call `sync_all` after every flush, including threshold, timer and close.
    OnFlush,
    /// Flush and call `sync_all` before acknowledging every record, and on flush.
    EveryRecord,
}

/// Size-based rotation, at complete record boundaries.
///
/// Requires exclusive ownership of the active path and its archives. Archives
/// are `path.1` (newest) through `path.N`; `max_files` excludes the active file.
/// Rotation is NOT transactional: a failure can leave partially shifted archives.
/// File sync follows [`SyncPolicy`], but rename/create do not sync the directory;
/// this is not an audit-grade, power-loss-safe rotation protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RotationConfig {
    /// Hard byte limit for newly written active files, including LF.
    pub max_bytes: u64,
    /// Maximum number of retained archives (must be positive).
    pub max_files: usize,
}

/// Tuning for [`spawn_writer`]. Invalid public field values are rejected before
/// opening the file. Adding fields makes exhaustive struct literals incompatible;
/// prefer builders or `..WriterConfig::default()`.
#[derive(Debug, Clone)]
pub struct WriterConfig {
    /// Flush interval, default one second; must be positive and representable.
    pub flush_interval: Duration,
    /// Bytes triggering a flush, default [`DEFAULT_FLUSH_THRESHOLD`].
    pub flush_threshold: usize,
    /// Bounded queue slots, default 1024. Serialization happens after reservation.
    pub queue_capacity: usize,
    /// Automatic durability, default [`SyncPolicy::Never`].
    pub sync_policy: SyncPolicy,
    /// Total file byte limit including existing data and LF, without rotation.
    /// Rejected records do not stop the worker or change the file.
    pub max_file_size: Option<u64>,
    /// Optional rotation; cannot be combined with `max_file_size`.
    pub rotation: Option<RotationConfig>,
}

impl Default for WriterConfig {
    fn default() -> Self {
        Self {
            flush_interval: Duration::from_secs(1),
            flush_threshold: DEFAULT_FLUSH_THRESHOLD,
            queue_capacity: 1024,
            sync_policy: SyncPolicy::Never,
            max_file_size: None,
            rotation: None,
        }
    }
}

impl WriterConfig {
    /// Starts from the defaults.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the interval. Zero is rejected by `spawn_writer_with` validation.
    pub fn flush_interval(mut self, interval: Duration) -> Self {
        self.flush_interval = interval;
        self
    }

    /// Sets the flush threshold, clamping zero to one byte.
    pub fn flush_threshold(mut self, bytes: usize) -> Self {
        self.flush_threshold = bytes.max(1);
        self
    }

    /// Sets the queue capacity, clamping zero to one slot.
    pub fn queue_capacity(mut self, records: usize) -> Self {
        self.queue_capacity = records.max(1);
        self
    }

    /// Sets automatic file durability.
    pub fn sync_policy(mut self, policy: SyncPolicy) -> Self {
        self.sync_policy = policy;
        self
    }

    /// Sets or disables the total file byte limit (including LF).
    pub fn max_file_size(mut self, bytes: impl Into<Option<u64>>) -> Self {
        self.max_file_size = bytes.into();
        self
    }

    /// Sets or disables rotation.
    pub fn rotation(mut self, rotation: impl Into<Option<RotationConfig>>) -> Self {
        self.rotation = rotation.into();
        self
    }

    fn validate(&self) -> io::Result<Instant> {
        if self.flush_interval.is_zero()
            || self.flush_threshold == 0
            || self.queue_capacity == 0
            || self.queue_capacity > tokio::sync::Semaphore::MAX_PERMITS
            || self.max_file_size == Some(0)
            || self.rotation.is_some_and(|r| r.max_bytes == 0 || r.max_files == 0)
            || (self.rotation.is_some() && self.max_file_size.is_some())
        {
            return Err(invalid_config());
        }
        Instant::now().checked_add(self.flush_interval).ok_or_else(invalid_config)
    }

    fn file_limit(&self) -> Option<u64> {
        self.rotation.map(|r| r.max_bytes).or(self.max_file_size)
    }
}

fn invalid_config() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "invalid background writer configuration")
}

type Completion = Result<(), Arc<Error>>;
type Ack = oneshot::Sender<Result<(), Error>>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Confirmation {
    Buffered,
    Flushed,
    Synced,
}

enum Command {
    Write(Bytes, Confirmation, Ack),
    Flush(bool, Ack),
}

#[derive(Default)]
struct Lifecycle {
    closing: bool,
    error: Option<Arc<Error>>,
}

struct Shared {
    lifecycle: Mutex<Lifecycle>,
    shutdown: watch::Sender<bool>,
    completion: watch::Sender<Option<Completion>>,
    file_limit: Option<u64>,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, Lifecycle> {
        self.lifecycle.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn check_open(&self) -> Result<(), Error> {
        Self::check_state(&self.state())
    }

    fn check_state(state: &Lifecycle) -> Result<(), Error> {
        if let Some(error) = &state.error {
            Err(Error::Background(error.clone()))
        } else if state.closing {
            Err(Error::Closed)
        } else {
            Ok(())
        }
    }

    // Preserve the first failure before dropping the queue or sending any ack.
    fn fail(&self, error: Error) -> Arc<Error> {
        let mut state = self.state();
        state.closing = true;
        state.error.get_or_insert_with(|| Arc::new(error)).clone()
    }

    async fn wait(&self) -> Result<(), Error> {
        let mut completion = self.completion.subscribe();
        loop {
            if let Some(result) = completion.borrow_and_update().clone() {
                return result.map_err(Error::Background);
            }
            // Shared owns the sender for this entire wait, so it cannot close.
            if completion.changed().await.is_err() {
                return Err(Error::Closed);
            }
        }
    }
}

/// Cheap, cloneable handle. The queue contains encoded bytes, never `T`.
///
/// Serialization and size errors belong to the calling record and are nonterminal.
/// I/O/rotation failures are terminal and retained in [`last_error`](Self::last_error);
/// later operations return [`Error::Background`] sharing that original error.
/// Dropping all handles initiates best-effort draining, but runtime teardown can
/// interrupt it. Await [`close`](Self::close) for observable shutdown completion.
/// Runtime/supervisor cancellation is reported as a retained failure, even when
/// the supervisor was never polled, rather than leaving completion waits pending.
pub struct JsonlHandle<T> {
    tx: mpsc::Sender<Command>,
    shared: Arc<Shared>,
    _record: PhantomData<fn(T)>,
}

impl<T> Clone for JsonlHandle<T> {
    fn clone(&self) -> Self {
        Self { tx: self.tx.clone(), shared: self.shared.clone(), _record: PhantomData }
    }
}

impl<T: Serialize + Send> JsonlHandle<T> {
    /// Reserves bounded queue space, serializes on the caller, and waits for
    /// background admission. Success means buffered, not necessarily flushed.
    /// Cumulative file-limit rejection is returned to this call, not silently lost.
    /// Record length is never limited: the whole record is serialized.
    ///
    /// Cancellation after enqueue may still append the record; do not blindly retry.
    pub async fn write(&self, record: T) -> Result<(), Error> {
        self.write_mode(record, Confirmation::Buffered).await
    }

    /// Writes and waits for this record and its predecessors to be flushed.
    /// This is not durability unless the configured policy also syncs.
    pub async fn write_confirmed(&self, record: T) -> Result<(), Error> {
        self.write_mode(record, Confirmation::Flushed).await
    }

    /// Writes and waits for this record to be flushed and `sync_all` completed.
    /// With rotation, previously rotated archives are not retroactively synced;
    /// use `OnFlush`/`EveryRecord` to make every rotation sync its outgoing file.
    pub async fn write_synced(&self, record: T) -> Result<(), Error> {
        self.write_mode(record, Confirmation::Synced).await
    }

    async fn write_mode(&self, record: T, mode: Confirmation) -> Result<(), Error> {
        let permit = self.reserve().await?;
        let encoded = encode_record_buffered(&record);
        drop(record); // no &T or T is held across the acknowledgement await
        let encoded = encoded?;
        if let Some(max_bytes) =
            self.shared.file_limit.filter(|limit| encoded.len() as u64 > *limit)
        {
            return Err(Error::FileSizeLimit { max_bytes });
        }
        let (ack, done) = oneshot::channel();
        {
            let state = self.shared.state();
            Shared::check_state(&state)?;
            permit.send(Command::Write(encoded, mode, ack));
        }
        self.acknowledgement(done).await
    }
}

impl<T> JsonlHandle<T> {
    async fn reserve(&self) -> Result<mpsc::Permit<'_, Command>, Error> {
        let mut shutdown = self.shared.shutdown.subscribe();
        self.shared.check_open()?;
        let reserved = tokio::select! {
            biased;
            _ = shutdown.changed() => {
                self.shared.check_open()?;
                return Err(Error::Closed);
            },
            reserved = self.tx.reserve() => reserved,
        };
        match reserved {
            Ok(permit) => {
                self.shared.check_open()?;
                Ok(permit)
            },
            Err(_) => {
                // In particular, wait for the supervisor if the worker panicked.
                self.shared.wait().await?;
                Err(Error::Closed)
            },
        }
    }

    async fn acknowledgement(
        &self,
        mut done: oneshot::Receiver<Result<(), Error>>,
    ) -> Result<(), Error> {
        tokio::select! {
            biased;
            result = &mut done => match result {
                Ok(result) => result,
                Err(_) => {
                    self.shared.wait().await?;
                    Err(Error::Closed)
                },
            },
            completion = self.shared.wait() => {
                completion?;
                // Successful completion means the joined worker has sent/dropped
                // every ack. It may have become ready after select polled it.
                done.await.map_err(|_| Error::Closed)?
            },
        }
    }

    async fn barrier(&self, sync: bool) -> Result<(), Error> {
        let permit = self.reserve().await?;
        let (ack, done) = oneshot::channel();
        {
            let state = self.shared.state();
            Shared::check_state(&state)?;
            permit.send(Command::Flush(sync, ack));
        }
        self.acknowledgement(done).await
    }

    /// Flushes all commands enqueued before this barrier, following sync policy.
    /// Concurrent calls not yet enqueued are not covered by the barrier.
    pub async fn flush(&self) -> Result<(), Error> {
        self.barrier(false).await
    }

    /// Flushes prior commands and calls `sync_all`, regardless of sync policy.
    /// Only the active file is synced; directory metadata is not synced.
    pub async fn sync(&self) -> Result<(), Error> {
        self.barrier(true).await
    }

    /// Atomically rejects new operations on every clone, drains accepted commands,
    /// flushes, applies sync policy, shuts down the file, and awaits task exit.
    /// Concurrent/repeated calls share the same result. Once polled, cancelling
    /// this future cancels only the wait, never the shutdown request.
    /// Runtime/supervisor cancellation returns a failure promptly; in that case
    /// draining and worker exit are NOT guaranteed by the returned completion.
    pub async fn close(&self) -> Result<(), Error> {
        {
            let mut state = self.shared.state();
            state.closing = true;
            self.shared.shutdown.send_replace(true);
        }
        self.wait_closed().await
    }

    /// Passively waits for task exit without initiating close. A runtime/task
    /// cancellation failure may be published before the worker has exited.
    pub async fn wait_closed(&self) -> Result<(), Error> {
        self.shared.wait().await
    }

    /// Whether shutdown has started (not necessarily finished), or the task exited.
    pub fn is_closed(&self) -> bool {
        self.shared.state().closing || self.tx.is_closed()
    }

    /// The original terminal error, shared across all clones. Record rejection
    /// and serialization errors are nonterminal and do not populate this field.
    pub fn last_error(&self) -> Option<Arc<Error>> {
        self.shared.state().error.clone()
    }
}

impl<T> std::fmt::Debug for JsonlHandle<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JsonlHandle").field("closed", &self.is_closed()).finish_non_exhaustive()
    }
}

fn encode_record_buffered<T: Serialize>(record: &T) -> Result<Bytes, Error> {
    let mut buffer = BytesMut::new();
    encode_record(record, &mut buffer)?;
    Ok(buffer.freeze())
}

// A small private abstraction makes flush/sync/failure semantics testable without
// depending on OS timing or a filesystem that happens to fail.
trait Durable: AsyncWrite + Unpin + Send {
    fn sync_all(&self) -> impl Future<Output = io::Result<()>> + Send;
}

impl Durable for File {
    fn sync_all(&self) -> impl Future<Output = io::Result<()>> + Send {
        File::sync_all(self)
    }
}

struct Buffered<W> {
    writer: JsonlWriter<W, ()>,
    policy: SyncPolicy,
    threshold: usize,
}

impl<W: Durable> Buffered<W> {
    fn new(file: W, config: &WriterConfig) -> Self {
        Self {
            writer: JsonlWriter::new(file).with_flush_threshold(config.flush_threshold),
            policy: config.sync_policy,
            threshold: config.flush_threshold,
        }
    }

    async fn write(&mut self, bytes: Bytes, mode: Confirmation) -> Result<(), Error> {
        let full = self.writer.buffered_bytes().saturating_add(bytes.len()) >= self.threshold;
        self.writer.write_encoded(&bytes).await?;
        if full || mode != Confirmation::Buffered || self.policy == SyncPolicy::EveryRecord {
            self.flush(mode == Confirmation::Synced).await?;
        }
        Ok(())
    }

    async fn flush(&mut self, force_sync: bool) -> Result<(), Error> {
        self.writer.flush().await?;
        if force_sync || self.policy != SyncPolicy::Never {
            self.writer.get_ref().sync_all().await?;
        }
        Ok(())
    }

    async fn finish(&mut self, force_sync: bool) -> Result<(), Error> {
        self.flush(force_sync).await?;
        self.writer.get_mut().shutdown().await?;
        Ok(())
    }
}

trait WorkerSink: Send {
    fn write(
        &mut self,
        bytes: Bytes,
        mode: Confirmation,
    ) -> impl Future<Output = Result<(), Error>> + Send;
    fn flush(&mut self, force_sync: bool) -> impl Future<Output = Result<(), Error>> + Send;
    fn finish(&mut self) -> impl Future<Output = Result<(), Error>> + Send;
}

struct FileSink {
    // Option allows closing the outgoing file before any rename, including Windows.
    active: Option<Buffered<File>>,
    path: PathBuf,
    config: WriterConfig,
    // Includes already spilled data AND buffered records, initialized from metadata.
    length: u64,
}

impl FileSink {
    async fn rotate(&mut self, rotation: RotationConfig, force_sync: bool) -> Result<(), Error> {
        self.rotate_with(rotation, force_sync, fs::rename).await
    }

    async fn rotate_with<R, F>(
        &mut self,
        rotation: RotationConfig,
        force_sync: bool,
        mut rename: R,
    ) -> Result<(), Error>
    where
        R: FnMut(PathBuf, PathBuf) -> F + Send,
        F: Future<Output = io::Result<()>> + Send,
    {
        self.active.as_mut().ok_or(Error::Closed)?.finish(force_sync).await?;
        drop(self.active.take());
        remove_archive(&archive_path(&self.path, rotation.max_files)).await?;
        for index in (1..rotation.max_files).rev() {
            match rename(archive_path(&self.path, index), archive_path(&self.path, index + 1)).await
            {
                Ok(()) => {},
                Err(error) if error.kind() == io::ErrorKind::NotFound => {},
                Err(error) => return Err(error.into()),
            }
        }
        rename(self.path.clone(), archive_path(&self.path, 1)).await?;
        // Never truncate a file created by another writer during rotation.
        let file = OpenOptions::new().append(true).create_new(true).open(&self.path).await?;
        self.active = Some(Buffered::new(file, &self.config));
        self.length = 0;
        Ok(())
    }
}

fn archive_path(path: &Path, index: usize) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(format!(".{index}"));
    PathBuf::from(name)
}

async fn remove_archive(path: &Path) -> io::Result<()> {
    match fs::remove_file(path).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

impl WorkerSink for FileSink {
    async fn write(&mut self, bytes: Bytes, mode: Confirmation) -> Result<(), Error> {
        let added = bytes.len() as u64;
        if let Some(max_bytes) = self.config.file_limit() {
            if added > max_bytes {
                return Err(Error::FileSizeLimit { max_bytes });
            }
            if self.length.checked_add(added).is_none_or(|length| length > max_bytes) {
                if let Some(rotation) = self.config.rotation {
                    self.rotate(rotation, mode == Confirmation::Synced).await?;
                } else {
                    return Err(Error::FileSizeLimit { max_bytes });
                }
            }
        }
        self.active.as_mut().ok_or(Error::Closed)?.write(bytes, mode).await?;
        self.length = self.length.saturating_add(added);
        Ok(())
    }

    async fn flush(&mut self, force_sync: bool) -> Result<(), Error> {
        self.active.as_mut().ok_or(Error::Closed)?.flush(force_sync).await
    }

    async fn finish(&mut self) -> Result<(), Error> {
        self.active.as_mut().ok_or(Error::Closed)?.finish(false).await
    }
}

async fn run_worker<S: WorkerSink>(
    mut sink: S,
    mut rx: mpsc::Receiver<Command>,
    mut shutdown: watch::Receiver<bool>,
    shared: Arc<Shared>,
    interval: Duration,
    first_tick: Instant,
) -> Completion {
    let timer = time::sleep_until(first_tick);
    tokio::pin!(timer);
    let mut draining = *shutdown.borrow_and_update();
    if draining {
        rx.close();
    }
    loop {
        tokio::select! {
            _ = shutdown.changed(), if !draining => {
                draining = true;
                rx.close();
            },
            command = rx.recv() => {
                let (result, ack) = match command {
                    Some(Command::Write(bytes, mode, ack)) => (sink.write(bytes, mode).await, ack),
                    Some(Command::Flush(sync, ack)) => (sink.flush(sync).await, ack),
                    None => break,
                };
                match result {
                    Ok(()) => { let _ = ack.send(Ok(())); },
                    Err(error @ Error::FileSizeLimit { .. }) => { let _ = ack.send(Err(error)); },
                    Err(error) => {
                        let original = shared.fail(error);
                        rx.close();
                        let _ = ack.send(Err(Error::Background(original.clone())));
                        // No retry/final flush after an I/O failure.
                        return Err(original);
                    },
                }
            },
            _ = &mut timer => {
                sink.flush(false).await.map_err(|error| shared.fail(error))?;
                let next = Instant::now().checked_add(interval)
                    .ok_or_else(|| shared.fail(invalid_config().into()))?;
                timer.as_mut().reset(next);
            },
        }
    }
    shared.state().closing = true;
    sink.finish().await.map_err(|error| shared.fail(error))
}

// Construct outside the spawned future: dropping a never-polled supervisor
// must publish failure too. No lifecycle lock is held while notifying watches.
struct SupervisorGuard {
    shared: Arc<Shared>,
    armed: bool,
}

impl SupervisorGuard {
    fn new(shared: Arc<Shared>) -> Self {
        Self { shared, armed: true }
    }

    fn complete(&mut self, result: Completion) {
        self.shared.state().closing = true;
        self.shared.completion.send_replace(Some(result));
        self.armed = false;
    }
}

impl Drop for SupervisorGuard {
    fn drop(&mut self) {
        if self.armed {
            let original = self.shared.fail(Error::Io(io::Error::new(
                io::ErrorKind::Interrupted,
                "background writer runtime/task aborted; drain and worker exit are not guaranteed",
            )));
            // A detached worker might still be running. Reject new producers
            // immediately and ask it to close its receiver and drain if possible.
            self.shared.shutdown.send_replace(true);
            self.shared.completion.send_replace(Some(Err(original)));
        }
    }
}

async fn supervise_worker(worker: tokio::task::JoinHandle<Completion>, mut guard: SupervisorGuard) {
    let result = match worker.await {
        Ok(result) => result,
        Err(join_error) => Err(guard.shared.fail(Error::Io(io::Error::other(join_error)))),
    };
    // Join has completed: successful completion guarantees the worker is gone.
    guard.complete(result);
}

fn start_worker<T, S: WorkerSink + 'static>(
    sink: S,
    config: &WriterConfig,
    first_tick: Instant,
) -> JsonlHandle<T> {
    let (tx, rx) = mpsc::channel(config.queue_capacity);
    let (shutdown, shutdown_rx) = watch::channel(false);
    let (completion, _) = watch::channel(None);
    let shared = Arc::new(Shared {
        lifecycle: Mutex::new(Lifecycle::default()),
        shutdown,
        completion,
        file_limit: config.file_limit(),
    });
    let guard = SupervisorGuard::new(shared.clone());
    let worker = tokio::spawn(run_worker(
        sink,
        rx,
        shutdown_rx,
        shared.clone(),
        config.flush_interval,
        first_tick,
    ));
    tokio::spawn(supervise_worker(worker, guard));
    JsonlHandle { tx, shared, _record: PhantomData }
}

/// Starts an appender using [`WriterConfig::default`].
pub async fn spawn_writer<T>(path: impl AsRef<Path>) -> io::Result<JsonlHandle<T>>
where
    T: Serialize + Send,
{
    spawn_writer_with(path, WriterConfig::default()).await
}

/// Starts a supervised appender. Validation precedes all file operations.
///
/// Existing data is retained and counted toward size limits. A pre-existing
/// oversized file is not truncated; rotation archives it before the next record.
/// Hard size limits require exclusive ownership of the active path, even without
/// rotation: external writes are not tracked. Share clones instead of opening a
/// second writer. All terminal errors, including periodic/final flush and rotation,
/// are retained and returned by `close`. Normal closed operations return `Closed`.
pub async fn spawn_writer_with<T>(
    path: impl AsRef<Path>,
    config: WriterConfig,
) -> io::Result<JsonlHandle<T>>
where
    T: Serialize + Send,
{
    let first_tick = config.validate()?;
    let path = path.as_ref().to_path_buf();
    let file = OpenOptions::new().create(true).append(true).open(&path).await?;
    let length = file.metadata().await?.len();
    let sink = FileSink {
        active: Some(Buffered::new(file, &config)),
        path,
        config: config.clone(),
        length,
    };
    Ok(start_worker(sink, &config, first_tick))
}
