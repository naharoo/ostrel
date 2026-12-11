use std::io;
use std::sync::Arc;

use tonic::{Code, Status};

use super::*;
use crate::test_support::never_written;

#[test]
fn a_connection_that_could_not_be_made_proves_the_request_was_never_written() {
    assert!(proves_never_written(&never_written()));
}

#[test]
fn a_status_the_node_wrote_proves_nothing_whatever_its_code() {
    for code in [
        Code::Unavailable,
        Code::Cancelled,
        Code::Unknown,
        Code::Internal,
    ] {
        assert!(
            !proves_never_written(&Status::new(code, "the node answered this status")),
            "{code:?} written by a node says the node may have run the call"
        );
    }
}

#[test]
fn an_io_error_of_the_connection_proves_nothing() {
    let mut broken = Status::unavailable("the connection broke");
    broken.set_source(Arc::new(io::Error::from(io::ErrorKind::BrokenPipe)));

    assert!(
        !proves_never_written(&broken),
        "a pipe that broke may have carried the request"
    );
}

#[derive(Debug, thiserror::Error)]
#[error("a layer between the channel and the connector")]
struct Layer(#[source] ConnectError);

#[test]
fn a_connect_error_deeper_in_the_chain_is_found() {
    let mut wrapped = Status::unavailable("the connection could not be made");
    wrapped.set_source(Arc::new(Layer(ConnectError(Box::new(io::Error::from(
        io::ErrorKind::ConnectionRefused,
    ))))));

    assert!(proves_never_written(&wrapped));
}

mod h2_errors {
    //! The errors a real HTTP/2 exchange over a socket of this test gives a client, since the library builds
    //! none of the kinds from outside: a reset the peer sent, one the client sent itself, a `GOAWAY`, and a
    //! reason that is neither.

    use std::time::Duration;

    use h2::Reason;
    use http::Request;
    use tokio::net::{TcpListener, TcpStream};

    use super::*;

    const FAILURE_BOUND: Duration = Duration::from_secs(30);

    enum Peer {
        ResetsTheStream(Reason),
        EndsTheConnection(Reason),
        Silent,
    }

    enum Client {
        WaitsForTheAnswer,
        ResetsItsOwnStream(Reason),
    }

    const PREFACE_LEN: usize = 24;
    const FRAME_HEADER_LEN: usize = 9;
    const HEADERS_FRAME: u8 = 1;
    const SETTINGS_FRAME: u8 = 4;
    const GOAWAY_FRAME: u8 = 7;

    /// Writes its settings, reads the client's frames up to the `HEADERS` of its request, writes a `GOAWAY`
    /// for `reason` that names no stream as processed, and keeps the socket open until the client closes it,
    /// so that no reset of a close can discard the `GOAWAY` before the client reads it.
    async fn ends_the_connection(mut socket: TcpStream, reason: Reason) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let mut preface = [0_u8; PREFACE_LEN];
        socket
            .read_exact(&mut preface)
            .await
            .expect("the client's preface");
        socket
            .write_all(&[0, 0, 0, SETTINGS_FRAME, 0, 0, 0, 0, 0])
            .await
            .expect("the settings");
        loop {
            let mut header = [0_u8; FRAME_HEADER_LEN];
            socket
                .read_exact(&mut header)
                .await
                .expect("a frame of the client");
            let length =
                usize::from(header[0]) << 16 | usize::from(header[1]) << 8 | usize::from(header[2]);
            let mut payload = vec![0_u8; length];
            socket
                .read_exact(&mut payload)
                .await
                .expect("the payload of the frame");
            if header[3] == HEADERS_FRAME {
                break;
            }
        }
        let mut goaway = vec![0, 0, 8, GOAWAY_FRAME, 0, 0, 0, 0, 0];
        goaway.extend(0_u32.to_be_bytes());
        goaway.extend(u32::from(reason).to_be_bytes());
        socket.write_all(&goaway).await.expect("the goaway");
        socket.flush().await.expect("the goaway is flushed");
        let mut rest = Vec::new();
        drop(socket.read_to_end(&mut rest).await);
    }

    /// The error the client of one exchange gets for its one request.
    async fn the_error_of(peer: Peer, client: Client) -> h2::Error {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port of the machine");
        let address = listener.local_addr().expect("the port that was bound");
        let serving = tokio::spawn(async move {
            let (socket, _client) = listener.accept().await.expect("the client connects");
            match peer {
                Peer::ResetsTheStream(reason) => {
                    let mut connection = h2::server::handshake(socket).await.expect("a handshake");
                    let (_request, mut respond) = connection
                        .accept()
                        .await
                        .expect("the client sends a request")
                        .expect("a readable request");
                    respond.send_reset(reason);
                    while connection.accept().await.is_some() {}
                }
                Peer::Silent => {
                    let mut connection = h2::server::handshake(socket).await.expect("a handshake");
                    let (_request, _respond) = connection
                        .accept()
                        .await
                        .expect("the client sends a request")
                        .expect("a readable request");
                    while connection.accept().await.is_some() {}
                }
                Peer::EndsTheConnection(reason) => ends_the_connection(socket, reason).await,
            }
        });
        let socket = TcpStream::connect(address).await.expect("the peer listens");
        let (mut sender, connection) = h2::client::handshake(socket).await.expect("a handshake");
        let driving = tokio::spawn(connection);
        let (response, mut stream) = sender
            .send_request(Request::new(()), false)
            .expect("a request");
        if let Client::ResetsItsOwnStream(reason) = client {
            stream.send_reset(reason);
        }
        let error = tokio::time::timeout(FAILURE_BOUND, response)
            .await
            .expect("the exchange ends within the failure bound")
            .expect_err("the exchange does not answer");
        drop((sender, stream));
        driving.abort();
        serving.abort();
        error
    }

    fn status_of(error: h2::Error) -> Status {
        let mut status = Status::unavailable("the stream ended");
        status.set_source(Arc::new(error));
        status
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_errors_of_the_exchanges_are_the_kinds_the_cases_below_name() {
        let reset = the_error_of(
            Peer::ResetsTheStream(Reason::REFUSED_STREAM),
            Client::WaitsForTheAnswer,
        )
        .await;
        let own = the_error_of(
            Peer::Silent,
            Client::ResetsItsOwnStream(Reason::REFUSED_STREAM),
        )
        .await;
        let goaway = the_error_of(
            Peer::EndsTheConnection(Reason::REFUSED_STREAM),
            Client::WaitsForTheAnswer,
        )
        .await;

        assert_eq!(
            (reset.is_reset(), reset.is_remote(), reset.reason()),
            (true, true, Some(Reason::REFUSED_STREAM))
        );
        assert_eq!(
            (own.is_reset(), own.is_remote(), own.reason()),
            (true, false, Some(Reason::REFUSED_STREAM))
        );
        assert_eq!(
            (
                goaway.is_reset(),
                goaway.is_go_away(),
                goaway.is_remote(),
                goaway.reason()
            ),
            (false, true, true, Some(Reason::REFUSED_STREAM))
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_stream_the_peer_reset_proves_the_request_was_never_written() {
        let error = the_error_of(
            Peer::ResetsTheStream(Reason::REFUSED_STREAM),
            Client::WaitsForTheAnswer,
        )
        .await;

        assert!(proves_never_written(&status_of(error)));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_reset_of_another_reason_the_peer_sent_proves_nothing() {
        let error = the_error_of(
            Peer::ResetsTheStream(Reason::CANCEL),
            Client::WaitsForTheAnswer,
        )
        .await;

        assert!(!proves_never_written(&status_of(error)));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_refused_stream_reset_the_client_sent_itself_proves_nothing() {
        let error = the_error_of(
            Peer::Silent,
            Client::ResetsItsOwnStream(Reason::REFUSED_STREAM),
        )
        .await;

        assert!(
            !proves_never_written(&status_of(error)),
            "a reset the client wrote says nothing of what the peer read"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_goaway_that_says_refused_stream_proves_nothing() {
        let error = the_error_of(
            Peer::EndsTheConnection(Reason::REFUSED_STREAM),
            Client::WaitsForTheAnswer,
        )
        .await;

        assert!(!proves_never_written(&status_of(error)));
    }

    #[test]
    fn a_reason_that_is_not_a_reset_proves_nothing() {
        let error = h2::Error::from(Reason::REFUSED_STREAM);

        assert!(!proves_never_written(&status_of(error)));
    }
}
