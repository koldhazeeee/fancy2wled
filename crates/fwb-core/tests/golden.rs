//! Replays the golden vectors the C++ core is tested with (`test/golden.txt`, written by `tools/make_golden.py` from
//! the Python reference), so the two implementations are held to the same answers.
#![expect(
    clippy::expect_used,
    reason = "helpers outside #[test]: a broken vector file should stop the run"
)]

use fwb_core::{ddp, frame};

const GOLDEN: &str = include_str!("../../../test/golden.txt");

/// The space-separated fields of every line of one kind.
fn vectors(kind: &'static str) -> impl Iterator<Item = Vec<&'static str>> {
    GOLDEN.lines().filter_map(move |line| {
        let mut fields = line.split_ascii_whitespace();
        (fields.next() == Some(kind)).then(|| fields.collect())
    })
}

fn hex(text: &str) -> Vec<u8> {
    assert!(text.len().is_multiple_of(2), "odd number of hex digits");
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).expect("hex digits"))
        .collect()
}

#[test]
fn decode_matches_the_reference() {
    let mut count = 0;
    for v in vectors("DECODE") {
        let decoded = frame::decode(&hex(v[0]));
        match v[1] {
            "-" => assert_eq!(decoded, None, "bad frame accepted: {}", v[0]),
            want => {
                let zones = decoded.unwrap_or_else(|| panic!("good frame rejected: {}", v[0]));
                assert_eq!(zones.as_flattened(), hex(want), "zones differ for {}", v[0]);
            }
        }
        count += 1;
    }
    assert!(count >= 63, "only {count} DECODE vectors found");
}

#[test]
fn classify_matches_the_reference() {
    let mut count = 0;
    for v in vectors("CLASSIFY") {
        let (class, checksum, head) = (v[1], v[2] == "1", v[3]);
        // the generator writes an empty datagram as "00"
        let data = if v[0] == "00" && class == "2" {
            Vec::new()
        } else {
            hex(v[0])
        };
        match frame::classify(&data) {
            frame::Datagram::Frame { checksum_ok, .. } => {
                assert_eq!(("0", checksum), (class, checksum_ok), "{}", v[0]);
            }
            frame::Datagram::NewLayout { head: got, checksum_ok } => {
                assert_eq!(("1", checksum), (class, checksum_ok), "{}", v[0]);
                let want = (head != "-").then(|| <[u8; 3]>::try_from(hex(head)).expect("three head bytes"));
                assert_eq!(got, want, "payload head differs for {}", v[0]);
            }
            frame::Datagram::Unreadable => assert_eq!(("2", checksum), (class, false), "{}", v[0]),
        }
        count += 1;
    }
    assert!(count >= 71, "only {count} CLASSIFY vectors found");
}

#[test]
fn ddp_header_matches_the_reference() {
    let mut count = 0;
    for v in vectors("DDP") {
        let pixels = match v[1] {
            "11" => ddp::Pixels::Rgb,
            "27" => ddp::Pixels::Rgbw,
            other => panic!("unknown DDP data type {other}"),
        };
        let header = ddp::header(
            v[0].parse().expect("sequence"),
            pixels,
            v[2].parse().expect("offset"),
            v[3].parse().expect("length"),
            v[4] == "1",
        );
        assert_eq!(header.as_slice(), hex(v[5]), "DDP header differs");
        count += 1;
    }
    assert!(count >= 3, "only {count} DDP vectors found");
}

/// Damaged and random datagrams must never panic, whatever their length (a panic would restart the board).
#[test]
fn any_datagram_is_handled() {
    let mut seed = 0x2545_F491_4F6C_DD1D_u64;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed.to_le_bytes()[0]
    };
    for length in 0..=300_usize {
        for round in 0..64 {
            let mut data: Vec<u8> = (0..length).map(|_| random()).collect();
            // half of them with a valid start, so they get past the first checks
            if round % 2 == 0 && length >= 4 {
                data[..3].copy_from_slice(&[0x55, 0xAA, 0x5A]);
                data[3] = u8::try_from(length.saturating_sub(5) % 256).expect("below 256");
            }
            let _ = frame::classify(&data);
            let _ = frame::checksum_ok(&data);
        }
    }
}
