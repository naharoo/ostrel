//! The secrets and certificates the crate's unit tests configure the adapter with.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ostrel_config::SecretSource;
use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair, KeyUsagePurpose};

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
