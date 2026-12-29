//! \file
//! \brief NDEF messages and the TLV area of a Type 2 tag that holds them.
//!        Pure, host-testable.

use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec::Vec;

const CC_MAGIC: u8 = 0xE1;
const CC_MAJOR_VERSION: u8 = 1;
const CC_SIZE_UNIT: usize = 8;

const TLV_NULL: u8 = 0x00;
const TLV_NDEF: u8 = 0x03;
const TLV_TERMINATOR: u8 = 0xFE;
/// First length byte that announces two more, and the largest length then.
const TLV_LONG: u8 = 0xFF;
const TLV_MAX: usize = 0xFFFE;

const FLAG_BEGIN: u8 = 0x80;
const FLAG_END: u8 = 0x40;
const FLAG_CHUNK: u8 = 0x20;
const FLAG_SHORT: u8 = 0x10;
const FLAG_ID: u8 = 0x08;
const TNF_MASK: u8 = 0x07;

const TNF_WELL_KNOWN: u8 = 1;
const TNF_MIME: u8 = 2;
const TNF_ABSOLUTE_URI: u8 = 3;

const TEXT_UTF16: u8 = 0x80;
const TEXT_LANGUAGE_MASK: u8 = 0x3F;

/// Most records a message may have.
const MAX_RECORDS: usize = 32;

/// Prefixes of the URI record, the index is the identifier code.
const URI_PREFIXES: [&str; 36] = [
    "",
    "http://www.",
    "https://www.",
    "http://",
    "https://",
    "tel:",
    "mailto:",
    "ftp://anonymous:anonymous@",
    "ftp://ftp.",
    "ftps://",
    "sftp://",
    "smb://",
    "nfs://",
    "ftp://",
    "dav://",
    "news:",
    "telnet://",
    "imap:",
    "rtsp://",
    "urn:",
    "pop:",
    "sip:",
    "sips:",
    "tftp:",
    "btspp://",
    "btl2cap://",
    "btgoep://",
    "tcpobex://",
    "irdaobex://",
    "file://",
    "urn:epc:id:",
    "urn:epc:tag:",
    "urn:epc:pat:",
    "urn:epc:raw:",
    "urn:epc:",
    "urn:nfc:",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The data ends inside a TLV or record.
    Truncated,
    /// The begin and end flags do not frame one message.
    Framing,
    /// The message has chunked records.
    Chunked,
    TooManyRecords,
    /// The type of a record to write has more than 255 bytes.
    TypeTooLong,
    /// The message does not fit on the tag. Sizes in bytes with the TLV header.
    TooLarge {
        needed: usize,
        capacity: usize,
    },
}

/// The capability container in page 3.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capability {
    /// Bytes of the data area that starts at page 4, as claimed by the tag.
    pub capacity: usize,
    pub writable: bool,
}

impl Capability {
    /// None for a tag that is not formatted for NDEF.
    pub fn parse(page: [u8; 4]) -> Option<Self> {
        let [magic, version, size, access] = page;
        (magic == CC_MAGIC && version >> 4 == CC_MAJOR_VERSION).then(|| Self {
            capacity: usize::from(size) * CC_SIZE_UNIT,
            writable: access & 0x0F == 0,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Record {
    Text {
        language: String,
        text: String,
    },
    Uri(String),
    Mime {
        kind: String,
        data: Vec<u8>,
    },
    Other {
        tnf: u8,
        kind: Vec<u8>,
        data: Vec<u8>,
    },
}

/// A record to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Content<'a> {
    Uri(&'a str),
    /// UTF-8 text in the language `language`, at most 63 bytes of ASCII.
    Text {
        language: &'a str,
        text: &'a str,
    },
    Mime {
        kind: &'a str,
        data: &'a [u8],
    },
}

/// Reads fields from the front of untrusted bytes.
struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], Error> {
        let (head, rest) = self.0.split_at_checked(len).ok_or(Error::Truncated)?;
        self.0 = rest;
        Ok(head)
    }

    fn byte(&mut self) -> Result<u8, Error> {
        Ok(self.take(1)?[0])
    }

    /// Big-endian number of `len` bytes, at most 4.
    fn number(&mut self, len: usize) -> Result<usize, Error> {
        let bytes = self.take(len)?;
        Ok(bytes.iter().fold(0, |n, b| n << 8 | usize::from(*b)))
    }
}

/// First NDEF message in the data area, which starts at page 4. None for an
/// area without one.
/// shortcut: reserved bytes inside a message are not skipped, evaluate the
/// lock and memory control TLVs for tags that have such bytes.
pub fn find_message(area: &[u8]) -> Result<Option<&[u8]>, Error> {
    let mut cursor = Cursor(area);
    while !cursor.0.is_empty() {
        let tag = cursor.byte()?;
        match tag {
            TLV_NULL => continue,
            TLV_TERMINATOR => break,
            _ => {}
        }
        let len = match cursor.byte()? {
            TLV_LONG => cursor.number(2)?,
            short => usize::from(short),
        };
        let value = cursor.take(len)?;
        if tag == TLV_NDEF {
            return Ok(Some(value));
        }
    }
    Ok(None)
}

/// Records of a message. An empty message has none.
pub fn decode(message: &[u8]) -> Result<Vec<Record>, Error> {
    let mut cursor = Cursor(message);
    let mut records = Vec::new();
    while !cursor.0.is_empty() {
        let flags = cursor.byte()?;
        if (flags & FLAG_BEGIN != 0) != records.is_empty() {
            return Err(Error::Framing);
        }
        if flags & FLAG_CHUNK != 0 {
            return Err(Error::Chunked);
        }
        if records.len() == MAX_RECORDS {
            return Err(Error::TooManyRecords);
        }
        let kind_len = cursor.number(1)?;
        let data_len = cursor.number(if flags & FLAG_SHORT != 0 { 1 } else { 4 })?;
        let id_len = cursor.number(usize::from(flags & FLAG_ID != 0))?;
        let kind = cursor.take(kind_len)?;
        cursor.take(id_len)?;
        let data = cursor.take(data_len)?;
        records.push(record(flags & TNF_MASK, kind, data));
        if flags & FLAG_END != 0 {
            return Ok(records);
        }
    }
    if records.is_empty() {
        Ok(records)
    } else {
        Err(Error::Framing)
    }
}

/// Records with a broken payload stay raw.
fn record(tnf: u8, kind: &[u8], data: &[u8]) -> Record {
    let known = match (tnf, kind) {
        (TNF_WELL_KNOWN, b"T") => text(data),
        (TNF_WELL_KNOWN, b"U") => uri(data),
        (TNF_MIME, _) => core::str::from_utf8(kind).ok().map(|kind| Record::Mime {
            kind: kind.to_owned(),
            data: data.to_vec(),
        }),
        (TNF_ABSOLUTE_URI, _) => core::str::from_utf8(kind)
            .ok()
            .map(|uri| Record::Uri(uri.to_owned())),
        _ => None,
    };
    known.unwrap_or_else(|| Record::Other {
        tnf,
        kind: kind.to_vec(),
        data: data.to_vec(),
    })
}

fn text(data: &[u8]) -> Option<Record> {
    let (status, rest) = data.split_first()?;
    let (language, text) = rest.split_at_checked(usize::from(status & TEXT_LANGUAGE_MASK))?;
    let text = if status & TEXT_UTF16 != 0 {
        utf16(text)
    } else {
        String::from_utf8_lossy(text).into_owned()
    };
    Some(Record::Text {
        language: String::from_utf8_lossy(language).into_owned(),
        text,
    })
}

/// Big-endian unless a byte order mark says otherwise.
fn utf16(bytes: &[u8]) -> String {
    let (bytes, decode): (_, fn([u8; 2]) -> u16) = match bytes {
        [0xFF, 0xFE, rest @ ..] => (rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => (rest, u16::from_be_bytes),
        _ => (bytes, u16::from_be_bytes),
    };
    let units = bytes.as_chunks().0.iter().map(|pair| decode(*pair));
    char::decode_utf16(units)
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

fn uri(data: &[u8]) -> Option<Record> {
    let (code, rest) = data.split_first()?;
    let prefix = URI_PREFIXES.get(usize::from(*code))?;
    let mut uri = String::from(*prefix);
    uri.push_str(core::str::from_utf8(rest).ok()?);
    Some(Record::Uri(uri))
}

/// Message with one record for each content.
pub fn encode(contents: &[Content]) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    for (i, content) in contents.iter().enumerate() {
        let (tnf, kind, head, data) = match *content {
            Content::Uri(uri) => {
                let (code, rest) = abbreviate(uri);
                (TNF_WELL_KNOWN, "U", alloc::vec![code], rest.as_bytes())
            }
            Content::Text { language, text } => {
                let mut head = alloc::vec![language.len() as u8 & TEXT_LANGUAGE_MASK];
                head.extend(language.as_bytes());
                (TNF_WELL_KNOWN, "T", head, text.as_bytes())
            }
            Content::Mime { kind, data } => (TNF_MIME, kind, Vec::new(), data),
        };
        let kind_len = u8::try_from(kind.len()).map_err(|_| Error::TypeTooLong)?;
        let data_len = data.len() + head.len();
        let long_len = u32::try_from(data_len).map_err(|_| Error::TooLarge {
            needed: data_len,
            capacity: TLV_MAX,
        })?;
        let short_len = u8::try_from(data_len).ok();

        let mut flags = tnf;
        if i == 0 {
            flags |= FLAG_BEGIN;
        }
        if i + 1 == contents.len() {
            flags |= FLAG_END;
        }
        if short_len.is_some() {
            flags |= FLAG_SHORT;
        }
        out.extend([flags, kind_len]);
        match short_len {
            Some(len) => out.push(len),
            None => out.extend(long_len.to_be_bytes()),
        }
        out.extend(kind.as_bytes());
        out.extend(head);
        out.extend(data);
    }
    Ok(out)
}

/// Identifier code of the longest prefix and the rest of the URI.
fn abbreviate(uri: &str) -> (u8, &str) {
    (0u8..)
        .zip(URI_PREFIXES)
        .filter_map(|(code, prefix)| Some((code, uri.strip_prefix(prefix)?)))
        .min_by_key(|(_, rest)| rest.len())
        .unwrap_or((0, uri))
}

/// The data area with `message`: TLV header, message, and a terminator unless
/// the message fills the area.
pub fn wrap(message: &[u8], capacity: usize) -> Result<Vec<u8>, Error> {
    let len = message.len();
    let header_len = if len < usize::from(TLV_LONG) { 2 } else { 4 };
    let needed = len.saturating_add(header_len);
    if needed > capacity || len > TLV_MAX {
        return Err(Error::TooLarge { needed, capacity });
    }
    let mut out = Vec::with_capacity(needed + 1);
    out.push(TLV_NDEF);
    if header_len == 2 {
        out.push(len as u8);
    } else {
        out.push(TLV_LONG);
        out.extend((len as u16).to_be_bytes());
    }
    out.extend(message);
    if needed < capacity {
        out.push(TLV_TERMINATOR);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    /// Pages 4 and 5 of a new NTAG213.
    const NTAG213_NEW: [u8; 8] = [0x01, 0x03, 0xA0, 0x0C, 0x34, 0x03, 0x00, 0xFE];

    #[test]
    fn capability_of_the_data_sheets() {
        let cc = Capability::parse([0xE1, 0x10, 0x12, 0x00]).unwrap();
        assert_eq!((cc.capacity, cc.writable), (144, true));
        let locked = Capability::parse([0xE1, 0x10, 0x6D, 0x0F]).unwrap();
        assert_eq!((locked.capacity, locked.writable), (872, false));
        assert_eq!(Capability::parse([0; 4]), None);
        assert_eq!(Capability::parse([0xE1, 0x20, 0x12, 0]), None);
    }

    #[test]
    fn new_tags_hold_an_empty_message() {
        let message = find_message(&NTAG213_NEW).unwrap().unwrap();
        assert_eq!(decode(message), Ok(vec![]));
        assert_eq!(find_message(&[0x03, 0x00, 0xFE, 0x00]), Ok(Some(&[][..])));
        assert_eq!(find_message(&[0, 0, 0xFE, 3, 1, 9]), Ok(None));
        assert_eq!(find_message(&[]), Ok(None));
    }

    /// Examples of the NFC Forum URI RTD 1.0.
    #[test]
    fn uri_examples_of_the_specification() {
        let site = b"\xD1\x01\x08U\x01nfc.com";
        let phone = b"\xD1\x01\x0DU\x05+35891234567";
        let video = b"\xD1\x01\x1FU\x00mms://example.com/download.wmv";
        for (bytes, uri) in [
            (&site[..], "http://www.nfc.com"),
            (&phone[..], "tel:+35891234567"),
            (&video[..], "mms://example.com/download.wmv"),
        ] {
            assert_eq!(decode(bytes), Ok(vec![Record::Uri(uri.into())]));
            assert_eq!(encode(&[Content::Uri(uri)]).unwrap(), bytes);
        }
    }

    #[test]
    fn longest_prefix_wins() {
        assert_eq!(abbreviate("https://www.a.b"), (2, "a.b"));
        assert_eq!(abbreviate("urn:epc:id:1"), (0x1E, "1"));
        assert_eq!(abbreviate("urn:nfc:x"), (0x23, "x"));
        assert_eq!(abbreviate("geo:1,2"), (0, "geo:1,2"));
    }

    #[test]
    fn text_in_both_encodings() {
        let text = |s: &str| {
            Ok(vec![Record::Text {
                language: "en".into(),
                text: s.into(),
            }])
        };
        assert_eq!(decode(b"\xD1\x01\x05T\x02enHi"), text("Hi"));
        assert_eq!(decode(b"\xD1\x01\x07T\x82en\0H\0i"), text("Hi"));
        assert_eq!(decode(b"\xD1\x01\x09T\x82en\xFF\xFEH\0i\0"), text("Hi"));
    }

    #[test]
    fn broken_payloads_stay_raw() {
        for message in [
            &b"\xD1\x01\x01T\x3F"[..],
            b"\xD1\x01\x00U",
            b"\xD1\x01\x02U\x24x",
            b"\xD1\x01\x02U\x00\xFF",
        ] {
            let records = decode(message).unwrap();
            assert!(matches!(records[..], [Record::Other { tnf: 1, .. }]));
        }
    }

    #[test]
    fn contact_and_link_survive_a_round_trip() {
        for len in [0, 254, 255, 256, 700] {
            let data = vec![b'x'; len];
            let message = encode(&[
                Content::Uri("https://example.com"),
                Content::Mime {
                    kind: "text/vcard",
                    data: &data,
                },
            ])
            .unwrap();
            let area = wrap(&message, 872).unwrap();
            assert_eq!(area.last(), Some(&TLV_TERMINATOR));
            let records = decode(find_message(&area).unwrap().unwrap()).unwrap();
            let contact = Record::Mime {
                kind: "text/vcard".into(),
                data,
            };
            assert_eq!(
                records,
                [Record::Uri("https://example.com".into()), contact]
            );
        }
    }

    #[test]
    fn length_forms_and_capacity() {
        assert_eq!(wrap(&[7; 254], 872).unwrap()[..2], [3, 254]);
        assert_eq!(wrap(&[7; 255], 872).unwrap()[..4], [3, 255, 0, 255]);
        let full = wrap(&[7; 142], 144).unwrap();
        assert_eq!((full.len(), full[143]), (144, 7));
        assert_eq!(
            wrap(&[7; 143], 144),
            Err(Error::TooLarge {
                needed: 145,
                capacity: 144
            })
        );
        assert!(wrap(&vec![0; TLV_MAX + 1], usize::MAX).is_err());
        let kind = "x".repeat(256);
        let long = Content::Mime {
            kind: &kind,
            data: &[],
        };
        assert_eq!(encode(&[long]), Err(Error::TypeTooLong));
    }

    #[test]
    fn hostile_messages() {
        assert_eq!(find_message(&[3]), Err(Error::Truncated));
        assert_eq!(find_message(&[3, 5, 1]), Err(Error::Truncated));
        assert_eq!(find_message(&[3, 0xFF, 1]), Err(Error::Truncated));
        let huge = [0xC1, 1, 0xFF, 0xFF, 0xFF, 0xFF, b'T'];
        assert_eq!(decode(&huge), Err(Error::Truncated));
        assert_eq!(decode(&[0xF1, 0, 0]), Err(Error::Chunked));
        assert_eq!(decode(&[0x51, 0, 0]), Err(Error::Framing));
        assert_eq!(decode(&[0x90, 0, 0]), Err(Error::Framing));
        let mut many = [0x10, 0, 0].repeat(MAX_RECORDS + 1);
        many[0] = 0x90;
        assert_eq!(decode(&many), Err(Error::TooManyRecords));
    }

    #[test]
    fn random_bytes_never_panic() {
        let mut state = 1u32;
        for len in 0..4000usize {
            let bytes: Vec<u8> = (0..len % 64)
                .map(|_| {
                    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (state >> 24) as u8
                })
                .collect();
            let _ = decode(&bytes);
            let _ = find_message(&bytes).map(|m| m.map(decode));
        }
    }

    #[test]
    fn text_record_reads_back() {
        let text = "Gr\u{fc}\u{df}e";
        let message = encode(&[Content::Text {
            language: "de",
            text,
        }])
        .unwrap();
        assert_eq!(message[..7], [0xD1, 1, 10, b'T', 2, b'd', b'e']);
        assert_eq!(
            decode(&message),
            Ok(alloc::vec![Record::Text {
                language: "de".to_owned(),
                text: text.to_owned(),
            }])
        );
    }
}
