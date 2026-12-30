//! Validate the operator's server identity before opening a network listener.

use crate::infrastructure::data;
use crate::interfaces::{Tls, TlsBindings};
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
    pub proxy: Option<(crate::interfaces::Proxy, PathBuf)>,
    pub host: String,
    pub extra: Option<(std::net::SocketAddr, String)>,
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
    #[error("proxy: require a dedicated client CA")]
    ProxyTrust,
    #[error("proxy: invalid client trust settings")]
    Verifier(#[from] rustls::server::VerifierBuilderError),
}

impl std::fmt::Debug for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

impl Files {
    pub fn load(self, root: &Path, projects: Option<&Path>) -> Result<TlsBindings, Error> {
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
        let chain =
            CertificateDer::pem_slice_iter(&read(&self.cert)?).collect::<Result<Vec<_>, _>>()?;
        let (leaf, intermediates) = chain.split_first().ok_or(Error::Invalid)?;
        let authorities = |path: &Path| -> Result<RootCertStore, Error> {
            let mut roots = RootCertStore::empty();
            for certificate in CertificateDer::pem_slice_iter(&read(path)?) {
                roots.add(certificate?)?;
            }
            Ok(roots)
        };
        let roots = authorities(&self.ca)?;
        let parsed = ParsedCertificate::try_from(leaf)?;
        let provider = aws_lc_rs::default_provider();
        client::verify_server_cert_signed_by_trust_anchor(
            &parsed,
            &roots,
            intermediates,
            UnixTime::now(),
            provider.signature_verification_algorithms.all,
        )?;
        let verify_host = |host: &str| -> Result<String, Error> {
            let name = ServerName::try_from(host)?;
            client::verify_server_name(&parsed, &name)?;
            match host.parse::<std::net::IpAddr>() {
                Ok(ip) if ip.is_unspecified() || ip.is_multicast() => Err(Error::Invalid),
                Ok(std::net::IpAddr::V6(ip)) => Ok(format!("[{ip}]")),
                _ => Ok(host.to_ascii_lowercase()),
            }
        };
        let host = verify_host(&self.host)?;
        let extra = match self.extra {
            Some((address, name)) => Some((address, verify_host(&name)?)),
            None => None,
        };
        let key = PrivateKeyDer::from_pem_slice(&read(&self.key)?)?;
        let provider = std::sync::Arc::new(provider);
        let builder = ServerConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(&[&rustls::version::TLS13])?;
        let (builder, proxy) = match self.proxy {
            Some((proxy, path)) => {
                // Trust only a dedicated proxy issuer, never the external server CA.
                let issuers = authorities(&path)?;
                if issuers.roots.iter().any(|client| {
                    roots.roots.iter().any(|server| {
                        client.subject_public_key_info == server.subject_public_key_info
                    })
                }) {
                    return Err(Error::ProxyTrust);
                }
                let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
                    issuers.into(),
                    provider,
                )
                .build()?;
                (builder.with_client_cert_verifier(verifier), Some(proxy))
            }
            None => (builder.with_no_client_auth(), None),
        };
        let mut server = builder.with_single_cert(chain, key)?;
        if proxy.is_some() {
            // Require fresh proxy authentication on every upstream connection.
            server.send_tls13_tickets = 0;
        }
        let acceptor = tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(server));
        let extra = extra.map(|(address, host)| {
            (
                address,
                Tls {
                    proxy: None,
                    host,
                    acceptor: acceptor.clone(),
                },
            )
        });
        Ok(TlsBindings {
            primary: Tls {
                proxy,
                host,
                acceptor,
            },
            extra,
        })
    }
}
