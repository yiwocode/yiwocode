//! Match a private, authorized checkpoint without importing peer messages.
//! An anonymous block must be a whole message. Fragmentation requires a
//! stable ID, and the same ID cannot describe two messages.
use super::*;

pub(super) struct Proof {
    messages: Zeroizing<Vec<String>>,
    index: usize,
    offset: usize,
    ids: HashSet<String>,
    partial: Option<String>,
}

impl Acp {
    pub(super) fn restore(&mut self, grant: AcpAccess<'_>, messages: Vec<String>) -> Result<Line> {
        if grant.session.is_none()
            || messages.is_empty()
            || !messages.len().is_multiple_of(2)
            || messages.len() > 128
            || messages.iter().any(String::is_empty)
        {
            return Err(AcpError::Denied);
        }
        let request = self.open(grant)?;
        self.proof = Some(Proof {
            messages: Zeroizing::new(messages),
            index: 0,
            offset: 0,
            ids: HashSet::new(),
            partial: None,
        });
        Ok(request)
    }
}

impl Proof {
    pub(super) fn accept(&mut self, user: bool, message: Option<&Value>, text: &str) -> Result<()> {
        let expected = self.messages.get(self.index).ok_or(AcpError::Protocol)?;
        let key = message.map(id).transpose()?;
        if user != self.index.is_multiple_of(2)
            || text.is_empty()
            || !expected[self.offset..].starts_with(text)
            || (self.offset != 0 && self.partial.as_deref() != key)
        {
            return Err(AcpError::Protocol);
        }
        if self.offset == 0
            && let Some(key) = key
            && !self.ids.insert(key.into())
        {
            return Err(AcpError::Protocol);
        }
        self.offset += text.len();
        if self.offset == expected.len() {
            self.index += 1;
            self.offset = 0;
            self.partial = None;
        } else {
            self.partial = Some(key.ok_or(AcpError::Protocol)?.into());
        }
        Ok(())
    }
    pub(super) fn complete(&self) -> bool {
        self.index == self.messages.len()
    }
}
