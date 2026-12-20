//! An attachment is opaque, untrusted content. Its name is a display
//! label only. No part of the request is used as a filesystem path.
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

pub(crate) const MAX_BYTES: usize = 256 * 1024;
pub(crate) const PAGE: usize = 8192;

#[derive(PartialEq, Eq)]
pub(crate) struct Object {
    name: String,
    media: String,
    sha256: [u8; 32],
    content: Zeroizing<Vec<u8>>,
}

impl Object {
    pub(crate) fn project(name: String, content: Zeroizing<Vec<u8>>) -> Option<Self> {
        let media = if content.starts_with(b"\x89PNG\r\n\x1a\n")
            || name.to_ascii_lowercase().ends_with(".png")
        {
            "image/png"
        } else if std::str::from_utf8(&content).is_ok() && !content.contains(&0) {
            "text/plain"
        } else {
            "application/octet-stream"
        };
        let digest = Sha256::digest(&content).into();
        Self::checked(name, media.into(), content, digest)
    }
    pub(crate) fn checked(
        name: String,
        media: String,
        content: Zeroizing<Vec<u8>>,
        digest: [u8; 32],
    ) -> Option<Self> {
        if content.len() > MAX_BYTES
            || name.is_empty()
            || name.len() > 200
            || name.trim() != name
            || name.ends_with('.')
            || name.contains(['/', '\\', ':'])
            || name.chars().any(|c| {
                c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
            || !match media.as_str() {
                "text/plain" => std::str::from_utf8(&content).is_ok() && !content.contains(&0),
                "image/png" => png_container(&content),
                "application/octet-stream" => true,
                _ => false,
            }
            || <[u8; 32]>::from(Sha256::digest(&content)) != digest
        {
            return None;
        }
        Some(Self {
            name,
            media,
            sha256: digest,
            content,
        })
    }
    pub(crate) fn name(&self) -> &str {
        &self.name
    }
    pub(crate) fn media(&self) -> &str {
        &self.media
    }
    pub(crate) fn digest(&self) -> &[u8; 32] {
        &self.sha256
    }
    pub(crate) fn content(&self) -> &[u8] {
        &self.content
    }
    pub(crate) fn page(&self, offset: usize) -> Option<&[u8]> {
        if offset != 0 && (offset >= self.content.len() || !offset.is_multiple_of(PAGE)) {
            return None;
        }
        self.content
            .get(offset..self.content.len().min(offset + PAGE))
    }
}

// Check container framing and dimensions without decompressing or
// rendering untrusted pixels. Decoders must still validate pixel data.
fn png_container(bytes: &[u8]) -> bool {
    let Some(mut chunks) = bytes.strip_prefix(b"\x89PNG\r\n\x1a\n") else {
        return false;
    };
    const CHECK: crc::Crc<u32> = crc::Crc::<u32>::new(&crc::CRC_32_ISO_HDLC);
    let mut first = true;
    let mut data = false;
    while let [a, b, c, d, rest @ ..] = chunks {
        let size = u32::from_be_bytes([*a, *b, *c, *d]) as usize;
        if rest.len() < 8 || size > rest.len() - 8 {
            return false;
        }
        let (chunk, next) = rest.split_at(size + 8);
        let (tagged, checksum) = chunk.split_at(size + 4);
        if CHECK.checksum(tagged).to_be_bytes() != checksum {
            return false;
        }
        match &chunk[..4] {
            b"IHDR" if first && size == 13 => {
                let dimension =
                    |i| u32::from_be_bytes([chunk[i], chunk[i + 1], chunk[i + 2], chunk[i + 3]]);
                if !(1..=8192).contains(&dimension(4))
                    || !(1..=8192).contains(&dimension(8))
                    || !matches!(
                        (chunk[12], chunk[13]),
                        (1 | 2 | 4 | 8 | 16, 0) | (8 | 16, 2 | 4 | 6) | (1 | 2 | 4 | 8, 3)
                    )
                    || chunk[14] != 0
                    || chunk[15] != 0
                    || chunk[16] > 1
                {
                    return false;
                }
            }
            b"IHDR" => return false,
            _ if first => return false,
            b"IDAT" => data |= size > 0,
            b"IEND" => return data && size == 0 && next.is_empty(),
            _ => {}
        }
        first = false;
        chunks = next;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checked(name: &str, media: &str, content: &[u8]) -> Option<Object> {
        Object::checked(
            name.into(),
            media.into(),
            Zeroizing::new(content.to_vec()),
            Sha256::digest(content).into(),
        )
    }

    #[test]
    fn reject_ambiguous_labels_and_mismatched_types() {
        for name in [
            "",
            ".",
            "..",
            "/absolute",
            "C:relative",
            "a\\b",
            "name.",
            "name ",
            "a\u{202e}b",
            "\x1b",
        ] {
            assert!(checked(name, "text/plain", b"text").is_none());
        }
        for value in [b"\xff".as_slice(), b"\x00"] {
            assert!(checked("file", "text/plain", value).is_none());
            assert!(checked("file", "application/octet-stream", value).is_some());
        }
        assert!(checked("bad.png", "image/png", b"\x89PNG\r\n\x1a\n\xff\xff\xff\xff").is_none());
    }

    #[test]
    fn page_offsets_are_bounded_and_aligned() {
        let object = checked("empty", "text/plain", b"").unwrap();
        assert_eq!(object.page(0), Some(b"".as_slice()));
        assert_eq!(object.page(1), None);
        let object = checked("file", "text/plain", &vec![b'a'; PAGE + 1]).unwrap();
        assert_eq!(object.page(0).unwrap().len(), PAGE);
        assert_eq!(object.page(PAGE), Some(b"a".as_slice()));
        assert_eq!(object.page(1), None);
        assert_eq!(object.page(usize::MAX), None);
    }
}
