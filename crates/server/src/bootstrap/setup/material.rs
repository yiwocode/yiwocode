//! Create a private sibling directory once. Never replace existing factor or TLS keys.
use super::{StartupError, StartupResult};
use data_encoding::BASE64;
use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, DnType, IsCa, KeyPair, KeyUsagePurpose,
};
use std::{
    fs,
    io::{self, Write},
    net::SocketAddr,
    path::Path,
};
use zeroize::Zeroizing;

pub(super) fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

fn directory(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    #[cfg(windows)]
    {
        use windows_permissions::{
            constants::{SeObjectType, SecurityInformation},
            utilities, wrappers,
        };
        let user = utilities::current_process_sid()?;
        let sd = wrappers::ConvertStringSecurityDescriptorToSecurityDescriptor(&format!(
            "D:P(A;OICI;FA;;;{})",
            &*user
        ))?;
        let acl = sd.dacl().ok_or(io::ErrorKind::PermissionDenied)?;
        wrappers::SetNamedSecurityInfo(
            path,
            SeObjectType::SE_FILE_OBJECT,
            SecurityInformation::Dacl | SecurityInformation::ProtectedDacl,
            None,
            None,
            Some(acl),
            None,
        )?;
    }
    Ok(())
}

// Reuse the workspace encoder. Each 48-byte chunk yields one 64-column PEM line.
fn pem(label: &str, der: &[u8]) -> Zeroizing<String> {
    let mut text = Zeroizing::new(String::with_capacity(128 + 2 * der.len()));
    text.push_str(&format!("-----BEGIN {label}-----\n"));
    for chunk in der.chunks(48) {
        BASE64.encode_append(chunk, &mut text);
        text.push('\n');
    }
    text.push_str(&format!("-----END {label}-----\n"));
    text
}

pub(super) fn create(
    path: &Path,
    address: SocketAddr,
    server: &str,
    secure: bool,
) -> StartupResult<()> {
    directory(path).map_err(StartupError::Wizard)?;
    let save =
        |name: &str, value: &[u8]| write(&path.join(name), value).map_err(StartupError::Wizard);
    let mut factor = Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut *factor).map_err(|e| StartupError::Wizard(io::Error::other(e)))?;
    save("factor.key", &*factor)?;
    if !secure {
        return Ok(());
    }
    let now = time::OffsetDateTime::now_utc();
    let mut ca = CertificateParams::default();
    ca.not_before = now - time::Duration::minutes(5);
    ca.not_after = now + time::Duration::days(365);
    ca.distinguished_name
        .push(DnType::CommonName, format!("YiwoCode {server}"));
    ca.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    ca.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    let issuer = CertifiedIssuer::self_signed(ca, KeyPair::generate()?)?;
    let key = KeyPair::generate()?;
    let mut params = CertificateParams::new(vec![address.ip().to_string()])?;
    params.not_before = now - time::Duration::minutes(5);
    params.not_after = now + time::Duration::days(364);
    params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    let cert = params.signed_by(&key, &issuer)?;
    save(
        "server.key",
        pem("PRIVATE KEY", key.serialized_der()).as_bytes(),
    )?;
    save("server.pem", pem("CERTIFICATE", cert.der()).as_bytes())?;
    save("ca.pem", pem("CERTIFICATE", issuer.der()).as_bytes())?;
    let public = serde_json::json!({"address":address, "name":"remote","account":"admin",
        "serverId":server, "tls":BASE64.encode(issuer.der())});
    save("connect.json", public.to_string().as_bytes())
}
