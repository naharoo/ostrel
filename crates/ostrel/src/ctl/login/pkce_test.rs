//! The loopback listener of the code flow: what a local process can and cannot do to a login in progress. Time is
//! paused, so a wait that is bounded ends as soon as everything else is idle, and every request is written before
//! the listener is read, so no outcome depends on the order the runtime runs things in.

use tokio::io::AsyncWriteExt as _;
use tokio::net::{TcpListener, TcpStream};

use super::*;

const STATE: &str = "s-1";

async fn listener() -> (TcpListener, std::net::SocketAddr) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    (listener, address)
}

async fn sent(address: std::net::SocketAddr, bytes: &[u8]) -> TcpStream {
    let mut stream = TcpStream::connect(address).await.unwrap();
    stream.write_all(bytes).await.unwrap();
    stream
}

fn callback_request() -> String {
    format!("GET {CALLBACK_PATH}?state={STATE}&code=abc HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
}

#[tokio::test(start_paused = true)]
async fn a_connection_that_sends_nothing_does_not_stop_the_callback_behind_it() {
    let (listener, address) = listener().await;
    let _silent = TcpStream::connect(address).await.unwrap();
    let _callback = sent(address, callback_request().as_bytes()).await;

    let got = await_callback(&listener, STATE).await;

    assert!(matches!(got, Ok(Callback::Code(code)) if code == "abc"));
}

#[tokio::test(start_paused = true)]
async fn a_request_line_that_never_ends_is_cut_at_the_limit_and_the_callback_behind_it_is_served() {
    let (listener, address) = listener().await;
    let endless = vec![b'a'; REQUEST_HEAD_LIMIT * 8];
    let _stream = sent(address, &endless).await;
    let _callback = sent(address, callback_request().as_bytes()).await;

    let got = await_callback(&listener, STATE).await;

    assert!(matches!(got, Ok(Callback::Code(code)) if code == "abc"));
}

#[tokio::test(start_paused = true)]
async fn twenty_requests_for_other_paths_end_the_wait_with_no_callback() {
    let (listener, address) = listener().await;
    let mut strays = Vec::new();
    for _ in 0..STRAY_REQUESTS {
        strays.push(sent(address, b"GET /other HTTP/1.1\r\nHost: x\r\n\r\n").await);
    }

    let got = await_callback(&listener, STATE).await;

    assert!(matches!(got, Err(LoginError::NoCallback)));
}

#[tokio::test(start_paused = true)]
async fn a_wait_that_nobody_answers_ends_after_the_time_the_login_is_given() {
    let (listener, _address) = listener().await;

    let got = await_callback(&listener, STATE).await;

    assert!(matches!(got, Err(LoginError::CallbackTimedOut)));
}
