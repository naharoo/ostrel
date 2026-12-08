use super::*;

const PING: &[u8] = b"*1\r\n$4\r\nPING\r\n";
const SET: &[u8] = b"*3\r\n$3\r\nSET\r\n$1\r\nk\r\n$1\r\nv\r\n";
const WAIT_ONE: &[u8] = b"*2\r\n$4\r\nWAIT\r\n$5\r\none\r\n";

fn pipelined(commands: &[&[u8]]) -> Vec<u8> {
    commands.concat()
}

#[test]
fn a_chunk_of_one_command_is_that_command() {
    assert_eq!(commands(SET), [SET]);
}

#[test]
fn a_pipelined_chunk_is_its_commands_in_the_order_they_were_written() {
    let chunk = pipelined(&[PING, SET, WAIT_ONE]);

    assert_eq!(commands(&chunk), [PING, SET, WAIT_ONE]);
}

#[test]
fn a_bulk_string_that_holds_the_bytes_of_a_command_does_not_split_its_command() {
    let inner = b"*1\r\n$4\r\nPING\r\n";
    let mut holding = format!("*2\r\n$4\r\nECHO\r\n${}\r\n", inner.len()).into_bytes();
    holding.extend_from_slice(inner);
    holding.extend_from_slice(b"\r\n");
    let chunk = pipelined(&[&holding, PING]);

    assert_eq!(commands(&chunk), [holding.as_slice(), PING]);
}

#[test]
fn a_command_cut_short_by_the_end_of_the_read_is_the_last_one_as_far_as_it_goes() {
    let cut = &SET[..SET.len() - 3];
    let chunk = pipelined(&[PING, cut]);

    assert_eq!(commands(&chunk), [PING, cut]);
}

#[test]
fn a_chunk_that_is_not_a_resp_array_is_one_command() {
    assert_eq!(commands(b"stop"), [b"stop".as_slice()]);
}

#[test]
fn an_empty_chunk_holds_no_command() {
    assert_eq!(commands(b""), Vec::<&[u8]>::new());
}

#[test]
fn any_command_finds_the_one_that_matches_when_it_is_second() {
    let chunk = pipelined(&[PING, WAIT_ONE]);

    assert!(any_command(&chunk, |command| command == WAIT_ONE));
}

#[test]
fn any_command_does_not_match_what_only_its_chunk_contains_across_two_commands() {
    let chunk = pipelined(&[PING, SET]);

    assert!(!any_command(&chunk, |command| command == chunk.as_slice()));
}
