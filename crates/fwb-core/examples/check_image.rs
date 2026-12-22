//! Checks that a built firmware file would be accepted by the setup page's update (the C++ firmware's rules):
//! `cargo run -p fwb-core --example check_image -- <file>`

use std::process::ExitCode;

use fwb_core::image::{CHIP_ESP32S3, MarkScanner, SLOT_SIZE, check_head};

fn main() -> ExitCode {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("usage: check_image <file>");
        return ExitCode::from(2);
    };
    let data = match std::fs::read(&path) {
        Ok(data) => data,
        Err(error) => {
            eprintln!("{path}: {error}");
            return ExitCode::from(2);
        }
    };
    let mut problems = Vec::new();
    if let Err(refused) = check_head(&data, CHIP_ESP32S3) {
        problems.push(refused.message().to_owned());
    }
    let mut scanner = MarkScanner::default();
    scanner.push(&data);
    if !scanner.found() {
        problems.push("the Fancy2WLED mark is missing".to_owned());
    }
    if data.len() > SLOT_SIZE {
        problems.push(format!("{} bytes does not fit a {SLOT_SIZE} byte slot", data.len()));
    }
    // flash mode DIO, 8 MB at 80 MHz: the installed bootloader takes these from the application's header
    if data.get(2..4) != Some(&[0x02, 0x3F]) {
        problems.push(format!(
            "flash settings {:?} differ from the C++ image's",
            data.get(2..4)
        ));
    }
    if problems.is_empty() {
        println!("{path}: {} bytes, accepted", data.len());
        ExitCode::SUCCESS
    } else {
        for problem in problems {
            eprintln!("{path}: {problem}");
        }
        ExitCode::FAILURE
    }
}
