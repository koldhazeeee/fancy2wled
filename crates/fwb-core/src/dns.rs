//! The captive portal's name server: in the setup access point every name resolves to the board, so any page a phone
//! tries leads to the setup page.

/// The longest reply built here: a query of up to 512 bytes and one answer.
pub const MAX_REPLY: usize = 512 + 16;
const HEADER: usize = 12;
/// An address record, in the Internet class.
const A_IN: [u8; 4] = [0, 1, 0, 1];

/// Answers a query for one name: an address query gets `address`, any other type gets no answer (not an error). Returns
/// the reply's length; `None` for anything that is not a plain query.
#[must_use]
pub fn answer(query: &[u8], address: [u8; 4], reply: &mut [u8]) -> Option<usize> {
    let header = query.get(..HEADER)?;
    let &[id0, id1, flags, _, 0, 1, _, _, _, _, _, _] = header else {
        return None;
    };
    // a response, or not a standard query
    if flags & 0xF8 != 0 {
        return None;
    }
    // the name: labels up to an empty one (no compression in a question)
    let mut at = HEADER;
    loop {
        let length = usize::from(*query.get(at)?);
        if length > 63 {
            return None;
        }
        at += 1 + length;
        if length == 0 {
            break;
        }
    }
    let kind = query.get(at..at + 4)?;
    let question = query.get(HEADER..at + 4)?;
    let answers = u8::from(kind == A_IN);
    let mut length = HEADER;
    let mut put = |bytes: &[u8]| -> Option<()> {
        reply.get_mut(length..length + bytes.len())?.copy_from_slice(bytes);
        length += bytes.len();
        Some(())
    };
    put(question)?;
    if answers == 1 {
        // the name again (a pointer to the question), address, one minute, four bytes
        put(&[0xC0, 0x0C, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4])?;
        put(&address)?;
    }
    // response, recursion desired and available; one question
    let head = [id0, id1, 0x80 | (flags & 1), 0x80, 0, 1, 0, answers, 0, 0, 0, 0];
    reply.get_mut(..HEADER)?.copy_from_slice(&head);
    Some(length)
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;

    fn query(kind: u8) -> Vec<u8> {
        let mut q = std::vec![0x12, 0x34, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        q.extend(b"\x07connect\x04test\x00");
        q.extend([0, kind, 0, 1]);
        q
    }

    #[test]
    fn every_name_is_the_board() {
        let mut reply = [0; MAX_REPLY];
        let q = query(1);
        let n = answer(&q, [192, 0, 2, 5], &mut reply).unwrap();
        assert_eq!(reply[..4], [0x12, 0x34, 0x81, 0x80]);
        assert_eq!(reply[6..8], [0, 1]);
        assert_eq!(&reply[12..q.len()], &q[12..]);
        assert_eq!(&reply[n - 4..n], &[192, 0, 2, 5]);
    }

    #[test]
    fn other_types_get_no_answer_and_junk_gets_none() {
        let mut reply = [0; MAX_REPLY];
        let n = answer(&query(28), [1, 2, 3, 4], &mut reply).unwrap();
        assert_eq!((n, reply[7]), (query(28).len(), 0));
        assert_eq!(answer(&[0; 5], [0; 4], &mut reply), None);
        let mut response = query(1);
        response[2] = 0x81;
        assert_eq!(answer(&response, [0; 4], &mut reply), None);
        let mut cut = query(1);
        cut.truncate(20);
        assert_eq!(answer(&cut, [0; 4], &mut reply), None);
        assert_eq!(answer(&query(1), [0; 4], &mut [0; 20]), None);
    }
}
