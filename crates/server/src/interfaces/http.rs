//! Direct HTTP v1. Parse bounded input before acquiring the service, then
//! authenticate every protected request against the live device record.

mod administration;
mod assets;
mod attachments;
mod commands;
mod context;
mod display;
mod factor;
mod git;
mod handoff;
#[cfg(test)]
pub(crate) use handoff::project as project_handoff;
mod holds;
mod native;
mod notifications;
mod onboarding;
mod preflight;
mod projects;
mod read_grants;
mod replay;
mod request;
mod response;
mod sessions;
mod settings;
mod setup;
mod socket;
mod tickets;
mod workspace;

use self::context::{Contexts, access, hex, random};
use self::request::{Cookies, Source, Transport};
use self::response::{Reply, cookie};
use crate::application::login::{
    AuthResult, Failure, LoginFlow, LoginSupport, SetupStore, authorization::AuthorizationStore,
    commands::CommandStore, device::DeviceStore, revocation::ManagementStore,
};
use crate::domain::login::LoginIntent;
use crate::{Binding, Client, Next};
use hyper::body::Incoming;
use hyper::header::{CACHE_CONTROL, CONTENT_TYPE, HeaderValue};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio::time::timeout;
use yiwocode_protocol::error::{ErrorCode, ErrorCode::*};
use yiwocode_protocol::http::{self, ClientKind, LoginRequest};
use zeroize::Zeroizing;

const CONNECTION_LIMIT: Duration = Duration::from_secs(5);
const MAX_BODY: usize = 16 * 1024;
type Result<T> = std::result::Result<T, ErrorCode>;

fn public(error: Failure) -> ErrorCode {
    match error {
        Failure::Denied(crate::domain::login::Denial::Throttled) => RateLimited,
        Failure::Denied(_) => AuthRequired,
        Failure::Commit(_) => OutcomeUnknown,
        Failure::Busy => CapacityExceeded,
        _ => StorageUnavailable,
    }
}

struct State<'a, S> {
    active: crate::application::login::playback::Pool,
    flow: &'a mut LoginFlow<S>,
    contexts: Contexts,
    tickets: tickets::Tickets,
    holds: holds::Cache,
    receive: crate::application::login::delivery::Receive,
}

pub(super) struct Api<'a, S, V> {
    local_scope: Option<String>,
    state: Option<Mutex<State<'a, S>>>,
    verify: V,
    changes: tokio::sync::watch::Sender<()>,
}

impl<'a, S, V> Api<'a, S, V>
where
    S: DeviceStore + AuthorizationStore + ManagementStore + CommandStore + SetupStore,
    V: AsyncFn(Option<Zeroizing<String>>, Zeroizing<String>) -> AuthResult<bool>,
{
    pub(super) fn new(
        flow: Option<&'a mut LoginFlow<S>>,
        verify: V,
        receive: crate::application::login::delivery::Receive,
        local_id: Option<&str>,
    ) -> Self {
        use sha2::{Digest, Sha256};
        Self {
            // Public routing label, stable across changes of listening port.
            local_scope: local_id.map(|id| {
                let digest = Sha256::new()
                    .chain_update(b"yiwo-local-web-v1:")
                    .chain_update(id)
                    .finalize();
                data_encoding::BASE64URL_NOPAD.encode(&digest[..16])
            }),
            state: flow.map(|flow| {
                Mutex::new(State {
                    active: Default::default(),
                    flow,
                    contexts: Contexts::default(),
                    tickets: tickets::Tickets::default(),
                    holds: holds::Cache::default(),
                    receive,
                })
            }),
            verify,
            changes: tokio::sync::watch::channel(()).0,
        }
    }

    pub(super) async fn expire_previews(
        &self,
    ) -> crate::application::login::projects::ProjectResult<()> {
        let Some(state) = &self.state else {
            return std::future::pending().await;
        };
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            if state.lock().await.sweep().await? {
                self.changes.send_replace(());
            }
        }
    }

    pub(super) async fn coding(&self) -> crate::application::login::projects::ProjectResult<()> {
        let Some(state) = &self.state else {
            return std::future::pending().await;
        };
        let mut changes = self.changes.subscribe();
        loop {
            let (changed, active) = {
                let mut guard = state.lock().await;
                let flow = &mut guard.flow;
                flow.store.poll_coding(&*flow.clock, flow.limits).await?
            };
            if changed {
                self.changes.send_replace(());
            }
            if active {
                tokio::time::sleep(Duration::from_millis(20)).await;
            } else {
                let _ = timeout(Duration::from_secs(2), changes.changed()).await;
            }
        }
    }

    pub(super) async fn playback(
        &self,
        open: crate::application::login::playback::Open,
        #[cfg(all(feature = "rpi-acceptance", target_os = "linux"))] mut probe: Option<S::Probe>,
    ) -> crate::application::login::projects::ProjectResult<()>
    where
        S: crate::application::login::playback::PlaybackStore,
    {
        let Some(state) = &self.state else {
            return std::future::pending().await;
        };
        let mut changes = self.changes.subscribe();
        #[cfg(all(feature = "rpi-acceptance", target_os = "linux"))]
        let mut next_mock = tokio::time::Instant::now();
        loop {
            #[cfg(all(feature = "rpi-acceptance", target_os = "linux"))]
            if let Some(host) = probe.as_mut() {
                let changed = {
                    let mut guard = state.lock().await;
                    let State { flow, active, .. } = &mut *guard;
                    let observed = flow.store.poll_probe(host, &*flow.clock).await?;
                    if tokio::time::Instant::now() >= next_mock {
                        next_mock = tokio::time::Instant::now() + Duration::from_millis(100);
                        flow.tick(active, open).await? || observed
                    } else {
                        observed
                    }
                };
                if changed {
                    self.changes.send_replace(());
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
                continue;
            }
            let changed = {
                let mut guard = state.lock().await;
                let State { flow, active, .. } = &mut *guard;
                flow.tick(active, open).await?
            };
            if changed {
                self.changes.send_replace(());
                // Pace the deterministic fixture, never hold the lock while waiting.
                tokio::time::sleep(Duration::from_millis(100)).await;
            } else {
                // A dropped acknowledgement can suppress a notification.
                let _ = timeout(Duration::from_secs(2), changes.changed()).await;
            }
        }
    }

    pub(super) async fn serve(
        &self,
        stream: TcpStream,
        address: SocketAddr,
        tls: Option<&super::Tls>,
        peer: IpAddr,
        stopping: tokio::sync::watch::Receiver<()>,
    ) {
        match tls {
            Some(tls) => {
                // Handshakes share the connection budget. Never retry as plaintext.
                if let Ok(Ok(stream)) = timeout(CONNECTION_LIMIT, tls.acceptor.accept(stream)).await
                {
                    let endpoint = match tls.proxy {
                        Some(proxy) => super::Endpoint::Proxy(&tls.host, proxy.port),
                        None => super::Endpoint::Secure(&tls.host, address.port()),
                    };
                    self.connection(stream, endpoint, address, peer, stopping)
                        .await;
                }
            }
            None => {
                self.connection(
                    stream,
                    super::Endpoint::Local(address),
                    address,
                    peer,
                    stopping,
                )
                .await
            }
        }
    }

    async fn connection(
        &self,
        stream: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
        endpoint: super::Endpoint<'_>,
        listener: SocketAddr,
        peer: IpAddr,
        stopping: tokio::sync::watch::Receiver<()>,
    ) {
        let upgrade = std::cell::Cell::new(None);
        let extended = std::cell::Cell::new(0u64);
        let service = service_fn(|mut request: Request<Incoming>| async {
            let write = request.method() != Method::GET;
            let scope = self
                .local_scope
                .as_deref()
                .filter(|scope| request::local_web(&mut request, scope));
            let mut reply = self
                .route(request, endpoint, listener, peer, &upgrade, &extended)
                .await
                .unwrap_or_else(response::error);
            if let Some(scope) = scope
                && let Err(error) = response::local_cookies(&mut reply, scope)
            {
                reply = response::error(error);
            }
            if !matches!(endpoint, super::Endpoint::Local(..))
                && let Err(error) = response::secure_cookies(&mut reply)
            {
                reply = response::error(error);
            }
            if write && reply.status().is_success() {
                self.changes.send_replace(());
            }
            reply
                .headers_mut()
                .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
            if !reply.body().is_empty() && !reply.headers().contains_key(CONTENT_TYPE) {
                reply
                    .headers_mut()
                    .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            }
            Ok::<_, Infallible>(reply)
        });
        let mut builder = http1::Builder::new();
        builder
            .keep_alive(false)
            .max_headers(32)
            .max_buf_size(16 * 1024)
            .header_read_timeout(None);
        // Includes body reads, waiting for the application, and slow writes.
        let connection = builder
            .serve_connection(TokioIo::new(stream), service)
            .with_upgrades();
        // Only an authorized native inspection, open or transfer confirmation can
        // extend the ordinary connection deadline for the host handshake.
        tokio::pin!(connection);
        let result = match timeout(CONNECTION_LIMIT, &mut connection).await {
            Err(_) if extended.get() != 0 => {
                timeout(Duration::from_secs(extended.get()), connection).await
            }
            result => result,
        };
        if let Ok(Ok(())) = result
            && let Some(upgrade) = upgrade.take()
            && let Some(state) = &self.state
        {
            socket::run(state, upgrade, stopping, &self.changes).await;
        }
    }

    async fn route(
        &self,
        request: Request<Incoming>,
        endpoint: super::Endpoint<'_>,
        listener: SocketAddr,
        peer: IpAddr,
        upgrade: &std::cell::Cell<Option<socket::Upgrade>>,
        extended: &std::cell::Cell<u64>,
    ) -> Result<Reply> {
        let (parts, body) = request.into_parts();
        let mut request = Request::from_parts(parts, ());
        let (source, peer) = Source::check(&request, endpoint, peer)?;
        if self.state.is_some()
            && request.method() == Method::GET
            && let Some(reply) = assets::get(request.uri().path(), self.local_scope.as_deref())
        {
            return Ok(reply);
        }
        let (version, path) = request
            .uri()
            .path()
            .strip_prefix("/api/v")
            .and_then(|v| v.split_once('/'))
            .ok_or(NotFound)?;
        if version != "1"
            && !version.is_empty()
            && version.bytes().all(|b| b.is_ascii_digit())
            && (path == "health"
                || (self.state.is_some()
                    && (matches!(
                        path,
                        "projects"
                            | "sessions"
                            | "server"
                            | "settings"
                            | "notifications"
                            | "auth/browser"
                            | "auth/csrf"
                            | "auth/login"
                            | "auth/refresh"
                            | "auth/target"
                            | "auth/status"
                            | "auth/reauth"
                            | "auth/password"
                            | "auth/mfa/enroll"
                            | "auth/mfa/verify"
                            | "auth/factor"
                            | "auth/mfa"
                            | "auth/logout"
                            | "auth/ws-ticket"
                            | "ws"
                    ) || administration::route(request.method(), path).is_some()
                        || notifications::target(path).is_some()
                        || path.starts_with("projects/")
                        || git::route(path).is_some()
                        || workspace::route(path).is_some()
                        || path.starts_with("sessions/"))))
        {
            return Err(VersionUnsupported);
        }
        if version != "1" {
            return Err(NotFound);
        }
        let method = request.method();
        if path == "health" {
            let mut reply = Reply::default();
            if method == Method::GET {
                *reply.body_mut() = r#"{"ready":true}"#.to_owned();
            } else {
                *reply.status_mut() = StatusCode::METHOD_NOT_ALLOWED;
            }
            return Ok(reply);
        }
        let service = self.state.as_ref().ok_or(NotFound)?;
        let transport = source.transport(request.headers())?;
        if path == "ws" {
            let (response, origin) = socket::handshake(&request, &source, peer, &transport)?;
            request::body(body, request.headers(), false, MAX_BODY).await?;
            upgrade.set(Some(socket::Upgrade {
                origin,
                io: hyper::upgrade::on(&mut request),
            }));
            return Ok(response);
        }
        let upload = method == Method::POST && attachments::collection(path).is_some();
        let handoff = holds::route(method, path);
        let admin = administration::route(method, path);
        let json = match (method, path) {
            _ if admin.is_some() => method == Method::PATCH,
            _ if handoff.is_some() => {
                matches!(handoff, Some(holds::Route::Create | holds::Route::Draft))
            }
            _ if upload => true,
            (
                &Method::POST,
                "auth/login" | "auth/refresh" | "auth/reauth" | "auth/password" | "auth/mfa/enroll"
                | "auth/mfa/verify" | "auth/mfa" | "auth/factor" | "projects" | "sessions",
            ) => true,
            (&Method::PUT, path)
                if path.starts_with("sessions/") && path.ends_with("/read-grants") =>
            {
                true
            }
            (&Method::PATCH, "settings") => true,
            (
                &Method::GET,
                "auth/status" | "auth/factor" | "settings" | "projects" | "sessions"
                | "notifications",
            ) => false,
            (&Method::POST, path) if notifications::target(path).is_some() => false,
            (&Method::POST, path) if git::route(path).is_some() => true,
            (&Method::GET, path) if git::route(path).is_some() => false,
            (&Method::GET, path) if workspace::route(path).is_some() => false,
            (&Method::POST, path)
                if path.starts_with("sessions/")
                    && (path.ends_with("/commands")
                        || path.ends_with("/export")
                        || native::session(path).is_some()
                        || path.ends_with("/parameters")
                        || path.ends_with("/attachments/lookup")
                        || path.ends_with("/inputs/context")
                        || path.ends_with("/inputs/preflight")) =>
            {
                true
            }
            (&Method::GET, path) if path.starts_with("sessions/") => false,
            (&Method::PUT, path) if path.starts_with("sessions/") && path.contains("/members/") => {
                true
            }
            (&Method::DELETE, path) if attachments::item(path).is_some() => false,
            (&Method::DELETE, path)
                if path.starts_with("sessions/") && path.contains("/members/") =>
            {
                false
            }
            (&Method::PUT, path) if path.starts_with("sessions/") && path.ends_with("/state") => {
                true
            }
            (&Method::POST, path)
                if path.starts_with("projects/") && path.ends_with("/worktrees") =>
            {
                true
            }
            (&Method::PUT, path) if path.starts_with("projects/") => true,
            (&Method::GET | &Method::DELETE, path) if path.starts_with("projects/") => false,
            (&Method::GET, "auth/target" | "auth/browser" | "auth/csrf" | "server")
            | (&Method::POST, "auth/logout" | "auth/ws-ticket") => false,
            _ => return Err(NotFound),
        };
        let data = request::body(
            body,
            request.headers(),
            json,
            if upload {
                attachments::MAX_BODY
            } else {
                MAX_BODY
            },
        )
        .await?;
        // One SQLite connection. The outer deadline bounds waits and hashing,
        // and no service lock survives the return to Hyper for socket I/O.
        let mut state = service.lock().await;
        let expected = request::single(request.headers(), "x-yiwo-server")?;
        if let Some(id) = expected
            && (!matches!(transport, Transport::Cli(_))
                || !state.flow.store.matches_server(id).await.map_err(public)?)
        {
            return Err(Forbidden);
        }
        match path {
            "auth/status" => {
                if expected.is_none() || !matches!(transport, Transport::Cli(Some(_))) {
                    return Err(Forbidden);
                }
                state.authenticate(transport, false).await?;
                Ok(Response::new(
                    serde_json::json!({
                        "web":cfg!(embedded_web),
                        "projectRootConfigured":state.flow.store.project_root_configured()
                    })
                    .to_string(),
                ))
            }
            "auth/target" => {
                if expected.is_none() {
                    return Err(Forbidden);
                }
                let name = request::single(request.headers(), "x-yiwo-account")?;
                match (&transport, name) {
                    (Transport::Cli(None), None) => (),
                    (Transport::Cli(Some(_)), Some(account)) => {
                        if !state
                            .authenticate(transport, false)
                            .await?
                            .matches_name(account)
                        {
                            return Err(Forbidden);
                        }
                    }
                    _ => return Err(Forbidden),
                }
                let mut reply = Reply::default();
                *reply.status_mut() = StatusCode::NO_CONTENT;
                Ok(reply)
            }
            "auth/mfa" | "auth/reauth" | "auth/password" | "auth/mfa/enroll"
            | "auth/mfa/verify" => {
                if matches!(transport, Transport::Cli(_)) && expected.is_none() {
                    return Err(Forbidden);
                }
                if path == "auth/reauth" && setup::protected_action(&data)? {
                    let actor = state.authenticate(transport, true).await?;
                    return state
                        .protected_proof(&actor, listener, &data, peer, &self.verify)
                        .await;
                }
                if !state.flow.store.factor_support() {
                    return Err(Forbidden);
                }
                state
                    .setup(transport, path, &data, peer, &self.verify)
                    .await
            }
            "auth/browser" | "auth/csrf" => {
                let Transport::Web(jar) = transport else {
                    return Err(Forbidden);
                };
                let browser = path == "auth/browser";
                let renewal =
                    !browser || request::single(request.headers(), "x-yiwo-renewal")? == Some("1");
                match state.csrf(jar, browser, renewal).await {
                    Err(AuthRequired) if browser => {
                        // Expired or revoked credentials cannot be used for logout.
                        // Only this same-origin bootstrap clears stale cookies.
                        let mut reply = response::logout(Client::Web)?;
                        *reply.status_mut() = StatusCode::UNAUTHORIZED;
                        Ok(reply)
                    }
                    result => result,
                }
            }
            "auth/refresh" => {
                let input: http::RefreshRequest =
                    http::decode(http::VERSION, &data).map_err(|_| InvalidArgument)?;
                let (client, raw) = match (transport, input.client_kind) {
                    (Transport::Cli(Some(raw)), ClientKind::Cli) if expected.is_some() => {
                        (Client::Cli, raw)
                    }
                    (Transport::Web(jar), ClientKind::Web) => {
                        let raw = jar.refresh.ok_or(AuthRequired)?;
                        state.contexts.check(&jar, raw)?;
                        state.contexts.forget(jar.host, raw);
                        (Client::Web, raw)
                    }
                    _ => return Err(Forbidden),
                };
                let (binding, token) = context::refresh(raw, client)?;
                let pair = state.flow.refresh(&token, binding).await.map_err(public)?;
                response::authenticated(binding, pair)
            }
            "auth/login" => {
                let login: LoginRequest =
                    http::decode(http::VERSION, &data).map_err(|_| InvalidArgument)?;
                let support = if (expected.is_some() || matches!(transport, Transport::Web(_)))
                    && state.flow.store.factor_support()
                {
                    LoginSupport::Complete(if login.enroll_mfa == Some(true) {
                        LoginIntent::EnrollMfa
                    } else {
                        LoginIntent::SignIn
                    })
                } else if login.enroll_mfa == Some(true) {
                    return Err(InvalidArgument);
                } else {
                    LoginSupport::PasswordOnly
                };
                state
                    .login(transport, login, peer, support, &self.verify)
                    .await
            }
            "auth/ws-ticket" => {
                let origin = tickets::Source::new(source.host, peer, &transport)?;
                let actor = state.authenticate(transport, true).await?;
                let now = (state.flow.clock)().map_err(public)?;
                state.tickets.issue(actor, origin, now)
            }
            "auth/logout" => state.logout(transport).await,
            _ => {
                let session = state.authenticate(transport, method != Method::GET).await?;
                if state.sweep().await.map_err(projects::error)? {
                    self.changes.send_replace(());
                }
                if let Some(device) = request::single(request.headers(), "x-yiwo-device")?
                    && (session.binding.client != Client::Web
                        || device != hex(&session.binding.device))
                {
                    return Err(Forbidden);
                }
                if path == "auth/factor" {
                    if session.binding.client == Client::Cli && expected.is_none() {
                        return Err(Forbidden);
                    }
                    if method == Method::GET {
                        return Ok(Response::new(serde_json::json!({"enabled":session.has_factor(),"available":state.flow.store.factor_support()}).to_string()));
                    }
                    let reply = state.factor(&session, &data, peer, &self.verify).await?;
                    self.changes.send_replace(());
                    return Ok(reply);
                }
                if let Some(route) = admin {
                    return state
                        .administration(&session, listener, &request, route, &data)
                        .await;
                }
                if path == "notifications" || notifications::target(path).is_some() {
                    return state.notifications(&session, &request, path).await;
                }
                if matches!(*method, Method::GET | Method::PUT)
                    && let Some(key) = path
                        .strip_prefix("sessions/")
                        .and_then(|v| v.strip_suffix("/read-grants"))
                {
                    if session.binding.client != Client::Web
                        || request::single(request.headers(), "x-yiwo-device")?.is_none()
                    {
                        return Err(Forbidden);
                    }
                    let id =
                        crate::domain::authorization::SessionId::decode(key).ok_or(NotFound)?;
                    let change = (method == Method::PUT)
                        .then(|| read_grants::change(key, &data))
                        .transpose()?;
                    let flow = &mut state.flow;
                    let current = flow
                        .store
                        .read_grants(&session, id, change, &flow.clock)
                        .await
                        .map_err(projects::error)?;
                    if method == Method::PUT {
                        self.changes.send_replace(());
                    }
                    return Ok(read_grants::response(key, current));
                }
                if path == "settings" {
                    return state.settings(&session, listener, &request, &data).await;
                }
                if method == Method::POST
                    && let Some(key) = path
                        .strip_prefix("sessions/")
                        .and_then(|v| v.strip_suffix("/export"))
                {
                    let id =
                        crate::domain::authorization::SessionId::decode(key).ok_or(NotFound)?;
                    let request: yiwocode_protocol::native::export::Request =
                        http::decode(http::VERSION, &data).map_err(|_| InvalidArgument)?;
                    let mut plan = state
                        .flow
                        .capability_plan(&session, id)
                        .await
                        .map_err(projects::error)?;
                    drop(state);
                    let bytes = plan.export(&request).await.map_err(projects::error)?;
                    let mut state = service.lock().await;
                    let current = state
                        .flow
                        .capability_plan(&session, id)
                        .await
                        .map_err(projects::error)?;
                    plan.verify_export(current).map_err(projects::error)?;
                    drop(state);
                    return Ok(Response::new(serde_json::json!({
                        "sessionId":key,"bindingId":request.binding_id,"revision":request.expected_revision,
                        "format":request.format,"content":data_encoding::BASE64.encode(&bytes)
                    }).to_string()));
                }
                if method == Method::GET
                    && let Some(key) = path
                        .strip_prefix("sessions/")
                        .and_then(|v| v.strip_suffix("/capabilities"))
                {
                    let id =
                        crate::domain::authorization::SessionId::decode(key).ok_or(NotFound)?;
                    let mut plan = state
                        .flow
                        .capability_plan(&session, id)
                        .await
                        .map_err(projects::error)?;
                    drop(state);
                    use yiwocode_protocol::native::listing::Lookup;
                    let context = Lookup::decode(request.uri().query()).ok_or(InvalidArgument)?;
                    use crate::domain::native::Provider;
                    let host_check = plan.scope.provider == Provider::Agy
                        && context == Lookup::Host
                        && plan.scope.state == "idle"
                        && !plan.scope.held;
                    if context != Lookup::Basic
                        && (plan.inspection.is_none()
                            || !(host_check || plan.scope.provider == Provider::Claude))
                    {
                        return Err(InvalidArgument);
                    }
                    if plan.scope.provider == crate::domain::native::Provider::Agy {
                        extended.set(16);
                    }
                    let reading = plan.inspect(context).await.map_err(projects::error)?;
                    let mut state = service.lock().await;
                    let current = state
                        .flow
                        .capability_plan(&session, id)
                        .await
                        .map_err(projects::error)?;
                    let report = plan.release(current, reading).map_err(projects::error)?;
                    drop(state);
                    return Ok(native::capabilities(report));
                }
                if matches!(*method, Method::GET | Method::POST)
                    && let Some(id) = native::session(path)
                {
                    let query = (method == Method::POST)
                        .then(|| native::decode(&data))
                        .transpose()?;
                    return state
                        .flow
                        .native(&session, id, query)
                        .await
                        .map(native::reply)
                        .map_err(projects::error);
                }
                if let Some(route) = handoff {
                    drop(state);
                    return holds::handle(service, &session, &request, route, path, &data).await;
                }
                if let Some((id, resource)) = workspace::route(path) {
                    let query = workspace::decode(resource, request.uri().query())?;
                    let plan = state
                        .flow
                        .workspace_plan(&session, id)
                        .await
                        .map_err(projects::error)?;
                    drop(state);
                    let page = plan.inspect(query).await;
                    let mut state = service.lock().await;
                    let current = state
                        .flow
                        .workspace_plan(&session, id)
                        .await
                        .map_err(projects::error)?;
                    return plan
                        .release(current, page)
                        .map(workspace::reply)
                        .map_err(projects::error);
                }
                if (method == Method::POST && path.ends_with("/inputs/context"))
                    || (method == Method::GET && path.ends_with("/inputs/review"))
                {
                    drop(state);
                    return preflight::context(
                        service,
                        &session,
                        path,
                        &data,
                        request.uri().query(),
                    )
                    .await;
                }
                if method == Method::POST && path.ends_with("/inputs/preflight") {
                    let query = preflight::decode(path, &data)?;
                    let plan = state
                        .flow
                        .input_plan(&session, &query)
                        .await
                        .map_err(projects::error)?;
                    drop(state);
                    let files = plan.inspect(&query).await.map_err(projects::error)?;
                    let mut state = service.lock().await;
                    let current = state
                        .flow
                        .input_plan(&session, &query)
                        .await
                        .map_err(projects::error)?;
                    return plan
                        .release(current, query, files)
                        .map(preflight::reply)
                        .map_err(projects::error);
                }
                if path.starts_with("sessions/") && path.contains("/commands") {
                    drop(state);
                    return commands::handle(service, &session, &request, path, &data, extended)
                        .await;
                }
                if path == "sessions" || path.starts_with("sessions/") {
                    use crate::application::login::{
                        coding::Plan,
                        sessions::{Operation, Output},
                    };
                    let op = sessions::decode(&request, path, &data)?;
                    if let Operation::Transition(change) = &op
                        && change.action == crate::application::login::sessions::Action::Reopen
                        && let Some(plan) = state
                            .flow
                            .plan_restore(&session, change)
                            .await
                            .map_err(projects::error)?
                    {
                        drop(state);
                        extended.set(36);
                        let mut peer = S::connect_peer(&plan).await.map_err(projects::error)?;
                        {
                            let mut guard = service.lock().await;
                            let flow = &mut guard.flow;
                            flow.store
                                .load_peer(
                                    &session,
                                    change,
                                    &plan,
                                    &mut peer,
                                    flow.limits,
                                    &*flow.clock,
                                )
                                .await
                                .map_err(projects::error)?;
                        }
                        S::verify_peer(&plan, &mut peer)
                            .await
                            .map_err(projects::error)?;
                        let mut guard = service.lock().await;
                        let flow = &mut guard.flow;
                        let Operation::Transition(change) = op else {
                            return Err(Conflict);
                        };
                        return flow
                            .store
                            .activate_peer(&session, change, plan, peer, &*flow.clock)
                            .await
                            .map_err(projects::error)
                            .and_then(sessions::reply);
                    }
                    if let Operation::Coding(selection) = op {
                        let plan = state
                            .flow
                            .plan_coding(&session, &selection)
                            .await
                            .map_err(projects::error)?;
                        let created = match plan {
                            Plan::Existing(existing) => *existing,
                            Plan::New(target) => {
                                drop(state);
                                extended.set(36);
                                let process = S::prepare(&target).await.map_err(projects::error)?;
                                let attempt = {
                                    let mut guard = service.lock().await;
                                    let flow = &mut guard.flow;
                                    flow.store
                                        .begin(
                                            &session,
                                            &selection,
                                            target,
                                            process,
                                            flow.limits,
                                            &*flow.clock,
                                        )
                                        .await
                                        .map_err(projects::error)?
                                };
                                let opened = S::observe(attempt).await.map_err(projects::error)?;
                                let mut guard = service.lock().await;
                                let flow = &mut guard.flow;
                                flow.store
                                    .bind(&session, selection, opened, &*flow.clock)
                                    .await
                                    .map_err(projects::error)?
                            }
                        };
                        return sessions::reply(Output::Created(created));
                    }
                    return state
                        .flow
                        .sessions(&session, op)
                        .await
                        .map_err(projects::error)
                        .and_then(sessions::reply);
                }
                if method == Method::GET
                    && let Some(project) = path
                        .strip_prefix("projects/")
                        .and_then(|p| p.strip_suffix("/profiles/discovery"))
                {
                    use crate::domain::authorization::ProjectId;
                    let id = ProjectId::decode(project).ok_or(NotFound)?;
                    let plan = state
                        .flow
                        .discovery(&session, id)
                        .await
                        .map_err(projects::error)?;
                    drop(state);
                    let reports = plan.probe().await;
                    let mut state = service.lock().await;
                    let current = state
                        .flow
                        .discovery(&session, id)
                        .await
                        .map_err(projects::error)?;
                    return plan
                        .release(current, reports)
                        .map(projects::discovery)
                        .map_err(projects::error);
                }
                if path != "server" {
                    let op = projects::decode(&request, path, &data)?;
                    use crate::application::login::projects::{Operation, Output};
                    let result = state
                        .flow
                        .project(&session, op)
                        .await
                        .map_err(projects::error)?;
                    if let Output::PlanSetup(plan) = result {
                        drop(state);
                        use crate::application::login::onboarding::{Intent, Request};
                        if matches!(
                            plan.request,
                            Request::Agent(crate::domain::native::Provider::Agy)
                                | Request::Native(
                                    _,
                                    Intent::Inspect(crate::domain::native::Provider::Agy, _)
                                )
                        ) {
                            extended.set(16);
                        }
                        let observation = plan.inspect().await.map_err(projects::error)?;
                        return service
                            .lock()
                            .await
                            .flow
                            .project(&session, Operation::Observed(Box::new(observation)))
                            .await
                            .map_err(projects::error)
                            .and_then(projects::reply);
                    }
                    if let Output::GitJob(job) = result {
                        drop(state);
                        let inspected = job.run().await.map_err(projects::error)?;
                        let mut state = service.lock().await;
                        let next = state
                            .flow
                            .project(&session, Operation::Inspected(Box::new(inspected)))
                            .await
                            .map_err(projects::error)?;
                        if let Output::Publishing(mut work) = next {
                            drop(state);
                            // A dropped gate denies permission. Even on denial wait
                            // for lock cleanup and persist the external outcome.
                            let mut denied = None;
                            while let Some(gate) = work.gates.recv().await {
                                let mut state = service.lock().await;
                                if let Err(reason) = state
                                    .flow
                                    .project(&session, Operation::GitGate(Box::new(gate)))
                                    .await
                                {
                                    denied = Some(reason);
                                    break;
                                }
                            }
                            let completed = work.finish().await.map_err(projects::error)?;
                            let mut state = service.lock().await;
                            let result = state
                                .flow
                                .project(&session, Operation::Published(Box::new(completed)))
                                .await
                                .map_err(projects::error)?;
                            if let Some(reason) = denied {
                                return Err(projects::error(reason));
                            }
                            return projects::reply(result);
                        }
                        return projects::reply(next);
                    }
                    return projects::reply(result);
                }
                let server = state.flow.server_id(&session).await.map_err(public)?;
                Ok(Response::new(serde_json::json!({
                    "serverId":server,"epoch":"initial","versions":[http::VERSION],"features":[],
                    "limits":{"maxBodyBytes":MAX_BODY,"maxAttachmentBytes":crate::domain::attachments::MAX_BYTES,"attachmentPageBytes":crate::domain::attachments::PAGE,"maxEventPage":100,"idempotencyWindowMs":86400000}
                }).to_string()))
            }
        }
    }
}

impl<S: DeviceStore + ManagementStore + CommandStore + SetupStore> State<'_, S> {
    async fn authenticate(
        &mut self,
        transport: Transport<'_>,
        write: bool,
    ) -> Result<crate::PasswordSession> {
        let (client, raw) = match transport {
            Transport::Cli(token) => (Client::Cli, token.ok_or(AuthRequired)?),
            Transport::Web(jar) => {
                let raw = jar.access.ok_or(AuthRequired)?;
                if write {
                    self.contexts.check(&jar, raw)?;
                }
                (Client::Web, raw)
            }
        };
        let (binding, token) = access(raw, client)?;
        self.flow
            .check_access(&token, binding)
            .await
            .map_err(public)
    }

    async fn csrf(&mut self, jar: Cookies<'_>, browser: bool, renewal: bool) -> Result<Reply> {
        let mut info = if browser {
            serde_json::json!({"state":"guest","canEnrollMfa":self.flow.store.factor_support()})
        } else {
            serde_json::json!({})
        };
        let pre;
        let active = if let Some(raw) = jar.access {
            let (binding, token) = access(raw, Client::Web)?;
            match self
                .flow
                .check_access(&token, binding)
                .await
                .map_err(public)
            {
                Ok(actor) => Some((raw, binding, actor)),
                Err(AuthRequired) if jar.refresh.is_some() => None,
                Err(error) => return Err(error),
            }
        } else {
            None
        };
        let context = if let Some((raw, binding, actor)) = active {
            if browser {
                let server = self.flow.server_id(&actor).await.map_err(public)?;
                info = serde_json::json!({"state":"authenticated","serverId":server,"username":actor.account_name(),"deviceId":hex(&binding.device)});
            }
            raw
        } else if let Some(raw) = jar.setup {
            let restricted =
                self.contexts
                    .setup(raw, Client::Web, (self.flow.clock)().map_err(public)?)?;
            if browser {
                info = match restricted.next() {
                    Next::VerifyMfa => {
                        serde_json::json!({"state":"challenge","challengeId":setup::challenge_id(raw)})
                    }
                    Next::ChangePassword => {
                        serde_json::json!({"state":"restricted","next":"password","hasFactor":restricted.has_factor()})
                    }
                    Next::EnrollMfa => serde_json::json!({"state":"restricted","next":"mfaEnroll"}),
                    Next::Authenticated => return Err(AuthRequired),
                };
            }
            raw
        } else if let Some(raw) = jar.refresh {
            if !renewal {
                return Err(AuthRequired);
            }
            let (binding, token) = context::refresh(raw, Client::Web)?;
            self.flow
                .store
                .renewable(&token, binding, &*self.flow.clock)
                .await
                .map_err(public)?;
            if browser {
                info = serde_json::json!({"state":"renewal","deviceId":hex(&binding.device)});
            }
            raw
        } else {
            // Never adopt a caller-selected pre-login cookie.
            pre = format!("pre-{}", hex(&random::<32>()?));
            &pre
        };
        let token = self.contexts.issue(jar.host, context)?;
        info["csrfToken"] = serde_json::json!(token);
        let mut reply = Response::new(info.to_string());
        if jar.access.is_none() && jar.setup.is_none() && jar.refresh.is_none() {
            cookie(&mut reply, "yiwo_pre", context)?;
        }
        Ok(reply)
    }

    async fn login(
        &mut self,
        transport: Transport<'_>,
        login: LoginRequest,
        peer: IpAddr,
        support: LoginSupport,
        verify: impl AsyncFn(Option<Zeroizing<String>>, Zeroizing<String>) -> AuthResult<bool>,
    ) -> Result<Reply> {
        let client = match (&transport, login.client_kind) {
            (Transport::Cli(None), ClientKind::Cli) => Client::Cli,
            (Transport::Web(jar), ClientKind::Web) => {
                let pre = jar.pre.filter(|v| v.starts_with("pre-")).ok_or(Forbidden)?;
                self.contexts.check(jar, pre)?;
                self.contexts.forget(jar.host, pre);
                Client::Web
            }
            _ => return Err(Forbidden),
        };
        // The same listener lock covers the check and insertion. Avoid
        // consuming a temporary password when no restricted slot is available.
        if matches!(support, LoginSupport::Complete(_)) {
            self.contexts
                .check_capacity((self.flow.clock)().map_err(public)?)?;
        }
        let binding = Binding {
            client,
            device: random()?,
        };
        let session = self
            .flow
            .password(
                login.username.as_str(),
                login.password.into_inner(),
                peer,
                binding,
                support,
                verify,
            )
            .await
            .map_err(public)?;
        self.finish_login(session).await
    }

    async fn finish_login(&mut self, session: crate::PasswordSession) -> Result<Reply> {
        let binding = session.binding;
        let client = binding.client;
        let mut reply = match session.next() {
            Next::Authenticated => {
                let pair = self
                    .flow
                    .issue_credentials(&session, binding)
                    .await
                    .map_err(public)?;
                response::authenticated(binding, pair)?
            }
            step @ (Next::ChangePassword | Next::EnrollMfa) => {
                let expires = session.expires_at();
                let token = self
                    .contexts
                    .restrict(session, (self.flow.clock)().map_err(public)?)?;
                response::restricted(client, step, expires, token)?
            }
            Next::VerifyMfa => {
                let expires = response::timestamp(session.expires_at())?;
                let token = self
                    .contexts
                    .restrict(session, (self.flow.clock)().map_err(public)?)?;
                let challenge = if client == Client::Web {
                    setup::challenge_id(&token)
                } else {
                    token.clone()
                };
                let mut response=Response::new(serde_json::json!({"state":"challenge","challengeId":challenge,"expiresAt":expires}).to_string());
                if client == Client::Web {
                    cookie(&mut response, "yiwo_setup", &token)?;
                }
                response
            }
        };
        if client == Client::Web {
            cookie(&mut reply, "yiwo_pre", "")?;
        }
        Ok(reply)
    }

    async fn logout(&mut self, transport: Transport<'_>) -> Result<Reply> {
        let (client, raw) = match transport {
            Transport::Cli(token) => (Client::Cli, token.ok_or(AuthRequired)?),
            Transport::Web(jar) => {
                let raw = jar.access.or(jar.setup).ok_or(AuthRequired)?;
                if jar.access.is_some() != raw.contains('.') {
                    return Err(AuthRequired);
                }
                self.contexts.check(&jar, raw)?;
                self.contexts.forget(jar.host, raw);
                (Client::Web, raw)
            }
        };
        if raw.contains('.') {
            let (binding, token) = access(raw, client)?;
            let actor = self
                .flow
                .check_access(&token, binding)
                .await
                .map_err(public)?;
            let _invalidation = self.flow.logout(&actor).await.map_err(public)?;
        } else {
            self.contexts
                .end_setup(raw, client, (self.flow.clock)().map_err(public)?)?;
        }
        response::logout(client)
    }
}
