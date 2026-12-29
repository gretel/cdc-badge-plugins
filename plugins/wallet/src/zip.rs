//! \file
//! \brief Reads single files out of a ZIP archive in memory.

use alloc::vec::Vec;
use miniz_oxide::inflate::decompress_to_vec_with_limit;
use rawzip::{CompressionMethod, ZipArchive};

/// Content of the first file whose name `wanted` accepts. `None` when there is
/// none, when it is damaged, encrypted or compressed in an unknown way, or
/// when it holds more than `max` bytes.
pub fn read(archive: &[u8], wanted: impl Fn(&[u8]) -> bool, max: usize) -> Option<Vec<u8>> {
    let archive = ZipArchive::from_slice(archive).ok()?;
    let mut entries = archive.entries();
    while let Some(entry) = entries.next_entry().ok()? {
        if !wanted(entry.file_path().as_ref()) {
            continue;
        }
        let packed = archive.get_entry(entry.wayfinder()).ok()?.data();
        let content = match entry.compression_method() {
            CompressionMethod::STORE if packed.len() <= max => packed.to_vec(),
            CompressionMethod::DEFLATE => decompress_to_vec_with_limit(packed, max).ok()?,
            _ => return None,
        };
        return (rawzip::crc32(&content) == entry.crc32()).then_some(content);
    }
    None
}

/// Archives for the tests of this crate.
#[cfg(test)]
pub mod testing {
    use std::io::Write;
    use std::vec::Vec;

    /// An archive of `(name, content)`, compressed or only stored.
    pub fn archive(files: &[(&str, &[u8])], deflate: bool) -> Vec<u8> {
        let mut out = Vec::new();
        let mut zip = rawzip::ZipArchiveWriter::new(&mut out);
        for (name, content) in files {
            let method = if deflate {
                rawzip::CompressionMethod::DEFLATE
            } else {
                rawzip::CompressionMethod::STORE
            };
            let (mut entry, config) = zip
                .new_file(name)
                .compression_method(method)
                .start()
                .unwrap();
            let packed = if deflate {
                miniz_oxide::deflate::compress_to_vec(content, 6)
            } else {
                content.to_vec()
            };
            entry.write_all(&packed).unwrap();
            let mut writer = config.wrap(std::io::sink());
            writer.write_all(content).unwrap();
            let (_, descriptor) = writer.finish().unwrap();
            entry.finish(descriptor).unwrap();
        }
        zip.finish().unwrap();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::testing::archive;
    use super::*;

    const FILES: [(&str, &[u8]); 2] = [("a.txt", b"first"), ("pass.json", b"{\"a\": 1}")];

    #[test]
    fn stored_and_deflated_files() {
        for deflate in [false, true] {
            let zip = archive(&FILES, deflate);
            let content = read(&zip, |n| n == b"pass.json", 100);
            assert_eq!(content.as_deref(), Some(FILES[1].1), "deflate {deflate}");
            assert_eq!(read(&zip, |n| n == b"none", 100), None);
        }
    }

    #[test]
    fn larger_than_allowed() {
        for deflate in [false, true] {
            let zip = archive(&[("big", &[0; 100_000])], deflate);
            assert_eq!(read(&zip, |_| true, 99_999), None, "deflate {deflate}");
            assert_eq!(
                read(&zip, |_| true, 100_000).map(|c| c.len()),
                Some(100_000)
            );
        }
    }

    #[test]
    fn damaged_archives_give_nothing() {
        for deflate in [false, true] {
            let zip = archive(&FILES, deflate);
            for end in 0..zip.len() {
                assert_eq!(read(&zip[..end], |n| n == b"pass.json", 100), None);
            }
            // Any single flipped byte: the content is right or missing.
            for at in 0..zip.len() {
                let mut bad = zip.clone();
                bad[at] ^= 0x55;
                if let Some(content) = read(&bad, |n| n == b"pass.json", 100) {
                    assert_eq!(content, FILES[1].1, "byte {at}");
                }
            }
        }
    }
}
