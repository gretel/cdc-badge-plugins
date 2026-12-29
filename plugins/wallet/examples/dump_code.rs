//! \file
//! \brief Writes codes as the badge shows them, to check them with a reader.
//!
//! Each line of the input is `<qr|aztec|pdf417|code128> <hex data> <width>
//! <height>`; the answer is one line `<width> <height> <hex rows>`, or `-`
//! when the code does not fit.

use std::io::BufRead;
use wallet::code::{fit, Format};

fn main() {
    for line in std::io::stdin().lock().lines() {
        let line = line.expect("input");
        let mut words = line.split(' ');
        let mut word = || words.next().expect("4 words per line");
        let format = match word() {
            "qr" => Format::Qr,
            "aztec" => Format::Aztec,
            "pdf417" => Format::Pdf417,
            "code128" => Format::Code128,
            other => panic!("unknown code type {other}"),
        };
        let hex = word();
        let data: Vec<u8> = (0..hex.len() / 2)
            .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).expect("hex"))
            .collect();
        let (w, h) = (
            word().parse().expect("width"),
            word().parse().expect("height"),
        );
        match fit(format, &data, w, h) {
            Some(b) => {
                let rows: String = b.data.iter().map(|b| format!("{b:02x}")).collect();
                println!("{} {} {}", b.width, b.height, rows);
            }
            None => println!("-"),
        }
    }
}
