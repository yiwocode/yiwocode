//! Bounded HTTP/1 on the registered transport. No proxy, redirect or pool.
//! Only a refused managed GET can be read again after same-device renewal.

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
use yiwocode_protocol::error::{ErrorCode, ErrorEnvelope};
use zeroize::Zeroizing;

#[derive(Clone)]
pub(crate) struct Wire {
    pub address: String,
    socket: std::net::SocketAddr,
    pub(crate) managed: bool,
    trust: Option<crate::tls::Trust>,
    pub server: String,
    pub user: String,
}

impl Wire {
    pub fn new(target: &Target) -> Self {
        Self {
            address: target.endpoint(),
            socket: target.address(),
            managed: target.managed(),
            trust: target.tls.clone(),
            server: target.server_id().into(),
            user: target.account().into(),
        }
    }

    pub(crate) async fn verify_target(&self) -> Result<(), Error> {
        self.send_once(
            Request::builder().method("GET"),
            "auth/target",
            None,
            None,
            204,
        )
        .await
        .map(|_| ())
        .map_err(|error| match error {
            Error::Denied => Error::IdentityChanged,
            other => other,
        })
    }

    pub async fn request(
        &self,
        path: &str,
        post: Option<String>,
        token: Option<&str>,
        status: u16,
    ) -> Result<Zeroizing<Vec<u8>>, Error> {
        self.exchange(path, post, token, status, None).await
    }

    pub(crate) async fn usage_page(
        &self,
        path: &str,
        token: &str,
    ) -> Result<Zeroizing<Vec<u8>>, Error> {
        let get = Request::builder()
            .method("GET")
            .header("yiwo-display-kinds", "metric");
        self.transmit(get, path, None, Some(token), 200).await
    }

    pub(crate) async fn display_snapshot(
        &self,
        path: &str,
        token: &str,
    ) -> Result<Zeroizing<Vec<u8>>, Error> {
        let get = Request::builder().method("GET").header(
            "yiwo-display-kinds",
            "metric,status,badge,widget,panel,progress,notification,thinking",
        );
        self.transmit(get, path, None, Some(token), 200).await
    }

    pub async fn exchange(
        &self,
        path: &str,
        post: Option<String>,
        token: Option<&str>,
        status: u16,
        key: Option<&str>,
    ) -> Result<Zeroizing<Vec<u8>>, Error> {
        let mut request = Request::builder().method(if post.is_some() { "POST" } else { "GET" });
        if let Some(key) = key {
            request = request.header("idempotency-key", key);
        }
        self.transmit(request, path, post, token, status).await
    }

    pub(crate) async fn patch_protected(
        &self,
        path: &str,
        token: &str,
        revision: u64,
        key: &str,
        proof: &str,
        body: String,
    ) -> Result<Zeroizing<Vec<u8>>, Error> {
        let mut recent = HeaderValue::from_str(proof).map_err(|_| Error::Protocol)?;
        recent.set_sensitive(true);
        let request = Request::builder()
            .method("PATCH")
            .header("idempotency-key", key)
            .header("if-match", format!(r#""{revision}""#))
            .header("x-recent-auth", recent);
        self.transmit(request, path, Some(body), Some(token), 200)
            .await
    }

    pub(crate) async fn revoke_device(
        &self,
        path: &str,
        token: &str,
        key: &str,
        proof: &str,
    ) -> Result<(), Error> {
        let mut recent = HeaderValue::from_str(proof).map_err(|_| Error::Protocol)?;
        recent.set_sensitive(true);
        let request = Request::builder()
            .method("DELETE")
            .header("idempotency-key", key)
            .header("x-recent-auth", recent);
        self.transmit(request, path, None, Some(token), 204).await?;
        Ok(())
    }

    pub(crate) async fn put(
        &self,
        path: &str,
        body: String,
        token: &str,
        key: &str,
        edit: Option<u64>,
    ) -> Result<Zeroizing<Vec<u8>>, Error> {
        let mut request = Request::builder()
            .method("PUT")
            .header("idempotency-key", key);
        if let Some(version) = edit {
            request = request.header("if-match", format!(r#""{version}""#));
        }
        self.transmit(request, path, Some(body), Some(token), 200)
            .await
    }

    pub(crate) async fn delete_attachment(&self, path: &str, token: &str) -> Result<(), Error> {
        self.transmit(
            Request::builder().method("DELETE"),
            path,
            None,
            Some(token),
            204,
        )
        .await?;
        Ok(())
    }

    pub(crate) async fn delete(
        &self,
        path: &str,
        token: &str,
        key: &str,
        revision: u64,
    ) -> Result<(), Error> {
        let request = Request::builder()
            .method("DELETE")
            .header("idempotency-key", key)
            .header("if-match", format!(r#""{revision}""#));
        self.transmit(request, path, None, Some(token), 204).await?;
        Ok(())
    }

    pub(crate) async fn hold(
        &self,
        token: &str,
        path: &str,
        revision: u64,
        body: Option<String>,
        cancel: bool,
    ) -> Result<serde_json::Value, Error> {
        let request = Request::builder()
            .method(if cancel { "DELETE" } else { "POST" })
            .header("if-match", format!(r#""{revision}""#));
        let raw = self.transmit(request, path, body, Some(token), 200).await?;
        Ok(yiwocode_protocol::http::decode(
            yiwocode_protocol::VERSION,
            &raw,
        )?)
    }

    async fn transmit(
        &self,
        builder: hyper::http::request::Builder,
        path: &str,
        post: Option<String>,
        token: Option<&str>,
        status: u16,
    ) -> Result<Zeroizing<Vec<u8>>, Error> {
        if self.managed
            && let Some(token) = token
        {
            let mut access = crate::vault::active(self, token).await?;
            if builder.method_ref() == Some(&hyper::Method::GET) && post.is_none() {
                // Access can expire between validation and the read. Preserve
                // projection headers, but never carry credentials to a new device.
                let mut get = Request::builder().method("GET");
                *get.headers_mut().ok_or(Error::Protocol)? =
                    builder.headers_ref().ok_or(Error::Protocol)?.clone();
                match self.attempt(get, path, None, Some(&access), status).await {
                    Err(Error::Status(401)) => {
                        let renewed = crate::vault::active(self, &access).await?;
                        if renewed == access {
                            return Err(Error::Denied);
                        }
                        access = renewed;
                    }
                    result => return result,
                }
            }
            return self
                .send_once(builder, path, post, Some(&access), status)
                .await;
        }
        self.send_once(builder, path, post, token, status).await
    }

    pub(crate) async fn direct(
        &self,
        path: &str,
        post: Option<String>,
        token: &str,
        status: u16,
    ) -> Result<Zeroizing<Vec<u8>>, Error> {
        let builder = Request::builder().method(if post.is_some() { "POST" } else { "GET" });
        self.send_once(builder, path, post, Some(token), status)
            .await
    }

    async fn send_once(
        &self,
        builder: hyper::http::request::Builder,
        path: &str,
        post: Option<String>,
        token: Option<&str>,
        status: u16,
    ) -> Result<Zeroizing<Vec<u8>>, Error> {
        match self.attempt(builder, path, post, token, status).await {
            Err(Error::Status(401)) => Err(Error::Denied),
            result => result,
        }
    }

    async fn attempt(
        &self,
        builder: hyper::http::request::Builder,
        path: &str,
        post: Option<String>,
        token: Option<&str>,
        status: u16,
    ) -> Result<Zeroizing<Vec<u8>>, Error> {
        let mut request = builder
            .uri(format!("/api/v1/{path}"))
            .header("host", self.socket.to_string())
            .header("connection", "close")
            .header("x-yiwo-server", &self.server);
        if post.is_some() {
            request = request.header("content-type", "application/json");
        }
        if path == "auth/target" && token.is_some() {
            request = request.header("x-yiwo-account", &self.user);
        }
        if let Some(token) = token {
            let mut auth =
                HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| Error::Protocol)?;
            auth.set_sensitive(true);
            request = request.header(AUTHORIZATION, auth);
        }
        // Opening a private session can include a bounded native startup.
        let deadline = if path.ends_with("/commands")
            && post
                .as_ref()
                .is_some_and(|body| body.contains(r#""type":"handoff.confirm""#))
        {
            Duration::from_secs(130)
        } else if (path == "sessions" && post.is_some())
            || (path.ends_with("/state") && post.as_deref() == Some(r#"{"action":"reopen"}"#))
        {
            Duration::from_secs(45)
        } else if path.ends_with("/commands")
            || path.ends_with("/capabilities")
            || path.ends_with("/capabilities?inspect=host")
            || path.ends_with("provider=agy")
        {
            Duration::from_secs(23)
        } else {
            Duration::from_secs(7)
        };
        let request = request
            .body(post.unwrap_or_default())
            .map_err(|_| Error::Protocol)?;
        let mut reading_error = false;
        let result = timeout(deadline, async {
            let socket = TcpStream::connect(self.socket).await?;
            if let Some(trust) = &self.trust {
                let tls = trust.connect(self.socket.ip(), socket).await?;
                Self::send(tls, request, status, &mut reading_error).await
            } else {
                Self::send(socket, request, status, &mut reading_error).await
            }
        })
        .await
        .map_err(Error::Timeout)
        .and_then(|v| v);
        match result {
            Err(e @ (Error::Transport(_) | Error::Timeout(_) | Error::Io(_))) if reading_error => {
                Err(Error::IncompleteError(Box::new(e)))
            }
            other => other,
        }
    }

    async fn send(
        stream: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
        request: Request<String>,
        status: u16,
        reading_error: &mut bool,
    ) -> Result<Zeroizing<Vec<u8>>, Error> {
        let event_read = request.method() == "GET" && request.uri().path().ends_with("/events");
        let command = if request.method() == "POST" && request.uri().path().ends_with("/commands") {
            request.headers().get("idempotency-key").cloned()
        } else {
            None
        };
        let io = TokioIo::new(stream);
        let (mut client, connection) = http1::Builder::new()
            .max_buf_size(32 * 1024)
            .max_headers(48)
            .handshake(io)
            .await?;
        let read = async {
            let response = client.send_request(request).await?;
            let actual = response.status().as_u16();
            *reading_error = actual != status;
            if *reading_error && actual != 410 {
                return Err(match actual {
                    403 => Error::Denied,
                    409 => Error::Conflict,
                    429 => Error::RateLimited,
                    _ => Error::Status(actual),
                });
            }
            let limit = if *reading_error {
                16 * 1024
            } else {
                4 * 1024 * 1024
            };
            let mut body = response.into_body();
            let mut buffer = Zeroizing::new(Vec::new());
            while let Some(frame) =
                std::future::poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)).await
            {
                let bytes = frame?.into_data().map_err(|_| Error::Protocol)?;
                if buffer.len() + bytes.len() > limit {
                    return Err(if event_read && !*reading_error {
                        Error::EventPageLimit
                    } else {
                        Error::Protocol
                    });
                }
                buffer.extend_from_slice(&bytes);
            }
            if *reading_error {
                let envelope = ErrorEnvelope::decode(yiwocode_protocol::VERSION, &buffer)?;
                return Err(expiry(
                    &envelope,
                    command.as_ref().and_then(|h| h.to_str().ok()),
                ));
            }
            Ok(buffer)
        };
        let (_, bytes) = tokio::try_join!(async { connection.await.map_err(Error::from) }, read)?;
        Ok(bytes)
    }
}

fn expiry(envelope: &ErrorEnvelope, command: Option<&str>) -> Error {
    // GET uses the service trace ID. Only a refused command can echo
    // our idempotency key and prove that the preview was rejected.
    match envelope.code() {
        ErrorCode::CursorExpired => Error::CursorExpired,
        ErrorCode::PreviewExpired if command == Some(envelope.request_id().as_str()) => {
            Error::PreviewExpired(Box::new(Error::Status(410)))
        }
        _ => Error::Status(410),
    }
}

#[test]
fn only_a_correlated_expired_preview_proves_command_refusal() {
    let decode = |code: &str, request| {
        let body = serde_json::json!({"version":1,"kind":"error","requestId":"one","code":code,
            "message":"expired","retryable":false});
        let envelope =
            ErrorEnvelope::decode(yiwocode_protocol::VERSION, body.to_string().as_bytes()).unwrap();
        expiry(&envelope, request)
    };
    assert!(matches!(
        decode("PREVIEW_EXPIRED", Some("one")),
        Error::PreviewExpired(_)
    ));
    assert!(matches!(
        decode("PREVIEW_EXPIRED", Some("two")),
        Error::Status(410)
    ));
    assert!(matches!(
        decode("PREVIEW_EXPIRED", None),
        Error::Status(410)
    ));
    assert!(matches!(
        decode("RECEIPT_EXPIRED", Some("one")),
        Error::Status(410)
    ));
    assert!(matches!(
        decode("CURSOR_EXPIRED", None),
        Error::CursorExpired
    ));
}
