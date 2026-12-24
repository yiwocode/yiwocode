//! Encrypted device pairs for one OS user, pinned endpoint, service and account.
//! Only a per-login lease spans bounded transport requests. Never hold the
//! connection directory lock while awaiting renewal, input or output.

mod drafts;

use crate::{
    Error,
    directory::{Directory, check, create},
    wire::Wire,
};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};
use data_encoding::HEXLOWER;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use yiwocode_protocol::http::{self, Authenticated, RefreshResponse};
use zeroize::Zeroizing;

pub(super) fn temporary() -> bool {
    std::env::var_os("YIWO_EPHEMERAL").is_some_and(|value| value == "1")
}

#[cfg(windows)]
fn private(path: &Path) -> Result<(), Error> {
    use windows_permissions::{
        Sid,
        constants::{SeObjectType, SecurityInformation},
        utilities, wrappers,
    };
    let info = wrappers::GetNamedSecurityInfo(
        path,
        SeObjectType::SE_FILE_OBJECT,
        SecurityInformation::Dacl,
    )?;
    let acl = info.dacl().ok_or(Error::Invalid)?;
    let user = utilities::current_process_sid()?;
    let system = Sid::new([0, 0, 0, 0, 0, 5], &[18])?;
    let admins = Sid::new([0, 0, 0, 0, 0, 5], &[32, 544])?;
    for i in 0..acl.len() {
        let sid = acl
            .get_ace(i)
            .and_then(|ace| ace.sid())
            .ok_or(Error::Invalid)?;
        if ![&*user, &*system, &*admins]
            .iter()
            .any(|trusted| wrappers::EqualSid(sid, trusted))
        {
            return Err(Error::Invalid);
        }
    }
    Ok(())
}

#[cfg(windows)]
fn protected_folder(root: &Path) -> Result<PathBuf, Error> {
    use windows_permissions::{
        constants::{SeObjectType, SecurityInformation},
        utilities, wrappers,
    };
    let path = root.join("credentials");
    match fs::create_dir(&path) {
        Ok(()) => {
            // Restrict the newly created empty folder before the first secret write.
            let sid = utilities::current_process_sid()?;
            let sd = wrappers::ConvertStringSecurityDescriptorToSecurityDescriptor(&format!(
                "D:P(A;OICI;FA;;;{})",
                *sid
            ))?;
            let acl = sd.dacl().ok_or(Error::Invalid)?;
            wrappers::SetNamedSecurityInfo(
                &path,
                SeObjectType::SE_FILE_OBJECT,
                SecurityInformation::Dacl | SecurityInformation::ProtectedDacl,
                None,
                None,
                Some(acl),
                None,
            )?;
        }
        Err(e) if e.kind() == ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e.into()),
    }
    check(&path, true)?;
    private(&path)?;
    Ok(path)
}

fn checked(path: &Path) -> Result<(), Error> {
    check(path, false)?;
    #[cfg(windows)]
    private(path)?;
    Ok(())
}

fn random<const N: usize>() -> Result<Zeroizing<[u8; N]>, Error> {
    let mut data = Zeroizing::new([0; N]);
    getrandom::fill(data.as_mut()).map_err(Error::Random)?;
    Ok(data)
}

pub(super) struct Pair {
    pub access: Zeroizing<String>,
    refresh: Zeroizing<String>,
    expires: i64,
}

pub(super) fn device(raw: &str) -> Result<&str, Error> {
    let (id, token) = raw.split_once('.').ok_or(Error::Protocol)?;
    if id.len() != 32
        || token.len() != 64
        || !id
            .bytes()
            .chain(token.bytes())
            .all(|b| b.is_ascii_hexdigit())
    {
        return Err(Error::Protocol);
    }
    Ok(id)
}

impl Pair {
    pub fn parse(data: Authenticated) -> Result<Self, Error> {
        let Authenticated::Cli {
            device_id,
            access_token,
            refresh_token,
            access_expires_at,
            ..
        } = data
        else {
            return Err(Error::Protocol);
        };
        if device(access_token.as_str())? != device_id.as_str()
            || device(refresh_token.as_str())? != device_id.as_str()
        {
            return Err(Error::Protocol);
        }
        Ok(Self {
            access: access_token.into_inner(),
            refresh: refresh_token.into_inner(),
            expires: OffsetDateTime::parse(access_expires_at.as_str(), &Rfc3339)
                .map_err(|_| Error::Protocol)?
                .unix_timestamp(),
        })
    }
}

pub(super) struct Vault {
    path: PathBuf,
    scope: [u8; 32],
    _lease: File,
}

impl Vault {
    pub async fn open(wire: &Wire) -> Result<Self, Error> {
        Self::open_at(wire, Directory::private_root()?).await
    }

    async fn open_at(wire: &Wire, root: PathBuf) -> Result<Self, Error> {
        #[cfg(windows)]
        let root = protected_folder(&root)?;
        let scope: [u8; 32] = Sha256::digest(format!(
            "yiwo/v1/{}/{}@{}",
            wire.server, wire.user, wire.address
        ))
        .into();
        let path = root.join(format!("login-{}.bin", HEXLOWER.encode(&scope)));
        let lock = path.with_extension("lock");
        let lease = match create(&lock) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                checked(&lock)?;
                File::options().write(true).open(lock)?
            }
            Err(e) => return Err(e.into()),
        };
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            match lease.try_lock() {
                Ok(()) => {
                    return Ok(Self {
                        path,
                        scope,
                        _lease: lease,
                    });
                }
                Err(fs::TryLockError::WouldBlock) if tokio::time::Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(20)).await
                }
                Err(e) => return Err(std::io::Error::from(e).into()),
            }
        }
    }

    fn cipher(&self, new: bool) -> Result<XChaCha20Poly1305, Error> {
        let path = self.path.with_extension("key");
        if new && !path.try_exists()? {
            let mut file = create(&path)?;
            checked(&path)?;
            file.write_all(&*random::<32>()?)?;
            file.sync_all()?;
        }
        checked(&path)?;
        let mut key = Zeroizing::new([0u8; 32]);
        let mut file = File::open(path)?;
        if file.metadata()?.len() != 32 {
            return Err(Error::Invalid);
        }
        file.read_exact(key.as_mut())?;
        Ok(XChaCha20Poly1305::new((&*key).into()))
    }

    pub(super) fn replace_login(&self, pair: &Pair) -> Result<(), Error> {
        self.clear_drafts()?;
        self.save(pair)
    }

    fn save(&self, pair: &Pair) -> Result<(), Error> {
        let raw = Zeroizing::new(format!(
            "{}\n{}\n{}",
            pair.access.as_str(),
            pair.refresh.as_str(),
            pair.expires
        ));
        self.write_record(&self.path, &self.scope, raw.as_bytes(), true)
    }

    fn write_record(&self, path: &Path, aad: &[u8], raw: &[u8], new: bool) -> Result<(), Error> {
        let nonce = *random::<24>()?;
        let encrypted = self
            .cipher(new)?
            .encrypt(&nonce.into(), Payload { msg: raw, aad })
            .map_err(|_| Error::Invalid)?;
        let temp = path.with_extension(HEXLOWER.encode(&*random::<16>()?));
        let mut file = create(&temp)?;
        let result = (|| {
            checked(&temp)?;
            file.write_all(&nonce)?;
            file.write_all(&encrypted)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temp, path)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }

    fn read_record(
        &self,
        path: &Path,
        aad: &[u8],
        limit: u64,
    ) -> Result<Option<Zeroizing<Vec<u8>>>, Error> {
        match checked(path) {
            Err(Error::Io(e)) if e.kind() == ErrorKind::NotFound => return Ok(None),
            result => result?,
        }
        let mut data = Vec::new();
        File::open(path)?.take(limit + 1).read_to_end(&mut data)?;
        if data.len() as u64 > limit {
            return Err(Error::Invalid);
        }
        let (nonce, msg) = data.split_at_checked(24).ok_or(Error::Invalid)?;
        let clear = Zeroizing::new(
            self.cipher(false)?
                .decrypt(
                    &XNonce::try_from(nonce).map_err(|_| Error::Invalid)?,
                    Payload { msg, aad },
                )
                .map_err(|_| Error::Invalid)?,
        );
        Ok(Some(clear))
    }

    fn read(&self) -> Result<Option<Pair>, Error> {
        let Some(clear) = self.read_record(&self.path, &self.scope, 512)? else {
            return Ok(None);
        };
        let raw = std::str::from_utf8(&clear).map_err(|_| Error::Invalid)?;
        let (access, tail) = raw.split_once('\n').ok_or(Error::Invalid)?;
        let (refresh, expires) = tail.split_once('\n').ok_or(Error::Invalid)?;
        if device(access)? != device(refresh)? {
            return Err(Error::Invalid);
        }
        Ok(Some(Pair {
            access: Zeroizing::new(access.to_owned()),
            refresh: Zeroizing::new(refresh.to_owned()),
            expires: expires.parse().map_err(|_| Error::Invalid)?,
        }))
    }

    fn remove_login(&self) -> Result<(), Error> {
        match fs::remove_file(&self.path) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            other => other.map_err(Into::into),
        }
    }

    pub fn clear(&self) -> Result<(), Error> {
        self.remove_login()?;
        self.clear_drafts()
    }

    pub(super) async fn current(
        &self,
        wire: &Wire,
        expected: Option<&str>,
    ) -> Result<Option<Zeroizing<String>>, Error> {
        let Some(pair) = self.read()? else {
            return Ok(None);
        };
        if let Some(bound) = expected
            && device(bound)? != device(&pair.access)?
        {
            return Err(Error::Denied);
        }
        self.validate(wire, pair, false, expected.is_some()).await
    }

    async fn validate(
        &self,
        wire: &Wire,
        pair: Pair,
        logout: bool,
        fast: bool,
    ) -> Result<Option<Zeroizing<String>>, Error> {
        wire.verify_target().await?;
        if fast && pair.expires > OffsetDateTime::now_utc().unix_timestamp() + 5 {
            return Ok(Some(pair.access));
        }
        match wire.direct("auth/target", None, &pair.access, 204).await {
            Ok(_) => return Ok(Some(pair.access)),
            Err(Error::Denied) => (),
            Err(error) => return Err(error),
        }
        // Delete before submission, including on cancellation or an uncertain response.
        if !logout {
            self.remove_login()?;
        }
        let bytes = match wire
            .direct(
                "auth/refresh",
                Some(r#"{"clientKind":"cli"}"#.into()),
                &pair.refresh,
                200,
            )
            .await
        {
            Ok(data) => data,
            Err(Error::Denied) => {
                self.clear_drafts()?;
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let RefreshResponse::Authenticated(result) = http::decode(http::VERSION, &bytes)?;
        let next = Pair::parse(result)?;
        if device(&next.access)? != device(&pair.access)? {
            return Err(Error::Denied);
        }
        if !logout {
            self.save(&next)?;
        }
        wire.direct("auth/target", None, &next.access, 204).await?;
        Ok(Some(next.access))
    }

    pub(super) fn forget_device(&self, expected: &str) -> Result<(), Error> {
        if let Some(pair) = self.read()?
            && device(&pair.access)? == device(expected)?
        {
            self.clear()?;
        }
        Ok(())
    }
}

pub(super) async fn active(wire: &Wire, expected: &str) -> Result<Zeroizing<String>, Error> {
    Vault::open(wire)
        .await?
        .current(wire, Some(expected))
        .await?
        .ok_or(Error::Denied)
}

/// Complete single-use renewal before entering a cancellable UI read.
pub(super) async fn for_read(wire: &Wire, token: &str) -> Result<(Wire, Zeroizing<String>), Error> {
    let mut reader = wire.clone();
    reader.managed = false;
    if !wire.managed {
        return Ok((reader, Zeroizing::new(token.to_owned())));
    }
    let store = Vault::open(wire).await?;
    let pair = store.read()?.ok_or(Error::Denied)?;
    if device(&pair.access)? != device(token)? {
        return Err(Error::Denied);
    }
    let access = store
        .validate(wire, pair, false, false)
        .await?
        .ok_or(Error::Denied)?;
    Ok((reader, access))
}

pub(super) async fn sign_out(wire: &Wire, expected: Option<&str>) -> Result<(), Error> {
    let vault = Vault::open(wire).await?;
    let pair = vault.read();
    if let Some(bound) = expected
        && let Some(pair) = pair.as_ref().map_err(|_| Error::Vault)?
        && device(&pair.access)? != device(bound)?
    {
        return Err(Error::Denied);
    }
    // Explicit logout commits locally before making any remote request.
    vault.clear()?;
    let remote = async {
        if let Some(pair) = pair?
            && let Some(access) = vault.validate(wire, pair, true, false).await?
        {
            wire.direct("auth/logout", Some(String::new()), &access, 204)
                .await?;
        }
        Ok(())
    }
    .await;
    remote.map_err(|e| Error::LocalLogout(Box::new(e)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Target;
    #[tokio::test(flavor = "current_thread")]
    async fn protected_device_roundtrip_and_scope() -> Result<(), Error> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .ok_or(Error::Invalid)?
            .join("build")
            .join("tmp")
            .join(format!("terminal-vault-{}", std::process::id()));
        fs::create_dir_all(&root)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&root, fs::Permissions::from_mode(0o700))?;
        }
        let target = Target::new("home", "http://127.0.0.1:8111", &"a".repeat(32), "admin")?;
        let wire = Wire::new(&target);
        let pair = Pair {
            access: Zeroizing::new(format!("{}.{}", "a".repeat(32), "b".repeat(64))),
            refresh: Zeroizing::new(format!("{}.{}", "a".repeat(32), "c".repeat(64))),
            expires: 1900,
        };
        check(&root, true)
            .inspect_err(|_| eprintln!("Fixture directory ownership check failed"))?;
        #[cfg(windows)]
        {
            let folder = protected_folder(&root).inspect_err(|_| {
                let path = root.join("credentials");
                if check(&path, true).is_err() {
                    eprintln!("Protected directory ownership check failed");
                } else if private(&path).is_err() {
                    eprintln!("Protected directory ACL check failed");
                }
            })?;
            let probe = folder.join("probe");
            drop(create(&probe)?);
            check(&probe, false).inspect_err(|_| eprintln!("New file ownership check failed"))?;
            private(&probe).inspect_err(|_| eprintln!("Inherited ACL check failed"))?;
            fs::remove_file(probe)?;
        }
        let store = Vault::open_at(&wire, root.clone())
            .await
            .inspect_err(|_| eprintln!("Protected folder creation failed"))?;
        store
            .save(&pair)
            .inspect_err(|_| eprintln!("Protected save failed"))?;
        let work = b"pending native draft";
        store.save_drafts(&pair.access, work)?;
        let path = store.path.with_extension("drafts");
        assert!(!fs::read(&path)?.windows(work.len()).any(|v| v == work));
        let other = format!("{}.{}", "f".repeat(32), "d".repeat(64));
        assert!(matches!(store.take_drafts(&other), Err(Error::Denied)));
        assert!(matches!(
            store.save_drafts(&pair.access, b"second"),
            Err(Error::Conflict)
        ));
        assert_eq!(store.take_drafts(&pair.access)?.unwrap().as_slice(), work);
        assert!(store.take_drafts(&pair.access)?.is_none());
        store.save_drafts(&pair.access, work)?;
        store.save(&pair)?;
        assert!(path.exists());
        store.replace_login(&pair)?;
        assert!(!path.exists());
        store.save_drafts(&pair.access, work)?;
        let ciphertext = fs::read(&store.path)?;
        assert!(
            !ciphertext
                .windows(32)
                .any(|v| v == &pair.access.as_bytes()[..32])
        );
        drop(store);
        let mut store = Vault::open_at(&wire, root.clone())
            .await
            .inspect_err(|_| eprintln!("Reopening the protected folder failed"))?;
        let read = store
            .read()
            .inspect_err(|_| eprintln!("Reading the protected record failed"))?
            .ok_or(Error::Invalid)?;
        assert!(read.refresh == pair.refresh && read.access == pair.access);
        store.scope[0] ^= 1;
        assert!(store.read().is_err());
        store.clear()?;
        assert!(!path.exists());
        assert!(store.read()?.is_none());
        drop(store);
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
