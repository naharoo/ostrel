use super::*;

const SETTINGS: u8 = 0x4;
const DATA: u8 = 0x0;
const CONTINUATION: u8 = 0x9;
const WINDOW_UPDATE: u8 = 0x8;

/// A frame of `kind` on `stream` carrying `payload` bytes.
fn frame(kind: u8, stream: u32, payload: usize) -> Vec<u8> {
    let length = u32::try_from(payload).expect("a payload that fits a frame");
    let mut bytes = length.to_be_bytes()[1..].to_vec();
    bytes.extend([kind, 0]);
    bytes.extend(stream.to_be_bytes());
    bytes.extend(std::iter::repeat_n(0xAB, payload));
    bytes
}

fn connection(frames: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = PREFACE.to_vec();
    for frame in frames {
        bytes.extend(frame);
    }
    bytes
}

fn opened_by(bytes: &[u8]) -> usize {
    let mut streams = StreamsOpened::new();
    streams.feed(bytes);
    streams.opened()
}

#[test]
fn a_connection_that_wrote_only_its_preface_has_opened_no_stream() {
    assert_eq!(opened_by(PREFACE), 0);
}

#[test]
fn every_headers_frame_opens_a_stream() {
    let bytes = connection(&[
        frame(HEADERS, 1, 30),
        frame(HEADERS, 3, 0),
        frame(HEADERS, 5, 7),
    ]);

    assert_eq!(opened_by(&bytes), 3);
}

#[test]
fn a_frame_of_another_kind_opens_no_stream() {
    let bytes = connection(&[
        frame(SETTINGS, 0, 12),
        frame(WINDOW_UPDATE, 0, 4),
        frame(DATA, 1, 500),
        frame(CONTINUATION, 1, 9),
    ]);

    assert_eq!(opened_by(&bytes), 0);
}

#[test]
fn the_payload_of_a_frame_is_skipped_even_when_it_looks_like_a_header() {
    let mut payload_as_frame = frame(HEADERS, 7, 0);
    payload_as_frame.extend(frame(HEADERS, 9, 0));
    let mut data = frame(DATA, 1, 0);
    let length = u32::try_from(payload_as_frame.len()).expect("a short payload");
    data.splice(0..3, length.to_be_bytes()[1..].to_vec());
    data.extend(&payload_as_frame);

    assert_eq!(opened_by(&connection(&[data, frame(HEADERS, 3, 0)])), 1);
}

#[test]
fn the_count_does_not_depend_on_where_the_reads_of_the_connection_split_the_bytes() {
    let bytes = connection(&[
        frame(SETTINGS, 0, 6),
        frame(HEADERS, 1, 40),
        frame(DATA, 1, 20),
        frame(HEADERS, 3, 3),
    ]);

    for chunk in [1, 2, 5, 9, 10, 24, 33, 100] {
        let mut streams = StreamsOpened::new();
        for part in bytes.chunks(chunk) {
            streams.feed(part);
        }
        assert_eq!(streams.opened(), 2, "read {chunk} bytes at a time");
    }
}

#[test]
fn a_stream_counts_only_once_its_whole_frame_header_has_been_read() {
    let bytes = connection(&[frame(HEADERS, 1, 0)]);
    let mut streams = StreamsOpened::new();

    streams.feed(&bytes[..bytes.len() - 1]);
    assert_eq!(
        streams.opened(),
        0,
        "the last byte of the frame header is missing"
    );
    streams.feed(&bytes[bytes.len() - 1..]);
    assert_eq!(streams.opened(), 1);
}
