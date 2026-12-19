use super::{Decoder, GrpcError, MAX_MESSAGE_BYTES, frame};

#[test]
fn a_message_is_prefixed_by_a_zero_flag_and_its_big_endian_length() {
    assert_eq!(&frame(b"abc")[..], &[0, 0, 0, 0, 3, b'a', b'b', b'c']);
    assert_eq!(&frame(b"")[..], &[0, 0, 0, 0, 0]);
}

#[test]
fn a_decoder_returns_the_messages_of_one_chunk_in_order() {
    let mut decoder = Decoder::default();
    let mut chunk = frame(b"one").to_vec();
    chunk.extend_from_slice(&frame(b"two"));
    let messages = decoder.push(&chunk).unwrap();
    assert_eq!(messages, vec![&b"one"[..], &b"two"[..]]);
    assert!(decoder.is_between_messages());
}

#[test]
fn a_decoder_holds_a_message_that_arrives_in_pieces_until_it_is_whole() {
    let mut decoder = Decoder::default();
    let whole = frame(b"payload");
    assert_eq!(
        decoder.push(&whole[..3]).unwrap(),
        Vec::<bytes::Bytes>::new()
    );
    assert!(!decoder.is_between_messages());
    assert_eq!(
        decoder.push(&whole[3..8]).unwrap(),
        Vec::<bytes::Bytes>::new()
    );
    assert_eq!(decoder.push(&whole[8..]).unwrap(), vec![&b"payload"[..]]);
    assert!(decoder.is_between_messages());
}

#[test]
fn an_empty_message_is_a_message() {
    let mut decoder = Decoder::default();
    assert_eq!(decoder.push(&frame(b"")).unwrap(), vec![&b""[..]]);
}

#[test]
fn a_compressed_message_is_refused() {
    let mut decoder = Decoder::default();
    assert_eq!(
        decoder.push(&[1, 0, 0, 0, 1, 9]).unwrap_err(),
        GrpcError::Compressed
    );
}

#[test]
fn a_message_over_the_largest_is_refused_before_it_is_read() {
    let mut decoder = Decoder::default();
    let length = u32::try_from(MAX_MESSAGE_BYTES + 1).unwrap().to_be_bytes();
    assert_eq!(
        decoder
            .push(&[0, length[0], length[1], length[2], length[3]])
            .unwrap_err(),
        GrpcError::TooLarge {
            length: MAX_MESSAGE_BYTES + 1
        }
    );
}
