pub(crate) mod scripted_control;
pub(crate) mod with_capabilities;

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

#[derive(Clone, Default)]
pub(crate) struct Logs(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Logs {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl tracing_subscriber::fmt::MakeWriter<'_> for Logs {
    type Writer = Self;

    fn make_writer(&self) -> Self {
        self.clone()
    }
}

impl Logs {
    pub(crate) fn text(&self) -> String {
        String::from_utf8_lossy(
            &self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
        .into_owned()
    }
}

pub(crate) fn logging() -> (Logs, tracing::subscriber::DefaultGuard) {
    let logs = Logs::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .finish();
    (logs, set_logger(subscriber))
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

/// Runs `run` with `subscriber` as the logger of the current thread.
pub(crate) fn with_logger<T>(
    subscriber: impl tracing::Subscriber + Send + Sync + 'static,
    run: impl FnOnce() -> T,
) -> T {
    enable_every_callsite_for_every_thread();
    tracing::subscriber::with_default(subscriber, run)
}

#[cfg(test)]
#[path = "test_support_test.rs"]
mod test_support_test;

/// A certificate and the private key it belongs to, for a host name, made for one test.
pub(crate) struct Issued {
    pub(crate) cert_pem: String,
    pub(crate) key_pem: String,
}

pub(crate) fn issued(name: &str) -> Issued {
    let issued = rcgen::generate_simple_self_signed(vec![name.to_owned()])
        .expect("a certificate for the test's own authority");
    Issued {
        cert_pem: issued.cert.pem(),
        key_pem: issued.signing_key.serialize_pem(),
    }
}

/// The `tls` of a Listener, whose files are written into `dir`.
pub(crate) fn listener_tls(dir: &std::path::Path, issued: &Issued) -> ostrel_config::ListenerTls {
    let cert_file = dir.join("cert.pem");
    let key_file = dir.join("key.pem");
    std::fs::write(&cert_file, &issued.cert_pem).expect("the test writes its own file");
    std::fs::write(&key_file, &issued.key_pem).expect("the test writes its own file");
    ostrel_config::ListenerTls {
        cert_file,
        key_file,
    }
}
