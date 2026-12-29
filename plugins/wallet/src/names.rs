//! \file
//! \brief File names of the passes and the names the user gave them.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use serde_json::{Map, Value};

/// File that stores the names, next to the passes.
pub const NAMES_FILE: &str = "names.json";
/// Endings of the files that are passes.
const PASS_ENDINGS: [&str; 2] = [".pkpass", ".json"];
/// Longest file name a plugin can open.
const FILE_NAME_MAX: usize = 64;

/// Names by file.
#[derive(Debug, Default)]
pub struct Names(Vec<(String, String)>);

impl Names {
    pub const fn new() -> Self {
        Self(Vec::new())
    }

    /// Reads the stored names; anything else gives an empty table.
    pub fn parse(json: &[u8]) -> Self {
        let map: Map<String, Value> = serde_json::from_slice(json).unwrap_or_default();
        let name = |(file, name): (String, Value)| Some((file, name.as_str()?.to_string()));
        Self(map.into_iter().filter_map(name).collect())
    }

    pub fn to_json(&self) -> String {
        let entry = |(file, name): &(String, String)| (file.clone(), Value::from(name.as_str()));
        Value::Object(self.0.iter().map(entry).collect()).to_string()
    }

    pub fn get(&self, file: &str) -> Option<&str> {
        let entry = self.0.iter().find(|(f, _)| f == file);
        entry.map(|(_, name)| name.as_str())
    }

    pub fn set(&mut self, file: &str, name: &str) {
        self.remove(file);
        self.0.push((file.to_string(), name.to_string()));
    }

    /// Whether there was a name.
    pub fn remove(&mut self, file: &str) -> bool {
        let before = self.0.len();
        self.0.retain(|(f, _)| f != file);
        self.0.len() < before
    }
}

/// Whether `file` is a pass by its name.
pub fn is_pass(file: &str) -> bool {
    let file = file.to_ascii_lowercase();
    file != NAMES_FILE && PASS_ENDINGS.iter().any(|end| file.ends_with(end))
}

/// Whether the badge lets a plugin open a file of this name.
pub fn can_open(file: &str) -> bool {
    let allowed = |b: u8| b.is_ascii_alphanumeric() || b"._-".contains(&b);
    (1..=FILE_NAME_MAX).contains(&file.len()) && !file.starts_with('.') && file.bytes().all(allowed)
}

/// Free file name for a scanned code next to `files`, and its number.
pub fn scan_file(files: &[String]) -> (String, usize) {
    let mut number = 1;
    loop {
        let file = format!("scan-{number}.json");
        if !files.iter().any(|f| f.eq_ignore_ascii_case(&file)) {
            return (file, number);
        }
        number += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_survive_storing() {
        let mut names = Names::new();
        names.set("a.pkpass", "Caf\u{e9} \"1\"");
        names.set("b.pkpass", "B");
        names.set("a.pkpass", "New");
        assert!(names.remove("b.pkpass"));
        assert!(!names.remove("b.pkpass"));
        let names = Names::parse(names.to_json().as_bytes());
        assert_eq!(names.get("a.pkpass"), Some("New"));
        assert_eq!(names.get("b.pkpass"), None);
    }

    #[test]
    fn damaged_names_are_empty() {
        for json in [&b""[..], b"[1]", b"{\"a\": 1}", b"{\"a\""] {
            assert_eq!(Names::parse(json).get("a"), None);
        }
    }

    #[test]
    fn passes_by_file_name() {
        for file in ["x.pkpass", "X.PKPASS", "scan-1.json", "my pass.pkpass"] {
            assert!(is_pass(file), "{file}");
        }
        for file in [NAMES_FILE, "a.txt", "pkpass", "a.pkpass.part"] {
            assert!(!is_pass(file), "{file}");
        }
    }

    #[test]
    fn file_names_the_badge_opens() {
        assert!(can_open("40C3-A_1.pkpass"));
        assert!(can_open(&"a".repeat(64)));
        for file in ["my pass.pkpass", "f\u{fc}r.pkpass", "a(1).pkpass", "", ".a"] {
            assert!(!can_open(file), "{file}");
        }
        assert!(!can_open(&"a".repeat(65)));
    }

    #[test]
    fn a_scan_takes_the_first_free_number() {
        let files = ["scan-1.json", "SCAN-3.JSON", "x.pkpass"].map(String::from);
        assert_eq!(scan_file(&files), ("scan-2.json".into(), 2));
        assert_eq!(scan_file(&[]), ("scan-1.json".into(), 1));
    }
}
