//! A text checkpoint uses the login lease but a separate authenticated
//! record. A replacement login must never inherit its predecessor's drafts.
use super::{Error, ErrorKind, Vault, Zeroizing, device, fs};

const LIMIT: u64 = 2 * 1024 * 1024;

impl Vault {
    fn draft_scope(&self, token: &str) -> Result<Vec<u8>, Error> {
        let pair = self.read()?.ok_or(Error::Denied)?;
        let id = device(token)?;
        if device(&pair.access)? != id {
            return Err(Error::Denied);
        }
        Ok([b"yiwo/drafts/1/".as_slice(), &self.scope, id.as_bytes()].concat())
    }

    pub(crate) fn take_drafts(&self, token: &str) -> Result<Option<Zeroizing<Vec<u8>>>, Error> {
        let scope = self.draft_scope(token)?;
        let path = self.path.with_extension("drafts");
        let result = self.read_record(&path, &scope, LIMIT);
        // Consume once before editing, including when the device has changed.
        if matches!(result, Ok(Some(_)) | Err(Error::Invalid)) {
            self.clear_drafts()?;
        }
        result
    }

    pub(crate) fn save_drafts(&self, token: &str, raw: &[u8]) -> Result<(), Error> {
        let scope = self.draft_scope(token)?;
        let path = self.path.with_extension("drafts");
        // Other terminal processes may have disconnected since we started.
        if path.try_exists()? || raw.len() as u64 + 40 > LIMIT {
            return Err(Error::Conflict);
        }
        self.write_record(&path, &scope, raw, false)
    }

    pub(super) fn clear_drafts(&self) -> Result<(), Error> {
        match fs::remove_file(self.path.with_extension("drafts")) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            result => result.map_err(Into::into),
        }
    }
}
