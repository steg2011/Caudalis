use std::path::PathBuf;
use std::sync::Arc;

use rustls::pki_types::pem::{Error as PemError, PemObject};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::version::TLS13;
use rustls::{ClientConfig, RootCertStore, ServerConfig};

use crate::{BadSettings, Line, certificate};

/// The files that say who a program is and whom it trusts (spec 010). They are read again for
/// each connection, so that they can be replaced while the program runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tls {
    /// The certificates of every authority that this program trusts. It trusts no others.
    pub authorities: PathBuf,
    /// Its certificate, with those between it and the authority, if any.
    pub certificate: PathBuf,
    /// The key of the certificate.
    pub key: PathBuf,
}

/// The files cannot be used.
#[derive(Debug, thiserror::Error)]
pub enum TlsError {
    /// A file cannot be read, or has nothing that belongs there.
    #[error("{0}: {1}")]
    File(PathBuf, PemError),
    /// There is no authority in the file.
    #[error("{0}: no certificate in it")]
    Empty(PathBuf),
    /// The key does not fit the certificate, or neither can be used.
    #[error(transparent)]
    Tls(#[from] rustls::Error),
}

// Deprecated only because it has no key exchange that a quantum computer cannot break (spec 010,
// A12).
#[allow(deprecated)]
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    use rustls::crypto::ring::{default_provider, kx_group};
    let mut provider = default_provider();
    // The first is what a client offers, and a server takes it. By default that is the slowest, which
    // costs a bus server nearly twice the time for each connection (spec 018).
    provider.kx_groups = vec![kx_group::X25519, kx_group::SECP256R1, kx_group::SECP384R1];
    Arc::new(provider)
}

impl Tls {
    /// Reads `tls AUTHORITIES CERTIFICATE KEY`.
    pub fn from_line(line: &Line) -> Result<Self, BadSettings> {
        let [authorities, certificate, key] = line.exactly()?;
        Ok(Self {
            authorities: authorities.into(),
            certificate: certificate.into(),
            key: key.into(),
        })
    }

    /// Reads `CAUDALIS_TLS_AUTHORITIES`, `CAUDALIS_TLS_CERTIFICATE` and `CAUDALIS_TLS_KEY`, for
    /// programs without a configuration file. All of them, or `CAUDALIS_NO_TLS=1` alone, which
    /// says that the program does without.
    pub fn from_environment() -> Result<Option<Self>, String> {
        Self::from_variables(|name| std::env::var_os(name).map(PathBuf::from))
    }

    fn from_variables(read: impl Fn(&str) -> Option<PathBuf>) -> Result<Option<Self>, String> {
        let names = ["AUTHORITIES", "CERTIFICATE", "KEY"].map(|n| format!("CAUDALIS_TLS_{n}"));
        let without = read("CAUDALIS_NO_TLS").is_some_and(|value| value.as_os_str() == "1");
        match names.each_ref().map(|name| read(name)) {
            [Some(authorities), Some(certificate), Some(key)] if !without => Ok(Some(Self {
                authorities,
                certificate,
                key,
            })),
            [None, None, None] if without => Ok(None),
            _ => Err(format!(
                "either {} or only CAUDALIS_NO_TLS=1 must be set",
                names.join(", ")
            )),
        }
    }

    /// For a connection that this program opens. Both sides prove who they are.
    pub fn client(&self) -> Result<ClientConfig, TlsError> {
        let config = ClientConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&TLS13])?
            .with_root_certificates(roots(&self.authorities)?)
            .with_client_auth_cert(certificates(&self.certificate)?, key(&self.key)?)?;
        Ok(config)
    }

    /// The contents of the files, to see whether they have changed.
    pub fn read(&self) -> Result<Pem, TlsError> {
        let read = |file: &PathBuf| {
            std::fs::read(file).map_err(|error| TlsError::File(file.clone(), PemError::Io(error)))
        };
        Ok(Pem {
            authorities: read(&self.authorities)?,
            certificate: read(&self.certificate)?,
            key: read(&self.key)?,
        })
    }
}

/// The contents of the files of a [`Tls`].
#[derive(Clone, PartialEq, Eq)]
pub struct Pem {
    /// The certificates of the authorities.
    pub authorities: Vec<u8>,
    /// The certificate.
    pub certificate: Vec<u8>,
    /// The key.
    pub key: Vec<u8>,
}

fn roots(file: &PathBuf) -> Result<RootCertStore, TlsError> {
    let mut roots = RootCertStore::empty();
    for certificate in certificates(file)? {
        roots.add(certificate)?;
    }
    Ok(roots)
}

/// For a connection to a server that asks for no certificate, such as an operator's to the API.
/// The server must have one of these authorities.
pub fn client_trusting(authorities: &PathBuf) -> Result<ClientConfig, TlsError> {
    let config = ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&TLS13])?
        .with_root_certificates(roots(authorities)?)
        .with_no_client_auth();
    Ok(config)
}

/// For connections that anybody may open to this program.
pub fn server_with(certificate: &PathBuf, key_file: &PathBuf) -> Result<ServerConfig, TlsError> {
    let config = ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&TLS13])?
        .with_no_client_auth()
        .with_single_cert(certificates(certificate)?, key(key_file)?)?;
    Ok(config)
}

/// The certificates in a file. There must be one.
fn certificates(file: &PathBuf) -> Result<Vec<CertificateDer<'static>>, TlsError> {
    let wrong = |error| TlsError::File(file.clone(), error);
    let all = CertificateDer::pem_file_iter(file).map_err(wrong)?;
    let all: Vec<_> = all.collect::<Result<_, _>>().map_err(wrong)?;
    if all.is_empty() {
        return Err(TlsError::Empty(file.clone()));
    }
    Ok(all)
}

/// When the first certificate in a file expires that has to be valid, in milliseconds since 1970.
/// That is its own, or one between it and the authority.
pub fn expires_at(file: &PathBuf) -> Result<u64, TlsError> {
    let all = certificates(file)?;
    let first = all.iter().map(certificate::expires).min().flatten();
    first.ok_or_else(|| TlsError::Tls(rustls::CertificateError::BadEncoding.into()))
}

fn key(file: &PathBuf) -> Result<PrivateKeyDer<'static>, TlsError> {
    PrivateKeyDer::from_pem_file(file).map_err(|error| TlsError::File(file.clone(), error))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// Spec 018, AC6.
    #[test]
    fn the_cheapest_key_exchange_comes_first() {
        let first = provider().kx_groups[0].name();
        assert_eq!(first, rustls::NamedGroup::X25519);
    }

    #[test]
    fn the_variables_belong_together() {
        let read = |present: &[&'static str]| {
            let present = present.to_vec();
            Tls::from_variables(move |name| present.contains(&name).then(|| name.into()))
        };
        let without = |name: &str| (name == "CAUDALIS_NO_TLS").then(|| "1".into());
        assert_eq!(Tls::from_variables(without), Ok(None));
        let (ca, certificate, key) = (
            "CAUDALIS_TLS_AUTHORITIES",
            "CAUDALIS_TLS_CERTIFICATE",
            "CAUDALIS_TLS_KEY",
        );
        let all = read(&[ca, certificate, key]).unwrap().unwrap();
        assert_eq!(all.authorities, PathBuf::from(ca));
        assert_eq!(
            (all.certificate, all.key),
            (certificate.into(), PathBuf::from(key))
        );
        // Going on without TLS when a name is misspelt would tell nobody.
        assert!(read(&[]).is_err());
        assert!(read(&[ca]).is_err());
        let both = |name: &str| Some(if name == "CAUDALIS_NO_TLS" { "1" } else { name }.into());
        assert!(Tls::from_variables(both).is_err());
        assert!(read(&[ca, key]).is_err());
    }
}
