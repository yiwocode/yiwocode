//! Bounded, single-attempt HTTP/1 on the registered loopback socket.
//! No proxy, redirect, connection pool or automatic retry.

use crate::{Error, Target};
use hyper::{
    Request,
    body::Body,
    client::conn::http1,
    header::{AUTHORIZATION, HeaderValue},
};
use hyper_util::rt::TokioIo;
use std::{pin::Pin, time::Duration};
use tokio::{net::TcpStream, time::timeout};
use zeroize::Zeroizing;

pub(crate) struct Wire {
    pub address: std::net::SocketAddr,
    pub server: String,
    pub user: String,
}

impl Wire {
    pub fn new(target: &Target) -> Self {
        Self {
            address: target.address(),
            server: target.server_id().into(),
            user: target.account().into(),
        }
    }

    pub async fn request(
        &self,
        path: &str,
        post: Option<String>,
        token: Option<&str>,
        status: u16,
    ) -> Result<Zeroizing<Vec<u8>>, Error> {
        let write = post.is_some();
        let mut request = Request::builder()
            .method(if write { "POST" } else { "GET" })
            .uri(format!("/api/v1/{path}"))
            .header("host", self.address.to_string())
            .header("connection", "close")
            .header("x-yiwo-server", &self.server);
        if write {
            request = request.header("content-type", "application/json");
        }
        if let Some(token) = token {
            let mut auth =
                HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| Error::Protocol)?;
            auth.set_sensitive(true);
            request = request.header(AUTHORIZATION, auth);
        }
        let request = request
            .body(post.unwrap_or_default())
            .map_err(|_| Error::Protocol)?;
        timeout(Duration::from_secs(7), async {
            let io = TokioIo::new(TcpStream::connect(self.address).await?);
            let (mut client, connection) = http1::Builder::new()
                .max_buf_size(32 * 1024)
                .max_headers(48)
                .handshake(io)
                .await?;
            let read = async {
                let response = client.send_request(request).await?;
                let actual = response.status().as_u16();
                if actual != status {
                    return Err(match actual {
                        401 | 403 => Error::Denied,
                        409 => Error::Conflict,
                        429 => Error::RateLimited,
                        _ => Error::Status(actual),
                    });
                }
                let mut body = response.into_body();
                let mut buffer = Zeroizing::new(Vec::new());
                while let Some(frame) =
                    std::future::poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)).await
                {
                    let bytes = frame?.into_data().map_err(|_| Error::Protocol)?;
                    if buffer.len() + bytes.len() > 4 * 1024 * 1024 {
                        return Err(Error::Protocol);
                    }
                    buffer.extend_from_slice(&bytes);
                }
                Ok(buffer)
            };
            let (_, bytes) =
                tokio::try_join!(async { connection.await.map_err(Error::from) }, read)?;
            Ok(bytes)
        })
        .await
        .map_err(Error::Timeout)?
    }
}
