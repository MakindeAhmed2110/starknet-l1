use starknet_pq_ledger_core::Encode;
use starknet_pq_p2p::hash::TxHash;
use starknet_pq_p2p::message::Message;
use tokio::io::AsyncWriteExt;

use super::*;
use crate::framing::{MAGIC, read_message, write_message};

const NETWORK: NetworkId = NetworkId(1);
const TIMEOUT: Duration = Duration::from_secs(2);

async fn listener() -> TcpListener {
    TcpListener::bind("127.0.0.1:0").await.unwrap()
}

async fn accept(listener: &TcpListener, timeout: Duration) -> Result<PeerLink, TransportError> {
    let (stream, addr) = accept_stream(listener).await;
    accept_peer(stream, addr, NETWORK, timeout).await
}

#[tokio::test]
async fn dial_and_accept_make_one_connection_that_carries_both_ways() {
    let listener = listener().await;
    let addr = listener.local_addr().unwrap();
    let (dialed, accepted) = tokio::join!(dial(addr, NETWORK, TIMEOUT), accept(&listener, TIMEOUT));
    let mut dialed = dialed.unwrap();
    let mut accepted = accepted.unwrap();
    assert_eq!(dialed.direction, Direction::Outbound);
    assert_eq!(accepted.direction, Direction::Inbound);
    assert_eq!(dialed.addr, addr);
    assert_eq!(accepted.addr.ip(), addr.ip());
    assert_eq!(accepted.addr, dialed.stream.local_addr().unwrap());

    let there = Message::TxAnnounce(vec![TxHash::from([1; 32])]);
    let back = Message::TxAnnounce(vec![TxHash::from([2; 32])]);
    write_message(&mut dialed.stream, &there).await.unwrap();
    write_message(&mut accepted.stream, &back).await.unwrap();
    assert_eq!(read_message(&mut accepted.stream).await.unwrap().0, there);
    assert_eq!(read_message(&mut dialed.stream).await.unwrap().0, back);
}

#[tokio::test]
async fn test_the_preamble_rejects_the_wrong_magic_on_the_same_network() {
    assert_eq!(MAGIC, *b"SNPQ");
    let listener = listener().await;
    let addr = listener.local_addr().unwrap();
    for wrong_magic in [b"XXXX", b"SNP0"] {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let mut preamble = wrong_magic.to_vec();
        preamble.extend_from_slice(&NETWORK.encode());
        stream.write_all(&preamble).await.unwrap();
        assert!(
            matches!(
                accept(&listener, TIMEOUT).await,
                Err(TransportError::Frame(FrameError::BadMagic))
            ),
            "{wrong_magic:?}"
        );
    }
}

#[tokio::test]
async fn another_network_garbage_and_silence_are_refused() {
    let listener = listener().await;
    let addr = listener.local_addr().unwrap();

    let (other, accepted) = tokio::join!(
        dial(addr, NetworkId(2), TIMEOUT),
        accept(&listener, TIMEOUT)
    );
    other.unwrap();
    assert!(matches!(
        accepted,
        Err(TransportError::OtherNetwork(NetworkId(2)))
    ));

    let mut garbage = TcpStream::connect(addr).await.unwrap();
    garbage.write_all(b"GET / HTTP/1.1\r\n").await.unwrap();
    assert!(matches!(
        accept(&listener, TIMEOUT).await,
        Err(TransportError::Frame(FrameError::BadMagic))
    ));

    let _silent = TcpStream::connect(addr).await.unwrap();
    assert!(matches!(
        accept(&listener, Duration::from_millis(100)).await,
        Err(TransportError::Timeout)
    ));
}

#[tokio::test]
async fn dial_times_out_on_a_silent_port() {
    // A bound but unaccepted listener with a full backlog cannot be relied on, so dial an
    // address that drops packets: TEST-NET-1.
    let result = dial(
        "192.0.2.1:9".parse().unwrap(),
        NETWORK,
        Duration::from_millis(100),
    )
    .await;
    assert!(matches!(
        result,
        Err(TransportError::Timeout) | Err(TransportError::Io(_))
    ));
}

/// The kernel holds little unsent data on either end, which is what lets a control message
/// overtake bulk data that the writer has not yet handed over.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn both_ends_limit_the_unsent_data_in_the_kernel() {
    let listener = listener().await;
    let addr = listener.local_addr().unwrap();
    let (dialed, accepted) = tokio::join!(dial(addr, NETWORK, TIMEOUT), accept(&listener, TIMEOUT));
    for link in [dialed.unwrap(), accepted.unwrap()] {
        assert_eq!(
            socket2::SockRef::from(&link.stream)
                .tcp_notsent_lowat()
                .unwrap(),
            SEND_QUEUE_LOW_WATER
        );
        assert!(link.stream.nodelay().unwrap());
    }
}

#[tokio::test]
async fn no_session_auth_accepts_everyone() {
    let listener = listener().await;
    let addr = listener.local_addr().unwrap();
    let (dialed, _) = tokio::join!(dial(addr, NETWORK, TIMEOUT), accept(&listener, TIMEOUT));
    let mut dialed = dialed.unwrap();
    NoSessionAuth
        .authenticate(&mut dialed.stream, Direction::Outbound)
        .await
        .unwrap();
}
