//! A named connection trusts one independently supplied public certificate.
//! Store a snapshot, never a path that could be resolved again on each login.

use crate::Error;
use data_encoding::{BASE64, HEXLOWER};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Read};
use std::net::IpAddr;
use std::path::Path;
use std::sync::Arc;
use tokio::net::TcpStream;
use tokio_rustls::rustls::{
    self, ClientConfig, RootCertStore, crypto::aws_lc_rs, pki_types::CertificateDer,
};
use tokio_rustls::{TlsConnector, client::TlsStream};
use x509_cert::{
    Certificate,
    der::Decode,
    ext::pkix::{BasicConstraints, KeyUsage},
};
use zeroize::Zeroizing;

const MAX_PEM: usize = 16 * 1024;

#[derive(Clone, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct Trust {
    der: String,
    fingerprint: String,
    config: Arc<ClientConfig>,
}

impl TryFrom<String> for Trust {
    type Error = Error;

    fn try_from(der: String) -> Result<Self, Error> {
        if der.len() > MAX_PEM {
            return Err(Error::Invalid);
        }
        let bytes = BASE64.decode(der.as_bytes()).map_err(|_| Error::Invalid)?;
        // RootCertStore assumes its caller has already selected CA certificates.
        let certificate = Certificate::from_der(&bytes).map_err(|_| Error::Invalid)?;
        let issuer = certificate.tbs_certificate();
        if !issuer
            .get_extension::<BasicConstraints>()
            .map_err(|_| Error::Invalid)?
            .is_some_and(|(_, constraints)| constraints.ca)
            || issuer
                .get_extension::<KeyUsage>()
                .map_err(|_| Error::Invalid)?
                .is_some_and(|(_, usage)| !usage.key_cert_sign())
        {
            return Err(Error::Invalid);
        }
        let fingerprint = HEXLOWER.encode(&Sha256::digest(&bytes));
        let mut roots = RootCertStore::empty();
        roots.add(CertificateDer::from(bytes)).map_err(tls_error)?;
        let config = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(tls_error)?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(Self {
            der,
            fingerprint,
            config: Arc::new(config),
        })
    }
}

fn tls_error(cause: rustls::Error) -> Error {
    Error::Tls(io::Error::new(io::ErrorKind::InvalidData, cause))
}

impl From<Trust> for String {
    fn from(trust: Trust) -> Self {
        trust.der
    }
}

impl Trust {
    pub(crate) fn read(path: &Path) -> Result<Self, Error> {
        if !fs::symlink_metadata(path)?.is_file() {
            return Err(Error::Invalid);
        }
        let mut pem = Zeroizing::new(String::new());
        fs::File::open(path)?
            .take(MAX_PEM as u64 + 1)
            .read_to_string(&mut pem)?;
        if pem.len() > MAX_PEM {
            return Err(Error::Invalid);
        }
        let body = pem
            .trim()
            .strip_prefix("-----BEGIN CERTIFICATE-----")
            .and_then(|s| s.strip_suffix("-----END CERTIFICATE-----"))
            .ok_or(Error::Invalid)?;
        // A second PEM block (including any private key) is not base64.
        let der = body.split_ascii_whitespace().collect::<String>();
        Self::try_from(der)
    }

    pub(crate) fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    pub(crate) async fn connect(
        &self,
        ip: IpAddr,
        socket: TcpStream,
    ) -> Result<TlsStream<TcpStream>, Error> {
        TlsConnector::from(self.config.clone())
            .connect(ip.into(), socket)
            .await
            .map_err(Error::Tls)
    }
}
