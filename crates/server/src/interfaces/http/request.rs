//! Validate request provenance before selecting a credential transport.

use super::super::Endpoint;
use super::Result;
use hyper::body::{Body, Incoming};
use hyper::header::{AUTHORIZATION, CONTENT_TYPE, COOKIE, HOST, ORIGIN};
use hyper::{HeaderMap, Method, Request};
use std::net::IpAddr;
use std::pin::Pin;
use yiwocode_protocol::error::ErrorCode::*;
use zeroize::Zeroizing;

pub(super) fn single<'a>(headers: &'a HeaderMap, name: &str) -> Result<Option<&'a str>> {
    let mut values = headers.get_all(name).iter();
    let Some(first) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(Forbidden);
    }
    first.to_str().map(Some).map_err(|_| Forbidden)
}

// Only the mutually authenticated loopback hop can assert one client IP.
// Forwarding fields never grant account, device or project authority.
fn client_ip(
    headers: &HeaderMap,
    endpoint: Endpoint<'_>,
    peer: IpAddr,
    host: &str,
) -> Result<IpAddr> {
    let proxied = matches!(endpoint, Endpoint::Proxy(..));
    for name in headers.keys().map(|field| field.as_str()) {
        if matches!(name, "forwarded" | "x-real-ip")
            || (name.starts_with("x-forwarded-")
                && !(proxied
                    && matches!(
                        name,
                        "x-forwarded-host" | "x-forwarded-proto" | "x-forwarded-for"
                    )))
        {
            return Err(Forbidden);
        }
    }
    if !proxied {
        return Ok(peer);
    }
    if single(headers, "x-forwarded-host")? != Some(host)
        || single(headers, "x-forwarded-proto")? != Some("https")
    {
        return Err(Forbidden);
    }
    let ip = single(headers, "x-forwarded-for")?
        .ok_or(Forbidden)?
        .parse::<IpAddr>()
        .map_err(|_| Forbidden)?
        .to_canonical();
    if ip.is_unspecified() || ip.is_multicast() {
        return Err(Forbidden);
    }
    Ok(ip)
}

// Browser cookies have paths but no port boundary. Give cooperating local
// services disjoint API paths. This is routing only, never proof of identity.
#[derive(Clone)]
struct LocalWeb(String);

pub(super) fn local_web<B>(req: &mut Request<B>, scope: &str) -> bool {
    if req.uri().authority().is_some() || req.uri().scheme().is_some() {
        return false;
    }
    let Some(uri) = req
        .uri()
        .path_and_query()
        .and_then(|v| v.as_str().strip_prefix(&format!("/local/{scope}")))
        .filter(|target| target.starts_with("/api/v1/"))
        .and_then(|target| target.parse().ok())
    else {
        return false;
    };
    *req.uri_mut() = uri;
    req.extensions_mut().insert(LocalWeb(scope.to_owned()));
    true
}

pub(super) struct Source<'a> {
    pub host: &'a str,
    pub browser: bool,
    local: Option<&'a str>,
}

impl<'a> Source<'a> {
    pub fn check(
        req: &'a Request<()>,
        endpoint: Endpoint<'_>,
        peer: IpAddr,
    ) -> Result<(Self, IpAddr)> {
        let headers = req.headers();
        let host = single(headers, HOST.as_str())?.ok_or(Forbidden)?;
        let scheme = match endpoint {
            Endpoint::Local(address)
                if host == address.to_string()
                    || host == format!("localhost:{}", address.port()) =>
            {
                "http"
            }
            Endpoint::Secure(name, port) | Endpoint::Proxy(name, port)
                if (port == 443 && host == name) || host == format!("{name}:{port}") =>
            {
                "https"
            }
            _ => return Err(Forbidden),
        };
        let origin = single(headers, ORIGIN.as_str())?;
        if origin.is_some_and(|v| v != format!("{scheme}://{host}")) {
            return Err(Forbidden);
        }
        if req.uri().authority().is_some()
            || (req.uri().query().is_some()
                && !((matches!(
                    req.uri().path(),
                    "/api/v1/projects" | "/api/v1/sessions" | "/api/v1/notifications"
                ) || req
                    .uri()
                    .path()
                    .strip_prefix("/api/v")
                    .and_then(|rest| rest.split_once('/'))
                    .is_some_and(|(_, path)| {
                        (req.method() == hyper::Method::GET && path == "projects/agents")
                            || super::administration::route(req.method(), path).is_some()
                            || super::workspace::route(path).is_some()
                            || (req.method() == hyper::Method::GET
                                && yiwocode_protocol::native::listing::Lookup::decode(
                                    req.uri().query(),
                                )
                                .is_some()
                                && path
                                    .strip_prefix("sessions/")
                                    .and_then(|p| p.strip_suffix("/capabilities"))
                                    .and_then(crate::domain::authorization::SessionId::decode)
                                    .is_some())
                            || (req.method() == hyper::Method::GET
                                && path
                                    .strip_prefix("projects/")
                                    .and_then(|p| p.strip_suffix("/native"))
                                    .is_some_and(|id| !id.is_empty() && !id.contains('/')))
                    })
                    || req
                        .uri()
                        .path()
                        .strip_prefix("/api/v1/")
                        .and_then(super::attachments::item)
                        .is_some()
                    || req
                        .uri()
                        .path()
                        .strip_prefix("/api/v")
                        .and_then(|rest| rest.split_once('/'))
                        .and_then(|(_, path)| path.strip_prefix("sessions/"))
                        .and_then(|path| {
                            path.strip_suffix("/events")
                                .or_else(|| path.strip_suffix("/changes"))
                                .or_else(|| path.strip_suffix("/inputs/review"))
                        })
                        .is_some_and(|id| !id.is_empty() && !id.contains('/')))
                    && req.method() == Method::GET))
        {
            return Err(NotFound);
        }
        let site = single(headers, "sec-fetch-site")?;
        // Browsers commonly omit Origin on same-origin GET requests.
        let browser =
            origin.is_some() || (req.method() == Method::GET && site == Some("same-origin"));
        Ok((
            Self {
                host,
                browser,
                local: req.extensions().get::<LocalWeb>().map(|v| v.0.as_str()),
            },
            client_ip(headers, endpoint, peer, host)?,
        ))
    }

    pub fn transport(&self, headers: &'a HeaderMap) -> Result<Transport<'a>> {
        let auth = single(headers, AUTHORIZATION.as_str())?;
        let cookie = single(headers, COOKIE.as_str())?;
        let csrf = single(headers, "x-csrf-token")?;
        let site = single(headers, "sec-fetch-site")?;
        if self.browser {
            if auth.is_some() || site.is_some_and(|v| v != "same-origin") {
                return Err(Forbidden);
            }
            return Ok(Transport::Web(Cookies::parse(
                cookie, csrf, self.host, self.local,
            )?));
        }
        if cookie.is_some()
            || csrf.is_some()
            || headers.contains_key("referer")
            || headers
                .keys()
                .any(|name| name.as_str().starts_with("sec-fetch-"))
        {
            return Err(Forbidden);
        }
        let bearer = auth
            .map(|v| {
                let (scheme, token) = v.split_once(' ').ok_or(AuthRequired)?;
                if !scheme.eq_ignore_ascii_case("Bearer") || token.is_empty() {
                    return Err(AuthRequired);
                }
                Ok(token)
            })
            .transpose()?;
        Ok(Transport::Cli(bearer))
    }
}

pub(super) enum Transport<'a> {
    Web(Cookies<'a>),
    Cli(Option<&'a str>),
}

pub(super) struct Cookies<'a> {
    pub host: &'a str,
    pub csrf: Option<&'a str>,
    pub pre: Option<&'a str>,
    pub setup: Option<&'a str>,
    pub access: Option<&'a str>,
    pub refresh: Option<&'a str>,
    signed_out: Option<&'a str>,
}

impl<'a> Cookies<'a> {
    fn parse(
        header: Option<&'a str>,
        csrf: Option<&'a str>,
        host: &'a str,
        local: Option<&'a str>,
    ) -> Result<Self> {
        let mut jar = Self {
            host,
            csrf,
            pre: None,
            setup: None,
            access: None,
            refresh: None,
            signed_out: None,
        };
        if let Some(header) = header {
            let marker = local.map(|label| format!("yiwo_signed_out_{label}"));
            for pair in header.split(';') {
                let (name, value) = pair.trim().split_once('=').ok_or(Forbidden)?;
                let slot = match name {
                    "yiwo_pre" => &mut jar.pre,
                    "yiwo_setup" => &mut jar.setup,
                    "yiwo_session" => &mut jar.access,
                    "yiwo_refresh" => &mut jar.refresh,
                    name if name == marker.as_deref().unwrap_or("yiwo_signed_out") => {
                        &mut jar.signed_out
                    }
                    _ => continue,
                };
                if value.is_empty() || slot.replace(value).is_some() {
                    return Err(Forbidden);
                }
            }
        }
        if (jar.access.is_some() || jar.refresh.is_some())
            && (jar.pre.is_some() || jar.setup.is_some())
            || jar.pre.is_some() && jar.setup.is_some()
        {
            return Err(Forbidden);
        }
        // An offline client can only opt out of its own local cookies.
        // This marker never authorizes a request or revokes a remote device.
        if let Some(device) = jar.signed_out
            && [jar.access, jar.refresh]
                .into_iter()
                .flatten()
                .any(|v| v.split_once('.').is_some_and(|(id, _)| id == device))
        {
            jar.access = Some("signed-out");
            jar.refresh = None;
        }
        Ok(jar)
    }
}

pub(super) async fn body(
    mut input: Incoming,
    headers: &HeaderMap,
    json: bool,
    limit: usize,
) -> Result<Zeroizing<Vec<u8>>> {
    if json
        && !single(headers, CONTENT_TYPE.as_str())?.is_some_and(|s| {
            s.split(';')
                .next()
                .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/json"))
        })
    {
        return Err(InvalidArgument);
    }
    if headers.contains_key("content-encoding") {
        return Err(InvalidArgument);
    }
    let mut bytes = Zeroizing::new(Vec::new());
    while let Some(frame) = std::future::poll_fn(|cx| Pin::new(&mut input).poll_frame(cx)).await {
        let data = frame
            .map_err(|_| InvalidArgument)?
            .into_data()
            .map_err(|_| InvalidArgument)?;
        if data.len() > limit - bytes.len() {
            return Err(PayloadTooLarge);
        }
        if !json && !data.is_empty() {
            return Err(InvalidArgument);
        }
        bytes.extend_from_slice(&data);
    }
    Ok(bytes)
}
