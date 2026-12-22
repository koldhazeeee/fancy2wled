//! The Govee messages.

use fwb_core::govee;

use crate::{hex, number, vectors};

#[test]
fn govee_messages() {
    let mut count = 0;
    for v in vectors("GOVEE") {
        let mut out = [0; govee::MESSAGE_LEN];
        let (got, want) = if v[0] == "ENABLE" {
            (govee::enable_message(v[1] != "0", &mut out), v[2])
        } else {
            let bytes = hex(v[2]);
            let (colours, _) = bytes.as_chunks::<3>();
            assert_eq!(colours.len(), number::<usize>(v[1]));
            (govee::frame_message(colours, &mut out), v[3])
        };
        assert_eq!(got, Some(want), "govee {} {}", v[0], v[1]);
        count += 1;
    }
    assert!(count >= 8, "only {count} GOVEE vectors");
}
