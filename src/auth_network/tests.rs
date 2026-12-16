use super::*;
use tokio::net::TcpListener;

fn request(protocol: NetworkProtocol, url: String) -> NetworkRequest {
    NetworkRequest {
        protocol,
        url: url.parse().unwrap(),
        data: b"fixture".to_vec(),
    }
}

#[tokio::test]
async fn oversized_tcp_reply_is_rejected_before_body_read() {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("tcp://{}", server.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let (mut stream, _) = server.accept().await.unwrap();
        let mut input = [0; 7];
        stream.read_exact(&mut input).await.unwrap();
        stream
            .write_all(&((LIMIT + 1) as u32).to_be_bytes())
            .await
            .unwrap();
    });
    let error = AuthNetwork::default()
        .request(&request(NetworkProtocol::Tcp, url))
        .await
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(error.to_string().contains("size limit"));
    task.await.unwrap();
}

#[tokio::test]
async fn complete_tcp_reply_preserves_kerberos_framing() {
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("tcp://{}", server.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let (mut stream, _) = server.accept().await.unwrap();
        let mut input = [0; 7];
        stream.read_exact(&mut input).await.unwrap();
        stream.write_all(&[0, 0, 0, 3, 1, 2, 3]).await.unwrap();
    });
    assert_eq!(
        AuthNetwork::default()
            .request(&request(NetworkProtocol::Tcp, url))
            .await
            .unwrap(),
        [0, 0, 0, 3, 1, 2, 3]
    );
    task.await.unwrap();
}

#[tokio::test]
async fn udp_reply_from_another_sender_is_ignored() {
    let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let url = format!("udp://{}", server.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let mut input = [0; 20];
        let (_, peer) = server.recv_from(&mut input).await.unwrap();
        let other = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        other.send_to(b"wrong", peer).await.unwrap();
        tokio::time::sleep(Duration::from_millis(10)).await;
        server.send_to(b"right", peer).await.unwrap();
    });
    let reply = AuthNetwork::default()
        .request(&request(NetworkProtocol::Udp, url))
        .await
        .unwrap();
    assert_eq!(&reply[4..], b"right");
    task.await.unwrap();
}

#[tokio::test]
async fn plaintext_proxy_and_url_credentials_are_rejected() {
    for (protocol, url) in [
        (NetworkProtocol::Http, "http://127.0.0.1:9"),
        (NetworkProtocol::Https, "https://user:secret@127.0.0.1:9"),
    ] {
        assert_eq!(
            AuthNetwork::default()
                .request(&request(protocol, url.into()))
                .await
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
    }
}

async fn https_fixture(response: Vec<u8>) -> (AuthNetwork, String, tokio::task::JoinHandle<()>) {
    use tokio_rustls::rustls::{
        self,
        pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer},
    };
    let certified = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let provider = std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let server_config = rustls::ServerConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![certified.cert.der().clone()],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(certified.key_pair.serialize_der())),
        )
        .unwrap();
    let mut roots = rustls::RootCertStore::empty();
    roots.add(certified.cert.der().clone()).unwrap();
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let network = AuthNetwork {
        https: Some(https_client(config).unwrap()),
    };
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("https://{}", server.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let (stream, _) = server.accept().await.unwrap();
        let mut stream = tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(server_config))
            .accept(stream)
            .await
            .unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"fixture") {
            let mut buffer = [0; 4096];
            let count = stream.read(&mut buffer).await.unwrap();
            assert!(count > 0, "fixture request ended early");
            request.extend_from_slice(&buffer[..count]);
            assert!(request.len() < 16 * 1024);
        }
        let _ = stream.write_all(&response).await;
        // Complete TLS shutdown before dropping the socket. On Windows a
        // dropped stream can reset the connection and discard unread records.
        let _ = stream.shutdown().await;
    });
    (network, url, task)
}

#[tokio::test]
async fn https_reply_limits_cover_content_length_and_chunked_bodies() {
    let oversized = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        LIMIT + 1
    )
    .into_bytes();
    let mut chunked =
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".to_vec();
    for count in [LIMIT / 2, LIMIT / 2, 1] {
        chunked.extend_from_slice(format!("{count:x}\r\n").as_bytes());
        chunked.resize(chunked.len() + count, b'x');
        chunked.extend_from_slice(b"\r\n");
    }
    chunked.extend_from_slice(b"0\r\n\r\n");
    for response in [oversized, chunked] {
        let (mut network, url, task) = https_fixture(response).await;
        let error = network
            .request(&request(NetworkProtocol::Https, url))
            .await
            .unwrap_err();
        assert!(error.to_string().contains("size limit"), "{error}");
        task.await.unwrap();
    }
}

#[tokio::test]
async fn complete_https_reply_survives_fixture_shutdown() {
    let (mut network, url, task) = https_fixture(
        b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello".to_vec(),
    )
    .await;
    assert_eq!(
        network
            .request(&request(NetworkProtocol::Https, url))
            .await
            .unwrap(),
        b"hello"
    );
    task.await.unwrap();
}

#[tokio::test]
async fn authentication_proxy_does_not_follow_redirects() {
    let other = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let response = format!("HTTP/1.1 307 Temporary Redirect\r\nLocation: https://{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", other.local_addr().unwrap()).into_bytes();
    let (mut network, url, task) = https_fixture(response).await;
    assert!(
        network
            .request(&request(NetworkProtocol::Https, url))
            .await
            .is_err()
    );
    assert!(
        timeout(Duration::from_millis(50), other.accept())
            .await
            .is_err()
    );
    task.await.unwrap();
}
