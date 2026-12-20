//! Validate the operator's server identity before opening a network listener.

use crate::infrastructure::data;
use crate::interfaces::Tls;
use std::io::Read;
use std::path::{Path, PathBuf};
use tokio_rustls::rustls::{
    self, RootCertStore, ServerConfig, client,
    crypto::aws_lc_rs,
    pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime, pem::PemObject},
    server::ParsedCertificate,
};
use zeroize::Zeroizing;

pub(super) struct Files {
    pub host: String,
    pub cert: PathBuf,
    pub key: PathBuf,
    pub ca: PathBuf,
}

#[derive(thiserror::Error)]
pub(crate) enum Error {
    #[error("tls: private file unavailable")]
    File(#[from] std::io::Error),
    #[error("tls: invalid or empty certificate chain or key")]
    Invalid,
    #[error("tls: invalid PEM")]
    Pem(#[from] rustls::pki_types::pem::Error),
    #[error("tls: expected a DNS name or numeric IP")]
    Host(#[from] rustls::pki_types::InvalidDnsNameError),
    #[error("tls: certificate, host or key verification failed")]
    Identity(#[from] rustls::Error),
}

impl std::fmt::Debug for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

impl Files {
    pub fn load(self, root: &Path, projects: Option<&Path>) -> Result<Tls, Error> {
        let read = |path: &Path| -> Result<_, Error> {
            const LIMIT: u64 = 64 * 1024;
            let file = data::private_file(path, root, projects)?;
            let mut bytes = Zeroizing::new(Vec::with_capacity(LIMIT as usize + 1));
            file.take(LIMIT + 1).read_to_end(&mut bytes)?;
            if bytes.len() as u64 > LIMIT {
                return Err(Error::Invalid);
            }
            Ok(bytes)
        };
        let name = ServerName::try_from(self.host.as_str())?;
        let host = match self.host.parse::<std::net::IpAddr>() {
            Ok(ip) if ip.is_unspecified() || ip.is_multicast() => return Err(Error::Invalid),
            Ok(std::net::IpAddr::V6(ip)) => format!("[{ip}]"),
            _ => self.host.to_ascii_lowercase(),
        };
        let chain =
            CertificateDer::pem_slice_iter(&read(&self.cert)?).collect::<Result<Vec<_>, _>>()?;
        let (leaf, intermediates) = chain.split_first().ok_or(Error::Invalid)?;
        let mut roots = RootCertStore::empty();
        for certificate in CertificateDer::pem_slice_iter(&read(&self.ca)?) {
            roots.add(certificate?)?;
        }
        let parsed = ParsedCertificate::try_from(leaf)?;
        let provider = aws_lc_rs::default_provider();
        client::verify_server_cert_signed_by_trust_anchor(
            &parsed,
            &roots,
            intermediates,
            UnixTime::now(),
            provider.signature_verification_algorithms.all,
        )?;
        client::verify_server_name(&parsed, &name)?;
        let key = PrivateKeyDer::from_pem_slice(&read(&self.key)?)?;
        let server = ServerConfig::builder_with_provider(provider.into())
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_no_client_auth()
            .with_single_cert(chain, key)?;
        Ok(Tls {
            host,
            acceptor: std::sync::Arc::new(server).into(),
        })
    }
}
