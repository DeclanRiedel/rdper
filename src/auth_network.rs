//! Bounded KDC traffic for CredSSP. HTTP redirects and environment proxies are forbidden.
use std::{io, time::Duration};

use ironrdp::connector::{
    self,
    sspi::{generator::NetworkRequest, network_client::NetworkProtocol},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpStream, UdpSocket},
    time::timeout,
};

const LIMIT: usize = 1024 * 1024;
const DEADLINE: Duration = Duration::from_secs(8);

#[cfg(test)]
mod tests;

fn https_client(config: tokio_rustls::rustls::ClientConfig) -> io::Result<reqwest::Client> {
    reqwest::Client::builder()
        .use_preconfigured_tls(config)
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(DEADLINE)
        .timeout(DEADLINE)
        .build()
        .map_err(|_| invalid("Could not initialize authentication proxy client."))
}

#[derive(Default)]
pub struct AuthNetwork {
    https: Option<reqwest::Client>,
}

impl ironrdp_tokio::NetworkClient for AuthNetwork {
    async fn send(&mut self, request: &NetworkRequest) -> connector::ConnectorResult<Vec<u8>> {
        let result = timeout(DEADLINE, self.request(request))
            .await
            .unwrap_or_else(|_| {
                Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Authentication service timed out.",
                ))
            });
        result
            .map_err(|error| connector::custom_err!("Authentication service request failed", error))
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

impl AuthNetwork {
    async fn request(&mut self, request: &NetworkRequest) -> io::Result<Vec<u8>> {
        if request.data.len() > LIMIT {
            return Err(invalid("Authentication request exceeds size limit."));
        }
        if !request.url.username().is_empty() || request.url.password().is_some() {
            return Err(invalid(
                "Credentials in authentication service URLs are forbidden.",
            ));
        }
        let host = request
            .url
            .host_str()
            .ok_or_else(|| invalid("Authentication service has no hostname."))?;
        let address = (
            host.trim_matches(['[', ']']),
            request.url.port().unwrap_or(88),
        );
        match request.protocol {
            NetworkProtocol::Tcp => {
                let mut stream = TcpStream::connect(address).await?;
                stream.write_all(&request.data).await?;
                let length = stream.read_u32().await?;
                let length = usize::try_from(length)
                    .map_err(|_| invalid("Invalid authentication reply length."))?;
                // Validate before allocating, including the four-byte Kerberos framing prefix.
                if length > LIMIT - 4 {
                    return Err(invalid("Authentication reply exceeds size limit."));
                }
                let mut reply = vec![0; length + 4];
                reply[..4].copy_from_slice(&(length as u32).to_be_bytes());
                stream.read_exact(&mut reply[4..]).await?;
                Ok(reply)
            }
            NetworkProtocol::Udp => {
                let remote = tokio::net::lookup_host(address)
                    .await?
                    .next()
                    .ok_or_else(|| invalid("Authentication service address not found."))?;
                let bind = if remote.is_ipv6() {
                    "[::]:0"
                } else {
                    "0.0.0.0:0"
                };
                let socket = UdpSocket::bind(bind).await?;
                // Connected UDP accepts replies only from the chosen KDC.
                socket.connect(remote).await?;
                socket.send(&request.data).await?;
                let mut packet = vec![0; 65_535];
                let count = socket.recv(&mut packet).await?;
                let mut reply = Vec::with_capacity(count + 4);
                reply.extend_from_slice(&(count as u32).to_be_bytes());
                reply.extend_from_slice(&packet[..count]);
                Ok(reply)
            }
            NetworkProtocol::Http => Err(invalid("Authentication proxy must use HTTPS.")),
            NetworkProtocol::Https => {
                if request.url.scheme() != "https" {
                    return Err(invalid("Authentication proxy must use HTTPS."));
                }
                if self.https.is_none() {
                    self.https = Some(https_client(
                        crate::tls::strict_client_config()
                            .map_err(|_| invalid("Could not initialize authentication TLS."))?,
                    )?);
                }
                let mut response = self
                    .https
                    .as_ref()
                    .expect("initialized above")
                    .post(request.url.clone())
                    .body(request.data.clone())
                    .send()
                    .await
                    .map_err(|_| invalid("Authentication proxy connection failed."))?;
                if !response.status().is_success() {
                    return Err(invalid("Authentication proxy rejected the request."));
                }
                if response
                    .content_length()
                    .is_some_and(|length| length > LIMIT as u64)
                {
                    return Err(invalid("Authentication reply exceeds size limit."));
                }
                let mut reply = Vec::new();
                while let Some(chunk) = response
                    .chunk()
                    .await
                    .map_err(|_| invalid("Authentication proxy reply failed."))?
                {
                    if chunk.len() > LIMIT - reply.len() {
                        return Err(invalid("Authentication reply exceeds size limit."));
                    }
                    reply.extend_from_slice(&chunk);
                }
                Ok(reply)
            }
        }
    }
}
