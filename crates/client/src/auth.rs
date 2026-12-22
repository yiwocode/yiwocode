//! Authenticate through the public API. Bind volatile device credentials
//! only after validating the issuing service. Never retry a submitted proof.

use crate::presentation::text as tr;
use crate::{Connections, Error, directory::Directory, prompt::Prompts, wire::Wire};
use serde_json::json;
use std::{ffi::OsString, io::Write};
use yiwocode_protocol::{
    Text,
    http::{
        self, Authenticated, LoginResponse, ReauthAction, ReauthRequest, ReauthResponse,
        Restricted, SetupStep,
    },
};
use zeroize::Zeroizing;

pub(crate) fn run(args: impl Iterator<Item = OsString>) -> Result<(), Error> {
    let args = args
        .map(|s| s.into_string().map_err(|_| Error::LoginUsage))
        .collect::<Result<Vec<_>, _>>()?;
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let json = args.last() == Some(&"--json");
    let name = match args.strip_suffix(&["--json"]).unwrap_or(&args) {
        [] => None,
        ["--server", name] => Some(*name),
        _ => return Err(Error::LoginUsage),
    };
    let mut book = Directory::open()?.read()?;
    let target = book.selected().ok_or(Error::Conflict)?;
    if name.is_some_and(|n| n != target.name()) {
        return Err(Error::Conflict);
    }
    let wire = Wire::new(target);
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let mut prompts = Prompts::open()?;
            wire.login(&mut book, &mut prompts).await?;
            let action = async {
                prompts.check().await?;
                report("authenticated", json)?;
                let command = prompts.ask(tr("Type logout: ", "请输入 logout：")).await?;
                if command.as_str() != "logout" {
                    return Err(Error::LoginUsage);
                }
                Ok(())
            }
            .await;
            wire.logout(&mut book).await?;
            action?;
            report("loggedOut", json)
        })
}

fn report(state: &str, machine: bool) -> Result<(), Error> {
    let mut out = std::io::stdout().lock();
    if machine {
        writeln!(out, "{}", json!({"state":state,"storage":"memory"}))?;
    } else {
        writeln!(out, "{state}")?;
    }
    out.flush()?;
    Ok(())
}

pub(crate) async fn proof(
    action: ReauthAction,
    wire: &Wire,
    token: &str,
    prompts: &mut Prompts,
) -> Result<Text, Error> {
    let mut password = prompts.ask(tr("Current password: ", "当前密码：")).await?;
    let password = Text::try_from(std::mem::take(&mut *password))?;
    let mut factor = prompts
        .ask(tr(
            "Factor or recovery code, empty if none: ",
            "验证码或恢复码（没有则留空）：",
        ))
        .await?;
    let expected = std::mem::discriminant(&action);
    let input = if factor.is_empty() {
        ReauthRequest::Password { action, password }
    } else {
        let totp = factor.len() == 6;
        let code = Text::try_from(std::mem::take(&mut *factor))?;
        if totp {
            ReauthRequest::Totp {
                action,
                password,
                code,
            }
        } else {
            ReauthRequest::Recovery {
                action,
                password,
                recovery_code: code,
            }
        }
    };
    prompts.check().await?;
    let raw = wire
        .request(
            "auth/reauth",
            Some(serde_json::to_string(&input)?),
            Some(token),
            200,
        )
        .await?;
    let proof: ReauthResponse = http::decode(http::VERSION, &raw)?;
    let (until, secret) = proof
        .recent_auth
        .as_str()
        .split_once('.')
        .ok_or(Error::Protocol)?;
    if std::mem::discriminant(&proof.action) != expected
        || until.parse::<u64>().is_err()
        || secret.len() != 64
        || !secret.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(Error::Protocol);
    }
    Ok(proof.recent_auth)
}

async fn factor(prompts: &mut Prompts) -> Result<(&'static str, Zeroizing<String>), Error> {
    let answer = prompts
        .ask(tr("Factor or recovery code: ", "验证码或恢复码："))
        .await?;
    let kind = if answer.len() == 6 {
        "code"
    } else {
        "recoveryCode"
    };
    Ok((kind, answer))
}

impl Wire {
    async fn submit<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        body: serde_json::Value,
        token: Option<&str>,
    ) -> Result<T, Error> {
        let bytes = self
            .request(path, Some(body.to_string()), token, 200)
            .await?;
        Ok(http::decode(http::VERSION, &bytes)?)
    }

    pub(crate) async fn login(
        &self,
        book: &mut Connections,
        prompts: &mut Prompts,
    ) -> Result<(), Error> {
        self.request("auth/target", None, None, 204).await?;
        let target = book.selected().ok_or(Error::Conflict)?;
        if target.endpoint() != self.address
            || target.account() != self.user
            || target.server_id() != self.server
        {
            return Err(Error::Conflict);
        }
        let message = ui_format!(
            "{} (memory only)\r\nPassword: ",
            "{}（仅存于内存）\r\n密码：",
            target.identity()
        );
        for _ in 0..3 {
            let password = prompts.ask(&message).await?;
            let mut result: LoginResponse = self
                .submit(
                    "auth/login",
                    json!({"clientKind":"cli","username":self.user,"password":password.as_str()}),
                    None,
                )
                .await?;
            let challenged = matches!(result, LoginResponse::Challenge { .. });
            if let LoginResponse::Challenge { challenge_id, .. } = result {
                let response = async {
                    let (kind, answer) = factor(prompts).await?;
                    self.submit(
                        "auth/mfa",
                        json!({"challengeId":challenge_id,(kind):answer.as_str()}),
                        None,
                    )
                    .await
                }
                .await;
                match response {
                    Ok(login) => result = login,
                    Err(e) => {
                        let _ = self
                            .request(
                                "auth/logout",
                                Some(String::new()),
                                Some(challenge_id.as_str()),
                                204,
                            )
                            .await;
                        return Err(e);
                    }
                }
            }
            match result {
                LoginResponse::Authenticated(Authenticated::Cli { access_token, .. }) => {
                    let raw = access_token.into_inner();
                    let identity = async {
                        prompts.check().await?;
                        self.verify_identity(&raw).await?;
                        prompts.check().await?;
                        Ok(())
                    }
                    .await;
                    if let Err(e) = identity {
                        // Do not send credentials to an explicitly changed target.
                        if !matches!(e, Error::Conflict | Error::Denied)
                            && self.request("auth/target", None, None, 204).await.is_ok()
                        {
                            let _ = self
                                .request("auth/logout", Some(String::new()), Some(&raw), 204)
                                .await;
                        }
                        return Err(e);
                    }
                    let mut session = book.session(&self.server, &self.user)?;
                    // This front end has no persistent vault. Keep this device
                    // in the confirmed connection until logout or process exit.
                    session.keep_in_memory(raw);
                    return Ok(());
                }
                LoginResponse::Restricted(Restricted::Cli {
                    next, setup_token, ..
                }) => {
                    let token = setup_token.as_str();
                    if let Err(e) = self.setup(next, token, challenged, prompts).await {
                        let _ = self
                            .request("auth/logout", Some(String::new()), Some(token), 204)
                            .await;
                        return Err(e);
                    }
                }
                _ => return Err(Error::Protocol),
            }
        }
        Err(Error::Denied)
    }

    async fn verify_identity(&self, token: &str) -> Result<(), Error> {
        let server = self.request("server", None, Some(token), 200).await?;
        let info: serde_json::Value = serde_json::from_slice(&server)?;
        if info["serverId"] != self.server {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    async fn setup(
        &self,
        step: SetupStep,
        token: &str,
        challenged: bool,
        prompts: &mut Prompts,
    ) -> Result<(), Error> {
        let password = prompts.ask(tr("Current password: ", "当前密码：")).await?;
        let action = match step {
            SetupStep::Password => "password",
            SetupStep::MfaEnroll => "mfaEnroll",
        };
        let mut body = json!({"action":action,"password":password.as_str()});
        if challenged {
            let (key, code) = factor(prompts).await?;
            body[key] = json!(code.as_str());
        }
        let proof: ReauthResponse = self.submit("auth/reauth", body, Some(token)).await?;
        if serde_json::to_value(&proof.action)? != action {
            return Err(Error::Protocol);
        }
        match step {
            SetupStep::Password => {
                let password = prompts.ask(tr("New password: ", "新密码：")).await?;
                if password != prompts.ask(tr("Confirm password: ", "确认密码：")).await? {
                    return Err(Error::Denied);
                }
                let _: http::PasswordResponse = self
                    .submit(
                        "auth/password",
                        json!({"recentAuth":proof.recent_auth,"newPassword":password.as_str()}),
                        Some(token),
                    )
                    .await?;
            }
            SetupStep::MfaEnroll => {
                let challenge: http::EnrollResponse = self
                    .submit(
                        "auth/mfa/enroll",
                        json!({"recentAuth":proof.recent_auth}),
                        Some(token),
                    )
                    .await?;
                let uri = challenge.provisioning_uri.as_str();
                if !uri.starts_with("otpauth://totp/")
                    || uri.len() > 4096
                    || !uri.bytes().all(|b| b.is_ascii_graphic())
                {
                    return Err(Error::Protocol);
                }
                let message = Zeroizing::new(ui_format!(
                    "Import privately: {uri}\r\nEnrollment code: ",
                    "请私下导入：{uri}\r\n登记验证码："
                ));
                let code = prompts.ask(&message).await?;
                let http::VerifyResponse::LoginRequired { recovery_codes } = self
                    .submit(
                        "auth/mfa/verify",
                        json!({"challengeId":challenge.challenge_id,"code":code.as_str()}),
                        Some(token),
                    )
                    .await?;
                let mut message = Zeroizing::new(String::from(tr(
                    "Store these recovery codes privately:\r\n",
                    "请妥善保存以下恢复码：\r\n",
                )));
                for secret in recovery_codes.into_codes() {
                    let code = secret.as_str();
                    if code.len() != 32
                        || !code
                            .bytes()
                            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
                    {
                        return Err(Error::Protocol);
                    }
                    message.push_str(code);
                    message.push_str("\r\n");
                }
                crate::prompt::display(&message)?;
            }
        }
        Ok(())
    }

    pub(crate) async fn logout(&self, book: &mut Connections) -> Result<(), Error> {
        let mut session = book.session(&self.server, &self.user)?;
        let token = Zeroizing::new(session.token().ok_or(Error::Denied)?.to_owned());
        session.clear();
        self.request("auth/logout", Some(String::new()), Some(&token), 204)
            .await?;
        Ok(())
    }
}

/// Never hold the device directory lock across input, network or output.
pub(crate) fn once<T>(
    name: Option<&str>,
    operation: impl AsyncFnOnce(&Wire, &str, &mut Prompts) -> Result<T, Error>,
) -> Result<T, Error> {
    let mut book = Directory::open()?.read()?;
    let target = book.selected().ok_or(Error::Conflict)?;
    if name.is_some_and(|n| n != target.name()) {
        return Err(Error::Conflict);
    }
    let wire = Wire::new(target);
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let mut prompts = Prompts::open()?;
            wire.login(&mut book, &mut prompts).await?;
            let result = async {
                prompts.check().await?;
                let session = book.session(&wire.server, &wire.user)?;
                operation(&wire, session.token().ok_or(Error::Denied)?, &mut prompts).await
            }
            .await;
            let cleanup = wire.logout(&mut book).await;
            let value = match (result, cleanup) {
                (Ok(value), Ok(())) => value,
                (Err(primary), Ok(())) => return Err(primary),
                (Ok(_), Err(logout)) => return Err(Error::Logout(Box::new(logout))),
                (Err(primary), Err(logout)) => {
                    return Err(Error::Cleanup(Box::new(primary), Box::new(logout)));
                }
            };
            prompts.check().await?;
            Ok(value)
        })
}
