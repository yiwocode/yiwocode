//! Serve a fixed set of embedded assets. No filesystem paths from requests.
use super::Reply;

#[cfg(not(embedded_web))]
pub(super) fn get(_: &str) -> Option<Reply> {
    None
}

#[cfg(embedded_web)]
pub(super) fn get(path: &str) -> Option<Reply> {
    use hyper::header::HeaderValue;
    macro_rules! asset {
        ($name:literal) => {
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../build/web/dist/",
                $name
            ))
        };
    }
    let (kind, data) = match path {
        "/" => ("text/html; charset=utf-8", asset!("index.html")),
        "/app.js" => ("text/javascript; charset=utf-8", asset!("app.js")),
        "/app.css" => ("text/css; charset=utf-8", asset!("app.css")),
        _ => return None,
    };
    let mut reply = Reply::new(data.to_owned());
    for (name, value) in [
        ("content-type", kind),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("cross-origin-resource-policy", "same-origin"),
        (
            "content-security-policy",
            "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
        ),
    ] {
        reply
            .headers_mut()
            .insert(name, HeaderValue::from_static(value));
    }
    Some(reply)
}
