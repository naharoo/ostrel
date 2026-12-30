//! Redis servers for the crate's unit tests, started in Docker with testcontainers, and the secrets and
//! certificates they are configured with.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ostrel_backend::types::NewCall;
use ostrel_config::SecretSource;
use ostrel_gateway_proto::identifiers::{CallId, GroupName, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, TraceContext};
use ostrel_gateway_proto::ostrel::{Delivery, Dispatch};
use ostrel_proto::ostrel::internal::v1::{CallRecordInit, PolicySnapshot};
use ostrel_values::Ts;
use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair, KeyUsagePurpose};
use redis::aio::MultiplexedConnection;
use testcontainers::core::{IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};

use crate::keys::KeyPrefix;
use crate::published_port::{Bounds, Speaks, until_answers};
use crate::settings::{RedisSettings, RedisTarget};

const REDIS_PORT: u16 = 6379;

/// A Redis server in a container, removed when dropped.
pub(crate) struct TestRedis {
    pub(crate) container: ContainerAsync<GenericImage>,
    pub(crate) url: String,
}

impl TestRedis {
    /// The oldest Redis the adapter supports, with its default configuration (`noeviction`).
    pub(crate) async fn start() -> Self {
        Self::start_with(&[]).await
    }

    /// Redis started with extra `redis-server` arguments, such as `--maxmemory-policy allkeys-lru`.
    pub(crate) async fn start_with(server_args: &[&str]) -> Self {
        let _starting = crate::container_start::permit()
            .await
            .expect("a slot to start the Redis container in");
        let command = std::iter::once("redis-server").chain(server_args.iter().copied());
        let container = GenericImage::new("redis", "7.0-alpine")
            .with_exposed_port(REDIS_PORT.tcp())
            .with_wait_for(WaitFor::message_on_stdout("Ready to accept connections"))
            .with_container_name(crate::container_name::unique("redis"))
            .with_cmd(command)
            .start()
            .await
            .expect("Redis tests need Docker: start the Docker daemon or mount its socket");
        let host = container.get_host().await.unwrap();
        let port = container.get_host_port_ipv4(REDIS_PORT).await.unwrap();
        until_answers(
            container.id(),
            &format!("{host}:{port}"),
            Speaks::Plain,
            Bounds::READY,
        )
        .await
        .unwrap();
        Self {
            container,
            url: format!("redis://{host}:{port}"),
        }
    }

    /// A connection outside the adapter, for arranging and inspecting server state.
    pub(crate) async fn admin(&self) -> MultiplexedConnection {
        redis::Client::open(self.url.as_str())
            .unwrap()
            .get_multiplexed_async_connection()
            .await
            .unwrap()
    }

    /// The URL of this server for `user`, who must exist (see [`TestRedis::add_user`]).
    pub(crate) fn url_for(&self, user: &str, password: &str) -> String {
        self.url
            .replacen("redis://", &format!("redis://{user}:{password}@"), 1)
    }

    /// Adds an ACL user with the given rules, e.g. `["~*", "&*", "+@all", "-config"]`.
    pub(crate) async fn add_user(&self, user: &str, password: &str, rules: &[&str]) {
        let mut command = redis::cmd("ACL");
        command
            .arg("SETUSER")
            .arg(user)
            .arg("on")
            .arg(format!(">{password}"));
        for rule in rules {
            command.arg(*rule);
        }
        command
            .query_async::<()>(&mut self.admin().await)
            .await
            .unwrap();
    }

    pub(crate) fn settings(&self, key_prefix: &str) -> RedisSettings {
        settings_for(&self.url, key_prefix)
    }
}

/// An address that refuses every connection for as long as the returned socket lives: it is bound, so no other
/// process can take its port, and it never listens.
pub(crate) fn refusing() -> (tokio::net::TcpSocket, std::net::SocketAddr) {
    let socket = tokio::net::TcpSocket::new_v4().expect("the test's own socket");
    socket
        .bind("127.0.0.1:0".parse().expect("an address"))
        .expect("the test's own port");
    let address = socket.local_addr().expect("the test's own address");
    (socket, address)
}

/// A relay between a pool and a Redis. Once muted it reads what the connections made so far send and forwards
/// none of it, so the peer is connected and never answers and nothing closes. Connections made after it is pointed
/// at another Redis go there, unmuted.
pub(crate) struct MutableRelay {
    pub(crate) address: std::net::SocketAddr,
    upstream: Arc<Mutex<String>>,
    epoch: Arc<AtomicU64>,
    muted_through: Arc<AtomicU64>,
    subscribes: Arc<HeldSubscribes>,
}

/// The `SUBSCRIBE`s a [`MutableRelay`] holds back: from the connections made after [`MutableRelay::hold_subscribes`]
/// until [`MutableRelay::release_subscribes`], each reported on the channel `hold_subscribes` returned.
struct HeldSubscribes {
    from_epoch: AtomicU64,
    released: Mutex<bool>,
    changed: std::sync::Condvar,
    reports: Mutex<Option<std::sync::mpsc::Sender<()>>>,
}

impl HeldSubscribes {
    fn holds(&self, born: u64, chunk: &[u8]) -> bool {
        born >= self.from_epoch.load(Ordering::SeqCst)
            && chunk.windows(9).any(|window| window == b"SUBSCRIBE")
    }

    /// Reports the held chunk, then waits until the hold is released.
    fn wait(&self) {
        if let Some(reports) = self.reports.lock().unwrap().as_ref() {
            let _reader_gone = reports.send(());
        }
        let mut released = self.released.lock().unwrap();
        while !*released {
            released = self.changed.wait(released).unwrap();
        }
    }
}

impl MutableRelay {
    pub(crate) fn to(redis: &TestRedis) -> Self {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let upstream = Arc::new(Mutex::new(Self::host(redis)));
        let epoch = Arc::new(AtomicU64::new(1));
        let muted_through = Arc::new(AtomicU64::new(0));
        let subscribes = Arc::new(HeldSubscribes {
            from_epoch: AtomicU64::new(u64::MAX),
            released: Mutex::new(true),
            changed: std::sync::Condvar::new(),
            reports: Mutex::new(None),
        });
        let (routes, epochs, mutes, held) = (
            Arc::clone(&upstream),
            Arc::clone(&epoch),
            Arc::clone(&muted_through),
            Arc::clone(&subscribes),
        );
        std::thread::spawn(move || {
            while let Ok((mut client, _)) = listener.accept() {
                let (to, born) = (
                    routes.lock().unwrap().clone(),
                    epochs.load(Ordering::SeqCst),
                );
                let mutes = Arc::clone(&mutes);
                let held = Arc::clone(&held);
                std::thread::spawn(move || {
                    let mut server = std::net::TcpStream::connect(to).unwrap();
                    let mut replies = server.try_clone().unwrap();
                    let mut to_client = client.try_clone().unwrap();
                    std::thread::spawn(move || {
                        let _until_either_side_closes = io::copy(&mut replies, &mut to_client);
                        let _closed_for_the_client = to_client.shutdown(std::net::Shutdown::Both);
                    });
                    let mut chunk = [0_u8; 4096];
                    while let Ok(read) = client.read(&mut chunk) {
                        if read == 0 {
                            break;
                        }
                        if held.holds(born, &chunk[..read]) {
                            held.wait();
                        }
                        if born > mutes.load(Ordering::SeqCst) {
                            server.write_all(&chunk[..read]).unwrap();
                        }
                    }
                });
            }
        });
        Self {
            address,
            upstream,
            epoch,
            muted_through,
            subscribes,
        }
    }

    fn host(redis: &TestRedis) -> String {
        redis.url.trim_start_matches("redis://").to_owned()
    }

    /// Mutes every connection made so far.
    pub(crate) fn mute(&self) {
        self.muted_through
            .store(self.epoch.load(Ordering::SeqCst), Ordering::SeqCst);
    }

    /// Holds back every `SUBSCRIBE` that a connection made from now on sends, until [`Self::release_subscribes`]:
    /// the connection and its handshake go through, so a client can open it, and the `SUBSCRIBE` waits. Each one
    /// held is reported on the returned channel, once it is.
    pub(crate) fn hold_subscribes(&self) -> std::sync::mpsc::Receiver<()> {
        let (report, held) = std::sync::mpsc::channel();
        *self.subscribes.reports.lock().unwrap() = Some(report);
        *self.subscribes.released.lock().unwrap() = false;
        let epoch = self.epoch.fetch_add(1, Ordering::SeqCst) + 1;
        self.subscribes.from_epoch.store(epoch, Ordering::SeqCst);
        held
    }

    /// Lets the `SUBSCRIBE`s held through, and every later one.
    pub(crate) fn release_subscribes(&self) {
        *self.subscribes.released.lock().unwrap() = true;
        self.subscribes.changed.notify_all();
    }

    /// Sends the connections made from now on to `redis`.
    pub(crate) fn point_at(&self, redis: &TestRedis) {
        *self.upstream.lock().unwrap() = Self::host(redis);
        self.epoch.fetch_add(1, Ordering::SeqCst);
    }
}

/// The Backend command timeout every test runs with unless its subject is the timeout: no delay of a machine
/// reaches it, so no command is ever given up on by the clock.
pub(crate) const COMMAND_TIMEOUT: Duration = Duration::from_secs(600);

pub(crate) fn settings_for(url: &str, key_prefix: &str) -> RedisSettings {
    RedisSettings::new(
        RedisTarget::standalone(url).unwrap(),
        KeyPrefix::new(key_prefix).unwrap(),
        NonZeroU32::new(2).unwrap(),
        COMMAND_TIMEOUT,
    )
    .unwrap()
}

/// Collects formatted log output, standing in for the node's log.
#[derive(Clone, Default)]
pub(crate) struct CapturedLog(Arc<Mutex<Vec<u8>>>);

impl CapturedLog {
    pub(crate) fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

impl io::Write for CapturedLog {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .map_err(|_poisoned| io::Error::other("the captured log is poisoned"))?
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) const CREATE: &str = "acme.orders.v1.Orders/Create";

pub(crate) fn create() -> OpId {
    CREATE.parse().unwrap()
}

/// The admission time and the group that the hand-made replies of the decoding tests name for the call of
/// [`CREATE`] they describe.
pub(crate) const MOVED_ADMITTED_AT: i64 = 1_000;
pub(crate) const MOVED_GROUP: &str = "default";

pub(crate) fn moved_group() -> GroupName {
    MOVED_GROUP.parse().unwrap()
}

pub(crate) fn ts(unix_micros: i64) -> Ts {
    Ts::try_from(unix_micros).unwrap()
}

/// A unicast, at-most-once request-response call of `Orders/Create` at revision 3, due at 61 s, with a 5 s
/// dispatch grace and no attempt timers, idempotency key, deduplication or quotas.
pub(crate) fn sample_call() -> NewCall {
    let call_id = CallId::generate();
    NewCall {
        call_id,
        op: create(),
        record: CallRecordInit {
            call_id: call_id.to_string(),
            op_id: CREATE.to_owned(),
            contract: "acme.orders.v1".to_owned(),
            revision: 3,
            exchange_pattern: ExchangePattern::RequestResponse.into(),
            policy: Some(PolicySnapshot {
                dispatch: Dispatch::Unicast.into(),
                delivery: Delivery::AtMostOnce.into(),
                timeout_ms: 60_000,
                ..PolicySnapshot::default()
            }),
            request: b"request".to_vec(),
            forward: b"forward".to_vec(),
            metadata: b"metadata".to_vec(),
            trace: Some(TraceContext {
                traceparent: "traceparent".to_owned(),
                tracestate: String::new(),
                baggage: String::new(),
            }),
            ..CallRecordInit::default()
        },
        forwarded_token: None,
        timeout: Duration::from_secs(60),
        dispatch_grace: Duration::from_secs(5),
        dedup: None,
        quotas: Vec::new(),
        span_id: ostrel_backend::types::SpanId::try_from([1; 8]).unwrap(),
    }
}

/// Environment variables and files that secrets and certificates are read from, counting the reads of each file.
#[derive(Default)]
pub(crate) struct FakeSecrets {
    env: HashMap<String, String>,
    files: HashMap<PathBuf, Vec<u8>>,
    reads: Mutex<HashMap<PathBuf, usize>>,
}

impl FakeSecrets {
    pub(crate) fn with_env(mut self, name: &str, value: &str) -> Self {
        self.env.insert(name.to_owned(), value.to_owned());
        self
    }

    pub(crate) fn with_file(mut self, path: &str, contents: impl Into<Vec<u8>>) -> Self {
        self.files.insert(PathBuf::from(path), contents.into());
        self
    }

    pub(crate) fn reads_of(&self, path: &str) -> usize {
        self.reads
            .lock()
            .unwrap()
            .get(Path::new(path))
            .copied()
            .unwrap_or(0)
    }

    /// Lends a [`SecretSource`] that reads this fake; a file it does not hold is not found.
    pub(crate) fn as_source<R>(&self, use_source: impl FnOnce(&SecretSource<'_>) -> R) -> R {
        use_source(&SecretSource {
            env_var: &|name| self.env.get(name).map(OsString::from),
            read_file: &|path| self.read_file(path),
        })
    }

    fn read_file(&self, path: &Path) -> io::Result<Vec<u8>> {
        *self
            .reads
            .lock()
            .map_err(|_poisoned| io::Error::other("the read counts are poisoned"))?
            .entry(path.to_owned())
            .or_default() += 1;
        self.files
            .get(path)
            .cloned()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    }
}

/// A certificate authority made up for one test.
pub(crate) struct TestPki {
    ca: CertifiedIssuer<'static, KeyPair>,
}

/// A certificate and its private key, both PEM.
pub(crate) struct IssuedCert {
    pub(crate) cert_pem: String,
    pub(crate) key_pem: String,
}

impl TestPki {
    pub(crate) fn new() -> Self {
        let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
        Self {
            ca: CertifiedIssuer::self_signed(params, KeyPair::generate().unwrap()).unwrap(),
        }
    }

    pub(crate) fn ca_pem(&self) -> String {
        self.ca.pem()
    }

    /// A certificate for `names` (host names or IP addresses), signed by this authority.
    pub(crate) fn issue(&self, names: &[&str]) -> IssuedCert {
        let names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
        let key = KeyPair::generate().unwrap();
        let cert = CertificateParams::new(names)
            .unwrap()
            .signed_by(&key, &self.ca)
            .unwrap();
        IssuedCert {
            cert_pem: cert.pem(),
            key_pem: key.serialize_pem(),
        }
    }
}

/// Tracing caches whether a callsite is enabled from the first thread that reaches it, and with one logger
/// alive that is the logger of that thread alone: a thread of another test that has none would cache
/// "disabled" for every test of the process. A logger every thread has, which writes nothing, keeps every
/// callsite enabled, so that the logger a test sets for its own thread sees what it should.
fn enable_every_callsite_for_every_thread() {
    static INSTALLED: std::sync::Once = std::sync::Once::new();
    INSTALLED.call_once(|| {
        tracing::subscriber::set_global_default(tracing_subscriber::registry())
            .expect("no other logger is the default of the process");
    });
}

/// Makes `subscriber` the logger of the current thread until the guard is dropped.
pub(crate) fn set_logger(
    subscriber: impl tracing::Subscriber + Send + Sync + 'static,
) -> tracing::subscriber::DefaultGuard {
    enable_every_callsite_for_every_thread();
    tracing::subscriber::set_default(subscriber)
}

#[cfg(test)]
#[path = "test_support_test.rs"]
mod test_support_test;

/// A reading of the wall clock, in microseconds, that no step of that clock can falsify: after 2023 and within the
/// times a Backend holds exactly. A test of a reading that must be exact reads an injected clock instead.
pub(crate) fn assert_is_a_wall_clock_reading(micros: i64) {
    const AFTER_2023: i64 = 1_700_000_000_000_000;
    const MAX_BACKEND_TIME_MICROS: i64 = 1 << 53;
    assert!(
        micros > AFTER_2023 && micros <= MAX_BACKEND_TIME_MICROS,
        "{micros} is not a wall clock reading in microseconds"
    );
}
