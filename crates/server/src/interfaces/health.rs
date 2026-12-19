//! The only unauthenticated surface in CORE-01.

use hyper::header::{CONTENT_TYPE, HOST, ORIGIN};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::time::timeout;

const CONNECTION_LIMIT: Duration = Duration::from_secs(5);

fn status<B>(request: &Request<B>, address: SocketAddr) -> StatusCode {
    let mut hosts = request.headers().get_all(HOST).iter();
    let Some(host) = hosts.next().and_then(|value| value.to_str().ok()) else {
        return StatusCode::FORBIDDEN;
    };
    if hosts.next().is_some()
        || (host != address.to_string() && host != format!("localhost:{}", address.port()))
    {
        return StatusCode::FORBIDDEN;
    }
    let mut origins = request.headers().get_all(ORIGIN).iter();
    if let Some(origin) = origins.next()
        && (origins.next().is_some() || *origin != format!("http://{host}"))
    {
        return StatusCode::FORBIDDEN;
    }
    if request.uri() != "/api/v1/health" || request.uri().authority().is_some() {
        return StatusCode::NOT_FOUND;
    }
    if request.method() != Method::GET {
        return StatusCode::METHOD_NOT_ALLOWED;
    }
    StatusCode::OK
}

pub(super) async fn serve(stream: TcpStream, address: SocketAddr) {
    let service = service_fn(move |request| async move {
        let code = status(&request, address);
        let mut response = Response::new(String::new());
        *response.status_mut() = code;
        if code == StatusCode::OK {
            response.headers_mut().insert(
                CONTENT_TYPE,
                hyper::header::HeaderValue::from_static("application/json"),
            );
            *response.body_mut() = r#"{"ready":true}"#.to_owned();
        }
        Ok::<_, Infallible>(response)
    });
    let mut builder = http1::Builder::new();
    builder
        .keep_alive(false)
        .max_headers(32)
        .max_buf_size(16 * 1024)
        .header_read_timeout(None);
    // Cap the entire connection, including slow request headers and socket writes.
    let _ = timeout(
        CONNECTION_LIMIT,
        builder.serve_connection(TokioIo::new(stream), service),
    )
    .await;
}
